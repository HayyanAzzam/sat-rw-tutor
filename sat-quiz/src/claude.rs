//! Runs Claude Code as isolated, single-turn sessions.
//!
//! Every call is a brand-new `claude -p` process started in an empty folder
//! (no CLAUDE.md, no memory, no project files), with no tools, no session
//! persistence, a fixed system prompt from `prompts/`, the full task context
//! on stdin, and a JSON Schema that the answer must satisfy. Nothing carries
//! over between calls, so there is no session drift.

use crate::data::SetId;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub enum JobKind {
    NewRound,
    /// A targeted drill on these type ids.
    Practice(Vec<String>),
    Grade(SetId),
}

impl JobKind {
    pub fn running_label(&self) -> String {
        match self {
            JobKind::NewRound => "Writing a new round…".into(),
            JobKind::Practice(_) => "Writing a practice drill…".into(),
            JobKind::Grade(id) => format!("Grading {}…", id.label().to_lowercase()),
        }
    }
}

pub enum Msg {
    Activity(String),
    Done(Result<String, String>),
}

/// Shared with the pipeline thread: progress reporting and cancellation.
#[derive(Clone)]
pub struct Control {
    tx: Sender<Msg>,
    ctx: eframe::egui::Context,
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
}

impl Control {
    pub fn report(&self, line: impl Into<String>) {
        let _ = self.tx.send(Msg::Activity(line.into()));
        self.ctx.request_repaint();
    }

    pub fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::SeqCst) {
            Err("Cancelled. Nothing was written.".into())
        } else {
            Ok(())
        }
    }

    /// One isolated Claude session. Returns the schema-validated JSON output.
    pub fn session(&self, system: &str, prompt: &str, schema: &Value) -> Result<Value, String> {
        self.check()?;
        let bin = find_claude().ok_or(
            "Claude Code CLI (`claude`) not found. Install it, or set SAT_QUIZ_CLAUDE to its path.",
        )?;
        let cwd = std::env::temp_dir().join("sat-quiz-session");
        std::fs::create_dir_all(&cwd)
            .map_err(|e| format!("Can't create {}: {e}", cwd.display()))?;
        let effort = std::env::var("SAT_QUIZ_EFFORT").unwrap_or_else(|_| "high".into());
        // The system prompt goes in a file: Windows caps a command line at ~32K chars.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let prompt_dir = std::env::temp_dir().join("sat-quiz-prompts");
        std::fs::create_dir_all(&prompt_dir)
            .map_err(|e| format!("Can't create {}: {e}", prompt_dir.display()))?;
        let system_file = prompt_dir.join(format!(
            "system-{}-{}.md",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::write(&system_file, system)
            .map_err(|e| format!("Can't write {}: {e}", system_file.display()))?;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(system_file.clone());

        let mut cmd = claude_command(&bin);
        crate::platform::no_window(&mut cmd);
        cmd.current_dir(&cwd)
            .arg("-p")
            .args(["--output-format", "stream-json", "--verbose"])
            .args(["--tools", ""])
            .arg("--system-prompt-file")
            .arg(&system_file)
            .args(["--json-schema", &schema.to_string()])
            .args(["--effort", &effort])
            .args([
                "--no-session-persistence",
                "--strict-mcp-config",
                "--disable-slash-commands",
            ]);
        if let Ok(model) = std::env::var("SAT_QUIZ_MODEL") {
            cmd.args(["--model", &model]);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
        let mut stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        *self.child.lock().map_err(|_| "lock poisoned")? = Some(child);

        let prompt = prompt.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
        });
        let err_handle = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });

        let mut result: Option<Result<Value, String>> = None;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v["type"] == "result" {
                result = Some(parse_result(&v));
            }
        }
        if let Some(mut c) = self.child.lock().map_err(|_| "lock poisoned")?.take() {
            let _ = c.wait();
        }
        let stderr = err_handle.join().unwrap_or_default();
        self.check()?;
        result.unwrap_or_else(|| {
            let tail: Vec<&str> = stderr.trim().lines().rev().take(4).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            Err(if tail.is_empty() {
                "Claude Code stopped without an answer.".into()
            } else {
                tail.join("\n")
            })
        })
    }
}

fn parse_result(v: &Value) -> Result<Value, String> {
    if v["is_error"].as_bool().unwrap_or(false) {
        let t = v["result"]
            .as_str()
            .unwrap_or("Claude Code reported an error.");
        return Err(t.to_string());
    }
    if v["structured_output"].is_object() {
        return Ok(v["structured_output"].clone());
    }
    v["result"]
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok())
        .filter(Value::is_object)
        .ok_or_else(|| "Claude Code returned no structured output.".into())
}

/// Locate the `claude` CLI even when launched from a desktop session whose
/// PATH lacks the install folder.
pub fn find_claude() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SAT_QUIZ_CLAUDE") {
        return Some(PathBuf::from(p));
    }
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = crate::platform::home() {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
        dirs.push(home.join(".npm-global").join("bin"));
    }
    if cfg!(windows) {
        for var in ["LOCALAPPDATA", "APPDATA"] {
            if let Some(d) = std::env::var_os(var) {
                let d = PathBuf::from(d);
                dirs.push(d.join("Programs").join("claude"));
                dirs.push(d.join("npm"));
                // winget puts a link to portable apps here.
                dirs.push(d.join("Microsoft").join("WinGet").join("Links"));
            }
        }
    } else {
        dirs.push("/usr/local/bin".into());
        dirs.push("/usr/bin".into());
    }
    // Prefer a real executable over an npm .cmd shim anywhere on the list.
    names
        .iter()
        .find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

