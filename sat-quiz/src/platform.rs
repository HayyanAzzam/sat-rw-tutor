//! The few things that differ between Linux, Windows and macOS.

use std::path::PathBuf;
use std::process::Command;

/// The user's home folder (`USERPROFILE` on Windows, `HOME` elsewhere).
pub fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from)
}

/// Don't flash a console window for child processes on Windows.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Strip the `\\?\` prefix that `canonicalize` adds on Windows.
pub fn clean(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p
}

/// Open a URI (e.g. `obsidian://…`) with the system handler.
pub fn open_uri(uri: &str) -> Result<(), String> {
    // explorer.exe hands protocol URIs to their registered app without going
    // through cmd.exe, so the %-escapes in the URI are never re-interpreted.
    let (program, name) = if cfg!(windows) {
        ("explorer.exe", "explorer")
    } else if cfg!(target_os = "macos") {
        ("open", "open")
    } else {
        ("xdg-open", "xdg-open")
    };
    no_window(&mut Command::new(program))
        .arg(uri)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't run {name}: {e}"))
}

/// (regular, bold) font files to try, best first.
pub fn font_candidates() -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    if cfg!(windows) {
        let fonts =
            PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into()))
                .join("Fonts");
        for (r, b) in [
            ("segoeui.ttf", "segoeuib.ttf"),
            ("arial.ttf", "arialbd.ttf"),
        ] {
            out.push((fonts.join(r), fonts.join(b)));
        }
    } else if cfg!(target_os = "macos") {
        out.push((
            "/System/Library/Fonts/Supplemental/Arial.ttf".into(),
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf".into(),
        ));
    } else {
        for dir in ["noto", "TTF", "truetype/noto", "google-noto"] {
            out.push((
                format!("/usr/share/fonts/{dir}/NotoSans-Regular.ttf").into(),
                format!("/usr/share/fonts/{dir}/NotoSans-Bold.ttf").into(),
            ));
        }
        out.push((
            "/usr/share/fonts/liberation/LiberationSans-Regular.ttf".into(),
            "/usr/share/fonts/liberation/LiberationSans-Bold.ttf".into(),
        ));
        out.push((
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf".into(),
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf".into(),
        ));
    }
    out
}

/// Release builds on Windows are GUI-subsystem apps (no console window).
/// `--job` mode re-attaches to the terminal it was started from so its
/// output is still visible.
pub fn attach_parent_console() {
    #[cfg(windows)]
    // SAFETY: plain Win32 call with a constant argument.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_verbatim_prefixes() {
        assert_eq!(
            clean(PathBuf::from(r"\\?\C:\Users\x")),
            PathBuf::from(r"C:\Users\x")
        );
        assert_eq!(
            clean(PathBuf::from(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\srv\share")
        );
        assert_eq!(clean(PathBuf::from("/home/x")), PathBuf::from("/home/x"));
    }
}
