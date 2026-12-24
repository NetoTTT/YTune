// `--install` / `--uninstall` (Windows): copies the running exe into a per-user folder as ytune.exe
// (and yt.exe when that name is free), keeps ytune-tui.exe there too, and adds the folder to the user
// PATH. Linux packages ship the commands themselves.
#[cfg(windows)]
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join(r"Programs\YTune TUI")
}

/// The installed `ytune.exe`, when there is one.
#[cfg(windows)]
pub fn installed_exe() -> Option<PathBuf> {
    let p = dir().join("ytune.exe");
    p.is_file().then_some(p)
}

#[cfg(windows)]
pub fn installed() -> bool {
    installed_exe().is_some()
}

#[cfg(not(windows))]
pub fn installed() -> bool {
    true
}

#[cfg(windows)]
fn same_dir(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    n(a) == n(b)
}

/// A `yt` command found on PATH outside our folder (e.g. a yt-dlp shim).
#[cfg(windows)]
fn yt_taken() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    for d in std::env::split_paths(&path) {
        if d.as_os_str().is_empty() || same_dir(&d, &dir()) {
            continue;
        }
        for e in exts.split(';').filter(|e| !e.is_empty()).chain([".ps1"]) {
            let p = d.join(format!("yt{}", e.to_ascii_lowercase()));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Copies `src` to `dst`; a running (locked) `dst` is moved aside first.
#[cfg(windows)]
fn copy(src: &Path, dst: &Path) -> Result<(), String> {
    if same_dir(src, dst) {
        return Ok(());
    }
    if std::fs::copy(src, dst).is_ok() {
        return Ok(());
    }
    // a running exe cannot be overwritten but can be renamed; an older process may still run from
    // the previous `.old` (locked too), then a timestamped name is used, as `ytune update` does
    let mut old = dst.with_extension("exe.old");
    if std::fs::remove_file(&old).is_err() && old.exists() {
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        old = dst.with_extension(format!("exe.old-{ts}"));
    }
    std::fs::rename(dst, &old).map_err(|e| format!("{}: {e} (still running? run `ytune off` and try again)", dst.display()))?;
    std::fs::copy(src, dst).map(|_| ()).map_err(|e| format!("{}: {e}", dst.display()))
}

#[cfg(windows)]
mod env {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WPARAM};
    use windows::Win32::System::Registry::*;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

    /// The user PATH as stored (unexpanded); None when it is not set.
    pub fn get() -> Result<Option<String>, String> {
        unsafe {
            let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
            let mut len = 0u32;
            let r = RegGetValueW(HKEY_CURRENT_USER, w!("Environment"), w!("Path"), flags, None, None, Some(&mut len));
            if r == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            r.ok().map_err(|e| e.to_string())?;
            let mut buf = vec![0u16; len as usize / 2 + 1];
            RegGetValueW(HKEY_CURRENT_USER, w!("Environment"), w!("Path"), flags, None, Some(buf.as_mut_ptr() as _), Some(&mut len)).ok().map_err(|e| e.to_string())?;
            let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            Ok(Some(String::from_utf16_lossy(&buf[..end])))
        }
    }

    pub fn set(v: &str) -> Result<(), String> {
        let data: Vec<u16> = v.encode_utf16().chain([0]).collect();
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, w!("Environment"), w!("Path"), REG_EXPAND_SZ.0, Some(data.as_ptr() as _), (data.len() * 2) as u32)
                .ok()
                .map_err(|e| e.to_string())?;
            let env = HSTRING::from("Environment");
            let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(PCWSTR(env.as_ptr()).0 as isize), SMTO_ABORTIFHUNG, 2000, None);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn path_has(path: &str, d: &Path) -> bool {
    path.split(';').any(|p| same_dir(Path::new(p.trim()), d))
}

/// `path` minus the entries for `d`, everything else byte for byte (empty entries and a trailing `;`
/// included), so install + uninstall gives the original value back.
#[cfg(windows)]
fn path_without(path: &str, d: &Path) -> String {
    let parts: Vec<&str> = path.split(';').collect();
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if same_dir(Path::new(p.trim()), d) && !p.trim().is_empty() {
            continue;
        }
        out.push_str(p);
        if i + 1 < parts.len() {
            out.push(';');
        }
    }
    out
}

#[cfg(windows)]
pub fn install() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let mut out = vec![];
    copy(&exe, &d.join("ytune-tui.exe"))?;
    copy(&exe, &d.join("ytune.exe"))?;
    let mut names = vec!["ytune", "ytune-tui"];
    match yt_taken() {
        Some(p) => out.push(format!("\"yt\" skipped: already taken by {}", p.display())),
        None => {
            copy(&exe, &d.join("yt.exe"))?;
            names.insert(1, "yt");
        }
    }
    let _ = std::fs::write(d.join("version.txt"), env!("CARGO_PKG_VERSION"));
    if crate::scheme::register(&d.join("ytune.exe")) {
        out.push("ytune:// links (\"Open in YTune\") now play in YTune TUI.".into());
    }
    out.insert(0, format!("Installed {} {} in {}", names.join(", "), env!("CARGO_PKG_VERSION"), d.display()));
    let path = env::get()?.unwrap_or_default();
    if path_has(&path, &d) {
        out.push("Already on the user PATH.".into());
    } else {
        let sep = if path.is_empty() || path.ends_with(';') { "" } else { ";" };
        env::set(&format!("{path}{sep}{}", d.display()))?;
        out.push("Added to the user PATH: new terminals pick it up (this one does not).".into());
    }
    if crate::icons_install::fragment_path().is_file() {
        crate::icons_install::write_fragment()?;
        out.push("Windows Terminal \"YTune\" profile now starts the installed ytune.exe.".into());
    }
    Ok(out.join("\n"))
}

