// `--install-icons` / `--uninstall-icons`: installs the TUI's icon font ("YTune TUI Icons") for the
// current user, so the TUI can draw the same icons. A terminal draws text with its own font and an app
// cannot change it, so on Windows a Windows Terminal profile fragment ("YTune") is added that runs
// ytune-tui with that font as fallback. On Linux fontconfig falls back to any installed font by itself.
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
fn fragment_path() -> PathBuf {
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
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let profile = serde_json::json!({
            "profiles": [{
                "guid": "{6f3a2c1e-7b4d-4e8a-9c21-5d7e0b3a9f10}",
                "name": "YTune",
                // a shell that starts the TUI, so quitting it leaves a prompt that keeps the icon font
                "commandline": format!("powershell.exe -NoLogo -NoExit -Command \"& '{}'\"", exe.display()),
                "font": { "face": "Cascadia Mono, YTune TUI Icons" },
                "hidden": false
            }]
        });
        write(&fragment_path(), serde_json::to_string_pretty(&profile).unwrap().as_bytes())?;
        Ok(format!(
            "Font installed: {}\nWindows Terminal profile \"YTune\" added: {}\nWindows Terminal only sees new fonts when it starts: close ALL its windows (it is one process), open it again and pick \"YTune\" in the tab menu.",
            font.display(),
            fragment_path().display()
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("fc-cache").arg("-f").status();
        Ok(format!("Font installed: {}\nRestart the terminal to see the icons.", font.display()))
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

/// `icons = "auto"`: is the icon font installed AND is this terminal likely drawing with it?
/// Windows: only the "YTune" Windows Terminal profile (WT_PROFILE_ID = our fragment's guid) has the
/// font as fallback, so other profiles/terminals get Unicode even with the font installed; the font
/// must also be registered (HKCU Fonts value) and its file present. Linux: fontconfig falls back to
/// any installed font, so the font being installed is enough. Checked once per run.
pub fn lite_active() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(detect)
}

#[cfg(windows)]
const PROFILE_GUID: &str = "{6f3a2c1e-7b4d-4e8a-9c21-5d7e0b3a9f10}";

#[cfg(windows)]
fn detect() -> bool {
    let in_profile = std::env::var("WT_PROFILE_ID").map(|v| v.trim().eq_ignore_ascii_case(PROFILE_GUID)).unwrap_or(false);
    if !in_profile {
        return false;
    }
    let Ok(out) = std::process::Command::new("reg").args(["query", REG_KEY, "/v", REG_NAME]).output() else { return false };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|l| l.split_once("REG_SZ").map(|(_, p)| p.trim().to_string()))
        .any(|p| {
            let p = PathBuf::from(&p);
            let p = if p.is_absolute() { p } else { PathBuf::from(std::env::var("WINDIR").unwrap_or_default()).join("Fonts").join(p) };
            p.is_file()
        })
}

#[cfg(not(windows))]
fn detect() -> bool {
    if font_path().is_file() {
        return true;
    }
    std::process::Command::new("fc-list")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("YTune TUI Icons"))
        .unwrap_or(false)
}
