//! File formats and I/O for SAT practice rounds.
//!
//! The app reads `questions.json` (no answers), reads `key.json` only after
//! submission, and writes `draft.json`, `answers.json` and `answers.txt`.
//! It never touches `state/`, `study/` or any other file.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LETTERS: [&str; 4] = ["A", "B", "C", "D"];

// ---------------------------------------------------------------- formats

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct QuestionsFile {
    pub round: u32,
    pub difficulty: String,
    /// Drills only, e.g. "Boundaries + transitions drill".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    pub n: u32,
    pub passage: String,
    pub question: String,
    pub choices: BTreeMap<String, String>,
}

impl Question {
    pub fn choice(&self, letter: &str) -> &str {
        self.choices.get(letter).map(String::as_str).unwrap_or("")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct KeyFile {
    #[allow(dead_code)]
    pub round: u32,
    pub answers: BTreeMap<String, KeyEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KeyEntry {
    pub answer: String,
    #[serde(rename = "type", default)]
    pub qtype: String,
    #[serde(default)]
    pub explanation: String,
}

/// Autosave of an unfinished attempt. Answers are keyed by question number.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Draft {
    pub answers: BTreeMap<String, String>,
    pub current: usize,
    pub elapsed_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct AnswersFile {
    pub round: u32,
    /// Question number → letter, or "-" when unanswered.
    pub answers: BTreeMap<String, String>,
    pub elapsed_secs: u64,
    pub submitted_at: String,
    pub score: usize,
    pub total: usize,
}

// ---------------------------------------------------------------- rounds

#[derive(Debug, Clone, PartialEq)]
pub enum RoundStatus {
    New,
    InProgress,
    Done { score: usize, total: usize },
}

/// A question set: a main round (`rounds/round-NN`) or a targeted
/// practice drill (`practice/drill-NN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SetId {
    pub drill: bool,
    pub number: u32,
}

impl SetId {
    #[cfg(test)]
    pub fn drill(number: u32) -> Self {
        Self {
            drill: true,
            number,
        }
    }
    /// Path relative to the base folder.
    pub fn rel_dir(&self) -> String {
        if self.drill {
            format!("practice/drill-{:02}", self.number)
        } else {
            format!("rounds/round-{:02}", self.number)
        }
    }
    pub fn label(&self) -> String {
        if self.drill {
            format!("Drill {:02}", self.number)
        } else {
            format!("Round {:02}", self.number)
        }
    }
}

#[derive(Debug, Clone)]
pub struct RoundInfo {
    pub id: SetId,
    pub dir: PathBuf,
    pub difficulty: Option<String>,
    pub title: Option<String>,
    pub status: RoundStatus,
    /// `results.md` exists (Claude Code has graded it).
    pub graded: bool,
    /// Set when the round can't be opened (e.g. questions.json missing).
    pub problem: Option<String>,
    /// From verify.json: question number → verified/repaired/unverified.
    pub verification: Option<BTreeMap<String, String>>,
}

/// `verify.json` written by the app's independent check (absent on old sets).
pub fn load_verification(dir: &Path) -> Option<BTreeMap<String, String>> {
    let v: serde_json::Value = read_json(&dir.join("verify.json")).ok()?;
    serde_json::from_value(v["questions"].clone()).ok()
}

fn parse_dir_name(name: &str, prefix: &str) -> Option<u32> {
    let digits = name.strip_prefix(prefix)?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// List `<base>/rounds/round-*/` (required) and `<base>/practice/drill-*/`
/// (optional): rounds first, each sorted by number.
pub fn scan_rounds(base: &Path) -> Result<Vec<RoundInfo>, String> {
    let rounds_dir = base.join("rounds");
    let mut out = scan_dir(&rounds_dir, "round-", false)
        .map_err(|e| format!("Can't read {}: {e}", rounds_dir.display()))?;
    out.extend(scan_dir(&base.join("practice"), "drill-", true).unwrap_or_default());
    out.sort_by_key(|r| r.id);
    Ok(out)
}

fn scan_dir(parent: &Path, prefix: &str, drill: bool) -> std::io::Result<Vec<RoundInfo>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(parent)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(number) = parse_dir_name(&name, prefix) else {
            continue;
        };
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let mut problem = None;
        let (difficulty, title) = match load_questions(&dir) {
            Ok(q) => (Some(q.difficulty), q.title),
            Err(e) => {
                problem = Some(e);
                (None, None)
            }
        };
        let status = if dir.join("answers.json").exists() {
            match load_answers(&dir) {
                Ok(a) => RoundStatus::Done {
                    score: a.score,
                    total: a.total,
                },
                Err(e) => {
                    problem.get_or_insert(e);
                    RoundStatus::Done { score: 0, total: 0 }
                }
            }
        } else if dir.join("draft.json").exists() {
            RoundStatus::InProgress
        } else {
            RoundStatus::New
        };
        out.push(RoundInfo {
            id: SetId { drill, number },
            graded: dir.join("results.md").exists(),
            verification: load_verification(&dir),
            dir,
            difficulty,
            title,
            status,
            problem,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- loading

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("Malformed {}: {e}", path.display()))
}

pub fn load_questions(dir: &Path) -> Result<QuestionsFile, String> {
    let path = dir.join("questions.json");
    let qf: QuestionsFile = read_json(&path)?;
    if qf.questions.is_empty() {
        return Err(format!("{} has no questions", path.display()));
    }
    for q in &qf.questions {
        for l in LETTERS {
            if !q.choices.contains_key(l) {
                return Err(format!(
                    "{}: question {} is missing choice {l}",
                    path.display(),
                    q.n
                ));
            }
        }
    }
    Ok(qf)
}

/// Only call after the round has been submitted.
pub fn load_key(dir: &Path, questions: &QuestionsFile) -> Result<KeyFile, String> {
    let path = dir.join("key.json");
    let key: KeyFile = read_json(&path)?;
    let missing: Vec<String> = questions
        .questions
        .iter()
        .map(|q| q.n.to_string())
        .filter(|n| !key.answers.contains_key(n))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{} has no answer for question(s) {}",
            path.display(),
            missing.join(", ")
        ));
    }
    Ok(key)
}