/// A `Command` for the CLI. On Windows an npm `claude.cmd` shim is bypassed
/// by running its `cli.js` with node directly: Rust refuses to pass arguments
/// containing quotes (our JSON schema) to batch files.
fn claude_command(bin: &Path) -> Command {
    let is_cmd = bin
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if is_cmd && let Some(dir) = bin.parent() {
        let cli = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("cli.js");
        if cli.is_file() {
            let node = dir.join("node.exe");
            let mut c = Command::new(if node.is_file() {
                node
            } else {
                PathBuf::from("node")
            });
            c.arg(cli);
            return c;
        }
    }
    Command::new(bin)
}

pub struct Job {
    pub kind: JobKind,
    pub started: Instant,
    pub finished_secs: Option<u64>,
    pub activity: Vec<String>,
    /// `Some` once finished: a Markdown summary, or an error.
    pub outcome: Option<Result<String, String>>,
    rx: Receiver<Msg>,
    ctl: Control,
}

impl Job {
    pub fn start(kind: JobKind, base: &Path, ctx: eframe::egui::Context) -> Result<Self, String> {
        find_claude().ok_or(
            "Claude Code CLI (`claude`) not found. Install it, or set SAT_QUIZ_CLAUDE to its path.",
        )?;
        let (tx, rx) = channel();
        let ctl = Control {
            tx,
            ctx,
            child: Arc::new(Mutex::new(None)),
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let (ctl2, kind2, base) = (ctl.clone(), kind.clone(), base.to_path_buf());
        std::thread::spawn(move || {
            let out = crate::pipeline::run(&kind2, &base, &ctl2);
            let _ = ctl2.tx.send(Msg::Done(out));
            ctl2.ctx.request_repaint();
        });
        Ok(Job {
            kind,
            started: Instant::now(),
            finished_secs: None,
            activity: Vec::new(),
            outcome: None,
            rx,
            ctl,
        })
    }

    /// Drain messages; returns true the frame the job finishes.
    pub fn poll(&mut self) -> bool {
        let mut just_finished = false;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Activity(a) => self.activity.push(a),
                Msg::Done(o) => {
                    self.outcome = Some(o);
                    self.finished_secs = Some(self.started.elapsed().as_secs());
                    just_finished = true;
                }
            }
        }
        just_finished
    }

    pub fn running(&self) -> bool {
        self.outcome.is_none()
    }

    pub fn elapsed_secs(&self) -> u64 {
        self.finished_secs
            .unwrap_or_else(|| self.started.elapsed().as_secs())
    }

    pub fn cancel(&self) {
        self.ctl.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut c) = self.ctl.child.lock()
            && let Some(c) = c.as_mut()
        {
            let _ = c.kill();
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.running() {
            self.cancel();
        }
    }
}

#[cfg(all(test, unix))]
pub fn test_control() -> (Control, Receiver<Msg>) {
    let (tx, rx) = channel();
    (
        Control {
            tx,
            ctx: eframe::egui::Context::default(),
            child: Arc::new(Mutex::new(None)),
            cancelled: Arc::new(AtomicBool::new(false)),
        },
        rx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_structured_results() {
        let ok: Value = serde_json::from_str(
            r#"{"type":"result","is_error":false,"result":"{}","structured_output":{"a":1}}"#,
        )
        .unwrap();
        assert_eq!(parse_result(&ok).unwrap()["a"], 1);
        let text: Value =
            serde_json::from_str(r#"{"type":"result","is_error":false,"result":"{\"a\":2}"}"#)
                .unwrap();
        assert_eq!(parse_result(&text).unwrap()["a"], 2);
        let err: Value =
            serde_json::from_str(r#"{"type":"result","is_error":true,"result":"boom"}"#).unwrap();
        assert_eq!(parse_result(&err).unwrap_err(), "boom");
    }

    #[cfg(unix)]
    #[test]
    fn runs_isolated_session_against_fake_claude() {
        let dir = std::env::temp_dir().join(format!("sat-quiz-fake-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude");
        // Reports stdin, whether `--tools ""` was passed, and its working dir.
        std::fs::write(
            &script,
            "#!/bin/sh\nIN=$(cat)\nT=false\nPREV=\nfor a in \"$@\"; do \
             if [ \"$PREV\" = \"--tools\" ] && [ -z \"$a\" ]; then T=true; fi; \
             if [ \"$PREV\" = \"--system-prompt-file\" ]; then SYS=$(cat \"$a\"); fi; PREV=$a; done\n\
             printf '{\"type\":\"result\",\"is_error\":false,\"result\":\"\",\"structured_output\":{\"stdin\":\"%s\",\"tools_empty\":%s,\"cwd\":\"%s\",\"sys\":\"%s\"}}\\n' \"$IN\" \"$T\" \"$PWD\" \"$SYS\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: only this test reads SAT_QUIZ_CLAUDE.
        unsafe { std::env::set_var("SAT_QUIZ_CLAUDE", &script) };
        let (ctl, _rx) = test_control();
        let out = ctl
            .session("sys", "hello prompt", &serde_json::json!({"type":"object"}))
            .unwrap();
        assert_eq!(out["stdin"], "hello prompt");
        assert_eq!(out["tools_empty"], true);
        assert_eq!(
            out["sys"], "sys",
            "system prompt passed via --system-prompt-file"
        );
        assert!(out["cwd"].as_str().unwrap().ends_with("sat-quiz-session"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
