// `--install-icons` / `--uninstall-icons`: installs the TUI's icon font ("YTune TUI Icons") for the
// current user, so the TUI can draw the same icons. A terminal draws text with its own font: on Windows
// the font is added as a fallback to Windows Terminal's profiles (with the user's consent, see
// fontsetup::patch_wt) and a "YTune" profile fragment stays as a launcher shortcut. On Linux fontconfig
// falls back to any installed font by itself.
use std::path::PathBuf;

const FONT: &[u8] = include_bytes!("../assets/icons/ytune-tui-icons.ttf");
#[cfg(not(windows))]
const FILE: &str = "ytune-tui-icons.ttf";

#[cfg(windows)]
const REG_KEY: &str = r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts";
#[cfg(windows)]
const REG_NAME: &str = "YTune TUI Icons (TrueType)";
#[cfg(windows)]
const OLD: (&str, &str) = ("ytune-icons.ttf", "YTune Icons (TrueType)");

#[cfg(windows)]
fn local() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default())
}

#[cfg(windows)]
fn font_dir() -> PathBuf {
    local().join(r"Microsoft\Windows\Fonts")
}

/// A loaded font file stays locked by every app that uses it, so each build of the font gets its own
/// file name (content hash) and older files are removed when they are free.
#[cfg(windows)]
fn font_path() -> PathBuf {
    let h = FONT.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3));
    font_dir().join(format!("ytune-tui-icons-{:08x}.ttf", h as u32))
}

/// Unloads and deletes earlier copies of the font (all of them when `keep` is None).
#[cfg(windows)]
fn remove_old(keep: Option<&std::path::Path>) {
    let Ok(rd) = std::fs::read_dir(font_dir()) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if (name.starts_with("ytune-tui-icons") || name == OLD.0) && Some(p.as_path()) != keep {
            activate(&p, false);
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(windows)]
pub fn fragment_path() -> PathBuf {
    local().join(r"Microsoft\Windows Terminal\Fragments\YTune\ytune.json")
}

#[cfg(not(windows))]
fn font_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"));
    base.join("fonts").join(FILE)
}

fn write(path: &PathBuf, data: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(windows)]
fn reg(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new("reg").args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// Loads (or unloads) the font in the running session and tells open apps: the registry entry alone
/// only takes effect at the next sign-in.
#[cfg(windows)]
fn activate(path: &std::path::Path, on: bool) {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::Graphics::Gdi::{AddFontResourceW, RemoveFontResourceW};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_FONTCHANGE};
    let p = HSTRING::from(path.as_os_str());
    unsafe {
        if on {
            AddFontResourceW(&p);
        } else {
            let _ = RemoveFontResourceW(&p);
        }
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_FONTCHANGE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None);
    }
}

/// The "YTune" Windows Terminal profile fragment: starts the installed `ytune.exe` when there is one
/// (`--install`), else this exe.
#[cfg(windows)]
pub fn write_fragment() -> Result<(), String> {
    let exe = match crate::cmd_install::installed_exe() {
        Some(p) => p,
        None => std::env::current_exe().map_err(|e| e.to_string())?,
    };
    let profile = serde_json::json!({
        "profiles": [{
            "guid": crate::fontsetup::PROFILE_GUID,
            "name": "YTune",
            // a shell that starts the TUI, so quitting it leaves a prompt that keeps the icon font
            "commandline": format!("powershell.exe -NoLogo -NoExit -Command \"& '{}'\"", exe.display()),
            "font": { "face": "Cascadia Mono, YTune TUI Icons" },
            "hidden": false
        }]
    });
    write(&fragment_path(), serde_json::to_string_pretty(&profile).unwrap().as_bytes())
}

/// Installs the font for the current user (and the "YTune" Windows Terminal launcher profile).
/// An older build of the icon font is installed (this build's glyphs, e.g. new brush symbols, are
/// missing until it is replaced).
pub fn outdated() -> bool {
    installed() && std::fs::read(font_path()).ok().as_deref() != Some(FONT)
}

/// The automatic update at start, from inside a running terminal: only writes the new file and points
/// the registration at it. Nothing is loaded, unloaded or broadcast (Windows Terminal's renderer breaks
/// when the font it is drawing with is removed under it); the new glyphs show after a restart, and
/// older copies stay (a few KB) until the next `--install-icons`, which unloads them: deleting a file a
/// running terminal draws with is what breaks it.
pub fn update_quiet() -> Result<(), String> {
    let font = font_path();
    if std::fs::read(&font).ok().as_deref() != Some(FONT) {
        write(&font, FONT)?;
    }
    #[cfg(windows)]
    reg(&["add", REG_KEY, "/v", REG_NAME, "/t", "REG_SZ", "/d", &font.to_string_lossy(), "/f"])?;
    #[cfg(not(windows))]
    let _ = std::process::Command::new("fc-cache").arg("-f").status();
    Ok(())
}


pub fn install() -> Result<String, String> {
    let font = font_path();
    if std::fs::read(&font).ok().as_deref() != Some(FONT) {
        write(&font, FONT)?;
    }
    #[cfg(windows)]
    {
        remove_old(Some(&font));
        // the first test build installed the desktop app's font under another name
        let _ = reg(&["delete", REG_KEY, "/v", OLD.1, "/f"]);
        reg(&["add", REG_KEY, "/v", REG_NAME, "/t", "REG_SZ", "/d", &font.to_string_lossy(), "/f"])?;
        activate(&font, true);
        write_fragment()?;
        Ok(format!("Font installed: {}\nWindows Terminal profile \"YTune\" added (a shortcut): {}", font.display(), fragment_path().display()))
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("fc-cache").arg("-f").status();
        Ok(format!("Font installed: {}", font.display()))
    }
}

