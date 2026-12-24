// ytune://play?v=ID links (the share page's "Open in YTune" button). The TUI points the scheme at
// `<exe> open <url>`, which hands the song to the background service: no terminal UI is needed to play
// it. Lite and TUI both register on startup, so the app opened last owns the link.

/// The command line the scheme runs for `exe`.
#[cfg(any(windows, test))]
fn win_command(exe: &str) -> String {
    format!("\"{exe}\" open \"%1\"")
}

#[cfg(windows)]
const KEY: &str = r"HKCU\Software\Classes\ytune";

#[cfg(windows)]
fn reg(args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let o = std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Points ytune:// at `exe` for this user. Written only when it differs.
#[cfg(windows)]
pub fn register(exe: &std::path::Path) -> bool {
    let exe = exe.display().to_string();
    let cmd = win_command(&exe);
    let cmd_key = format!(r"{KEY}\shell\open\command");
    // reg prints "    (Default)    REG_SZ    <value>" (the label is localized): compare the value only
    let same = reg(&["query", &cmd_key, "/ve"]).is_some_and(|out| out.lines().any(|l| l.contains("REG_SZ") && l.trim_end().ends_with(&cmd)));
    if same && reg(&["query", KEY, "/v", "URL Protocol"]).is_some() {
        return true;
    }
    let icon = format!("\"{exe}\",0");
    let ok = reg(&["add", KEY, "/ve", "/t", "REG_SZ", "/d", "URL:YTune", "/f"]).is_some()
        && reg(&["add", KEY, "/v", "URL Protocol", "/t", "REG_SZ", "/d", "", "/f"]).is_some()
        && reg(&["add", &format!(r"{KEY}\DefaultIcon"), "/ve", "/t", "REG_SZ", "/d", &icon, "/f"]).is_some()
        && reg(&["add", &cmd_key, "/ve", "/t", "REG_SZ", "/d", &cmd, "/f"]).is_some();
    ytune_core::log::log("scheme", serde_json::json!({ "registered": ok }));
    ok
}

/// Drops the registration when it points at `exe` (uninstall); another app's entry is left alone.
#[cfg(windows)]
pub fn unregister(exe: &std::path::Path) {
    let cmd = win_command(&exe.display().to_string());
    let cmd_key = format!(r"{KEY}\shell\open\command");
    if reg(&["query", &cmd_key, "/ve"]).is_some_and(|out| out.lines().any(|l| l.contains("REG_SZ") && l.trim_end().ends_with(&cmd))) {
        let _ = reg(&["delete", KEY, "/f"]);
    }
}

/// Desktop-entry Exec quoting (spec: inside double quotes, escape `"`, `` ` ``, `$` and `\`).
#[cfg(any(not(windows), test))]
fn exec_quote(exe: &str) -> String {
    exe.chars()
        .flat_map(|c| match c {
            '\\' => vec!['\\'; 4],
            '"' | '`' | '$' => vec!['\\', '\\', c],
            c => vec![c],
        })
        .collect()
}

#[cfg(any(not(windows), test))]
const DESKTOP: &str = "io.github.netottt.ytune-tui-open.desktop";

#[cfg(any(not(windows), test))]
fn desktop_entry(exe: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName=YTune TUI\nExec=\"{}\" open %u\nTerminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/ytune;\n", exec_quote(exe))
}

/// Writes a user desktop entry for `<exe> open %u` and makes it the ytune:// handler (xdg-mime,
/// best-effort; nothing happens without it).
#[cfg(not(windows))]
pub fn register(exe: &std::path::Path) -> bool {
    use std::process::{Command, Stdio};
    let base = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")));
    let Some(base) = base else { return false };
    let f = base.join("applications").join(DESKTOP);
    let body = desktop_entry(&exe.display().to_string());
    if std::fs::read_to_string(&f).ok().as_deref() != Some(body.as_str()) {
        f.parent().map(std::fs::create_dir_all);
        if std::fs::write(&f, &body).is_err() {
            return false;
        }
    }
    let current = Command::new("xdg-mime").args(["query", "default", "x-scheme-handler/ytune"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    if current.as_ref().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == DESKTOP) {
        return true;
    }
    let ok = current.is_ok()
        && Command::new("xdg-mime").args(["default", DESKTOP, "x-scheme-handler/ytune"]).stdin(Stdio::null()).stderr(Stdio::null())
            .status().is_ok_and(|s| s.success());
    ytune_core::log::log("scheme", serde_json::json!({ "registered": ok }));
    ok
}

/// Registers the running exe (the TUI start): the app opened last owns the link.
pub fn register_current() {
    if cfg!(test) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        register(&exe);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(win_command(r"C:\U\YTune TUI\ytune.exe"), r#""C:\U\YTune TUI\ytune.exe" open "%1""#);
        let d = desktop_entry("/home/a b/$x/ytune");
        assert!(d.contains("Exec=\"/home/a b/\\\\$x/ytune\" open %u\n"), "{d}");
        assert!(d.contains("MimeType=x-scheme-handler/ytune;"));
        assert!(d.contains("Terminal=false"));
    }
}