pub fn load_answers(dir: &Path) -> Result<AnswersFile, String> {
    read_json(&dir.join("answers.json"))
}

/// `Ok(None)` when no draft exists.
pub fn load_draft(dir: &Path) -> Result<Option<Draft>, String> {
    let path = dir.join("draft.json");
    if !path.exists() {
        return Ok(None);
    }
    read_json(&path).map(Some)
}

// ---------------------------------------------------------------- writing

/// Write via a temp file + rename so a crash never leaves half a file.
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, contents).map_err(|e| format!("Can't write {}: {e}", tmp.display()))?;
    // Another program (e.g. Obsidian on Windows) may briefly hold the file open.
    let mut last = None;
    for _ in 0..5 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(format!(
        "Can't write {}: {}",
        path.display(),
        last.map_or_else(String::new, |e| e.to_string())
    ))
}

pub fn to_json<T: Serialize>(v: &T) -> String {
    let mut s = serde_json::to_string_pretty(v).expect("serializable");
    s.push('\n');
    s
}

pub fn save_draft(dir: &Path, draft: &Draft) -> Result<(), String> {
    write_atomic(&dir.join("draft.json"), &to_json(draft))
}

pub fn score(
    questions: &QuestionsFile,
    answers: &BTreeMap<String, String>,
    key: &KeyFile,
) -> usize {
    questions
        .questions
        .iter()
        .filter(|q| {
            let n = q.n.to_string();
            match (answers.get(&n), key.answers.get(&n)) {
                (Some(a), Some(k)) => a.eq_ignore_ascii_case(k.answer.trim()),
                _ => false,
            }
        })
        .count()
}

/// `grade: 1C 2A 3- ...` in question order.
pub fn grade_line(questions: &QuestionsFile, answers: &BTreeMap<String, String>) -> String {
    let parts: Vec<String> = questions
        .questions
        .iter()
        .map(|q| {
            let a = answers
                .get(&q.n.to_string())
                .map(String::as_str)
                .unwrap_or("-");
            format!("{}{}", q.n, a)
        })
        .collect();
    format!("grade: {}", parts.join(" "))
}

/// Write answers.json + answers.txt, then delete draft.json.
pub fn submit(
    dir: &Path,
    questions: &QuestionsFile,
    answers: &BTreeMap<String, String>,
    elapsed_secs: u64,
    key: &KeyFile,
) -> Result<AnswersFile, String> {
    let full: BTreeMap<String, String> = questions
        .questions
        .iter()
        .map(|q| {
            let n = q.n.to_string();
            let a = answers.get(&n).cloned().unwrap_or_else(|| "-".into());
            (n, a)
        })
        .collect();
    let file = AnswersFile {
        round: questions.round,
        score: score(questions, &full, key),
        total: questions.questions.len(),
        answers: full,
        elapsed_secs,
        submitted_at: now_rfc3339(),
    };
    write_atomic(&dir.join("answers.json"), &to_json(&file))?;
    write_atomic(
        &dir.join("answers.txt"),
        &format!("{}\n", grade_line(questions, &file.answers)),
    )?;
    let draft = dir.join("draft.json");
    if draft.exists() {
        fs::remove_file(&draft).map_err(|e| format!("Can't delete {}: {e}", draft.display()))?;
    }
    Ok(file)
}

// ---------------------------------------------------------------- time

/// Current UTC time as RFC3339 (`2026-11-29T14:03:12Z`), no external crates.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    rfc3339_from_unix(secs)
}

pub fn rfc3339_from_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