/// Adds the font to every Windows Terminal settings file (defaults + profiles with their own face),
/// with a backup of each. A line per file.
pub fn patch_wt_all() -> Result<String, String> {
    #[cfg(windows)]
    {
        let local = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default());
        let files = crate::fontsetup::wt_settings_paths(&local);
        if files.is_empty() {
            return Err("Windows Terminal settings.json not found".into());
        }
        let stamp = crate::fontsetup::stamp();
        let mut out = vec![];
        for f in files {
            match crate::fontsetup::patch_file(&f, crate::fontsetup::patch_wt, &stamp)? {
                Some(b) => out.push(format!("{}: font added (backup {})", f.display(), b.display())),
                None => out.push(format!("{}: already set", f.display())),
            }
        }
        Ok(out.join("\n"))
    }
    #[cfg(not(windows))]
    Err("Windows Terminal is Windows only".into())
}

/// Adds the font to VS Code's terminal font family (with a backup).
pub fn patch_vscode() -> Result<String, String> {
    let f = crate::fontsetup::vscode_settings_path().ok_or("VS Code settings.json not found")?;
    match crate::fontsetup::patch_file(&f, crate::fontsetup::patch_vscode, &crate::fontsetup::stamp())? {
        Some(b) => Ok(format!("{}: font added (backup {})", f.display(), b.display())),
        None => Ok(format!("{}: already set", f.display())),
    }
}

pub fn uninstall() -> Result<String, String> {
    #[cfg(windows)]
    remove_old(None);
    #[cfg(not(windows))]
    let _ = std::fs::remove_file(font_path());
    #[cfg(windows)]
    {
        let _ = reg(&["delete", REG_KEY, "/v", REG_NAME, "/f"]);
        let _ = std::fs::remove_file(fragment_path());
        if let Some(d) = fragment_path().parent() {
            let _ = std::fs::remove_dir(d);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("fc-cache").arg("-f").status();
    }
    Ok("YTune icons removed.".into())
}

/// The font is installed for this user: Windows: the HKCU Fonts value and its file; elsewhere: the
/// file or fontconfig knows it.
/// Size and write time of the installed font file: a new install changes it (re-asks the visual check).
pub fn font_stamp() -> String {
    std::fs::metadata(font_path())
        .map(|m| format!("{}-{}", m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)))
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn installed() -> bool {
    let Ok(out) = std::process::Command::new("reg").args(["query", REG_KEY, "/v", REG_NAME]).output() else { return false };
    if !out.status.success() {
        return false;
    }
    font_file_from(&String::from_utf8_lossy(&out.stdout)).map(|p| p.is_file()).unwrap_or(false)
}

#[cfg(windows)]
fn font_file_from(reg_out: &str) -> Option<PathBuf> {
    reg_out.lines().filter_map(|l| l.split_once("REG_SZ").map(|(_, p)| p.trim().to_string())).map(|p| {
        let p = PathBuf::from(&p);
        if p.is_absolute() { p } else { PathBuf::from(std::env::var("WINDIR").unwrap_or_default()).join("Fonts").join(p) }
    }).next()
}

#[cfg(not(windows))]
pub fn installed() -> bool {
    if font_path().is_file() {
        return true;
    }
    std::process::Command::new("fc-list").output().map(|o| String::from_utf8_lossy(&o.stdout).contains("YTune TUI Icons")).unwrap_or(false)
}

/// Windows Terminal only loads fonts when it starts: Some(true) when its (earliest) process started
/// before the installed font file was written.
#[cfg(windows)]
pub fn wt_started_before_install() -> Option<bool> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let out = std::process::Command::new("reg").args(["query", REG_KEY, "/v", REG_NAME]).output().ok()?;
    let font = font_file_from(&String::from_utf8_lossy(&out.stdout))?;
    let installed = std::fs::metadata(&font).ok()?.modified().ok()?;
    let mut earliest: Option<u64> = None;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let name = String::from_utf16_lossy(&e.szExeFile[..e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len())]);
            if name.eq_ignore_ascii_case("WindowsTerminal.exe") {
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                    let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                    if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() {
                        let t = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
                        earliest = Some(earliest.map_or(t, |m| m.min(t)));
                    }
                    let _ = CloseHandle(h);
                }
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    // FILETIME: 100 ns since 1601
    let started = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(earliest?.checked_sub(116_444_736_000_000_000)? * 100);
    Some(started < installed)
}

/// `--check-icons` details: where the font file is and whether the system sees it.
pub fn check_lines() -> Vec<(String, bool)> {
    let mut v = vec![];
    #[cfg(not(windows))]
    {
        let f = font_path();
        v.push((format!("font file {}", f.display()), f.is_file()));
        let fc = std::process::Command::new("fc-list").output().map(|o| String::from_utf8_lossy(&o.stdout).contains("YTune TUI Icons"));
        match fc {
            Ok(seen) => v.push(("fontconfig sees \"YTune TUI Icons\" (fc-list)".into(), seen)),
            Err(_) => v.push(("fc-list not found: cannot ask fontconfig".into(), false)),
        }
    }
    #[cfg(windows)]
    {
        v.push((format!("font registered for this user ({REG_NAME})"), installed()));
    }
    v
}