#[cfg(windows)]
pub fn uninstall() -> Result<String, String> {
    let d = dir();
    let mut out = vec![];
    crate::scheme::unregister(&d.join("ytune.exe"));
    for n in ["ytune.exe", "yt.exe", "ytune-tui.exe", "ytune.exe.old", "yt.exe.old", "ytune-tui.exe.old"] {
        let p = d.join(n);
        if p.is_file() {
            if let Err(e) = std::fs::remove_file(&p) {
                out.push(format!("{}: {e} (still running? run `ytune off` and try again)", p.display()));
            }
        }
    }
    let _ = std::fs::remove_dir(&d);
    if let Some(path) = env::get()? {
        if path_has(&path, &d) {
            env::set(&path_without(&path, &d))?;
            out.push("Removed from the user PATH.".into());
        }
    }
    if crate::icons_install::fragment_path().is_file() {
        crate::icons_install::write_fragment()?;
    }
    out.insert(0, format!("Commands removed from {}", d.display()));
    Ok(out.join("\n"))
}

#[cfg(not(windows))]
pub fn install() -> Result<String, String> {
    Err("--install is for Windows; on Linux use the .deb or the tarball's install.sh".into())
}

#[cfg(not(windows))]
pub fn uninstall() -> Result<String, String> {
    install()
}

#[cfg(all(test, windows))]
mod tests {
    use super::path_without;
    use std::path::Path;

    #[test]
    fn path_round_trip() {
        let d = Path::new(r"C:\U\YTune TUI");
        assert_eq!(path_without(r"a;;b;C:\U\YTune TUI", d), "a;;b;");
        assert_eq!(path_without(r"x;c:\u\ytune tui\;y", d), "x;y");
        assert_eq!(path_without(r"C:\U\YTune TUI;y", d), "y");
        assert_eq!(path_without("a;b", d), "a;b");
    }
}

/// The installed copy's version (written by --install from 0.1.3 on; older copies have none).
#[cfg(windows)]
pub fn installed_version() -> Option<String> {
    std::fs::read_to_string(dir().join("version.txt")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Started from somewhere else than the install folder (e.g. a fresh download in Downloads)?
#[cfg(windows)]
pub fn running_outside() -> bool {
    std::env::current_exe().map(|e| e.parent().map(|p| !same_dir(p, &dir())).unwrap_or(true)).unwrap_or(false)
}

/// Before the UI opens, when this exe isn't the installed one: offer to install it (or replace the
/// installed copy, stopping the background service first), then restart from the installed copy.
/// Returns the exit code when it ran the installed copy (the caller exits with it).
#[cfg(windows)]
pub fn offer(cfg: &mut crate::config::Config, args: &[String]) -> Option<i32> {
    use std::io::{BufRead, IsTerminal, Write};
    use ytune_core::i18n::{tr, trf};
    if !std::io::stdin().is_terminal() || !running_outside() {
        return None;
    }
    let me = env!("CARGO_PKG_VERSION");
    let have = installed_exe().is_some();
    let theirs = installed_version();
    if have && theirs.as_deref() == Some(me) {
        return None;
    }
    if (!have && cfg.cmd_asked) || (have && cfg.replace_declined == me) {
        return None;
    }
    let q = if have {
        let v = theirs.unwrap_or_else(|| tr("anterior"));
        trf("YTune TUI {} está instalado em {}. Substituir pela versão {}? A música em segundo plano para.", &[&v, &dir().display().to_string(), me])
    } else {
        trf("Instalar o YTune TUI {} em {}? Adiciona os comandos ytune e yt.", &[me, &dir().display().to_string()])
    };
    let yes = tr("S");
    print!("{q} [{yes}/n] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    let a = line.trim().to_lowercase();
    let ok = a.is_empty() || a.starts_with(&yes.to_lowercase()) || matches!(a.chars().next(), Some('s' | 'y' | 'j' | 'o'));
    if !ok {
        if have {
            cfg.replace_declined = me.to_string();
        } else {
            cfg.cmd_asked = true;
        }
        let _ = crate::config::save(cfg);
        return None;
    }
    if have {
        // the service runs the installed exe: stop it so the copy is replaced and the new one starts
        // it, going on with what played (hand-over)
        let _ = crate::service::cli::run(crate::service::cli::Cli::Off { save: true }, &crate::service::ipc::endpoint(), &|| Ok(()));
        std::thread::sleep(std::time::Duration::from_millis(800));
    }
    match install() {
        Ok(m) => println!("{m}"),
        Err(e) => {
            eprintln!("ytune-tui: {e}");
            return None;
        }
    }
    cfg.cmd_asked = true;
    let _ = crate::config::save(cfg);
    let exe = installed_exe()?;
    println!("{}", tr("Abrindo a versão instalada…"));
    let code = std::process::Command::new(exe).args(&args[1..]).status().map(|s| s.code().unwrap_or(0)).unwrap_or(1);
    Some(code)
}