pub fn fmt_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn round01() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/round-01")
    }

    /// Fresh temp dir with copies of round-01's questions.json and key.json.
    fn temp_round(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sat-quiz-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for f in ["questions.json", "key.json"] {
            fs::copy(round01().join(f), dir.join(f)).unwrap();
        }
        dir
    }

    #[test]
    fn loads_round01_questions_and_key() {
        let q = load_questions(&round01()).expect("questions.json");
        assert_eq!(q.round, 1);
        assert_eq!(q.questions.len(), 10);
        let nums: Vec<u32> = q.questions.iter().map(|q| q.n).collect();
        assert_eq!(nums, (1..=10).collect::<Vec<_>>());
        assert!(
            q.questions[6].passage.contains("| Crop"),
            "Q7 keeps its table"
        );
        let key = load_key(&round01(), &q).expect("key.json");
        assert_eq!(key.answers.len(), 10);
        // questions.json must not leak answers or labels.
        let raw = fs::read_to_string(round01().join("questions.json")).unwrap();
        for leak in ["\"answer\"", "\"type\"", "\"topic\"", "\"explanation\""] {
            assert!(!raw.contains(leak), "questions.json contains {leak}");
        }
    }

    #[test]
    fn scores_fake_answers() {
        let q = load_questions(&round01()).unwrap();
        let key = load_key(&round01(), &q).unwrap();
        // All correct.
        let perfect: BTreeMap<String, String> = key
            .answers
            .iter()
            .map(|(n, k)| (n.clone(), k.answer.clone()))
            .collect();
        assert_eq!(score(&q, &perfect, &key), 10);
        // Flip two answers and drop one.
        let mut fake = perfect.clone();
        let wrong = |a: &str| {
            if a == "A" {
                "B".to_string()
            } else {
                "A".to_string()
            }
        };
        let a1 = wrong(&fake["1"]);
        let a5 = wrong(&fake["5"]);
        fake.insert("1".into(), a1);
        fake.insert("5".into(), a5);
        fake.remove("10");
        assert_eq!(score(&q, &fake, &key), 7);
        let line = grade_line(&q, &fake);
        assert!(line.starts_with("grade: 1"));
        assert!(line.ends_with(" 10-"));
    }

    #[test]
    fn draft_roundtrip_and_submit() {
        let dir = temp_round("submit");
        let q = load_questions(&dir).unwrap();
        assert_eq!(load_draft(&dir).unwrap(), None);

        let mut draft = Draft {
            current: 3,
            elapsed_secs: 95,
            ..Default::default()
        };
        draft.answers.insert("1".into(), "C".into());
        draft.answers.insert("2".into(), "B".into());
        save_draft(&dir, &draft).unwrap();
        assert_eq!(load_draft(&dir).unwrap(), Some(draft.clone()));

        let key = load_key(&dir, &q).unwrap();
        let file = submit(&dir, &q, &draft.answers, 612, &key).unwrap();
        assert_eq!(file.total, 10);
        assert_eq!(file.score, score(&q, &draft.answers, &key));
        assert_eq!(file.answers["3"], "-");
        assert!(
            !dir.join("draft.json").exists(),
            "draft deleted after submit"
        );

        let back = load_answers(&dir).unwrap();
        assert_eq!(back, file);
        let txt = fs::read_to_string(dir.join("answers.txt")).unwrap();
        assert_eq!(txt.lines().count(), 1);
        assert!(txt.starts_with("grade: 1C 2B 3- "));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scan_reports_statuses_and_errors() {
        let base = std::env::temp_dir().join(format!("sat-quiz-test-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let rounds = base.join("rounds");
        for (name, extra) in [
            ("round-01", "draft"),
            ("round-02", "none"),
            ("round-03", "bad"),
        ] {
            let d = rounds.join(name);
            fs::create_dir_all(&d).unwrap();
            fs::copy(round01().join("questions.json"), d.join("questions.json")).unwrap();
            match extra {
                "draft" => save_draft(&d, &Draft::default()).unwrap(),
                "bad" => fs::write(d.join("questions.json"), "{ not json").unwrap(),
                _ => {}
            }
        }
        fs::create_dir_all(rounds.join("notes")).unwrap(); // ignored
        let drill = base.join("practice/drill-01");
        fs::create_dir_all(&drill).unwrap();
        let mut dq = load_questions(&round01()).unwrap();
        dq.title = Some("Boundaries drill".into());
        fs::write(
            drill.join("questions.json"),
            serde_json::to_string(&dq).unwrap(),
        )
        .unwrap();
        let list = scan_rounds(&base).unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[3].id, SetId::drill(1));
        assert_eq!(list[3].title.as_deref(), Some("Boundaries drill"));
        assert_eq!(list[3].id.rel_dir(), "practice/drill-01");
        assert_eq!(list[0].status, RoundStatus::InProgress);
        assert_eq!(list[1].status, RoundStatus::New);
        assert!(list[2].problem.as_deref().unwrap().contains("Malformed"));
        assert!(scan_rounds(&base.join("nope")).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn time_formatting() {
        assert_eq!(rfc3339_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_from_unix(1_709_210_096), "2024-02-29T12:34:56Z");
        assert_eq!(fmt_duration(612), "10:12");
        assert_eq!(fmt_duration(3725), "1:02:05");
    }
}
