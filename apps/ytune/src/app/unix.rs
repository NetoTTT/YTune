// Linux counterparts of the Windows-only helpers in mod.rs: XDG data folder, XDG autostart entry,
// GTK clipboard, malloc_trim instead of HeapCompact.
use super::APP_ID;
use crate::log::log;
use serde_json::json;
use std::path::PathBuf;

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var).filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(fallback),
    }
}

/// $XDG_DATA_HOME/<APP_ID> (~/.local/share/io.github.netottt.ytune-lite).
pub(super) fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join(APP_ID)
}

fn autostart_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("autostart").join(format!("{APP_ID}.desktop"))
}

pub(super) fn autostart_on() -> bool {
    autostart_file().is_file()
}

pub(super) fn set_autostart(on: bool) -> bool {
    let f = autostart_file();
    if !on {
        return std::fs::remove_file(&f).is_ok() || !f.exists();
    }
    // an AppImage runs from a temporary mount: the entry has to start the AppImage file itself
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok()).map(|p| p.display().to_string()).unwrap_or_default();
    // Exec quoting (desktop entry spec): \ " ` $ escaped inside the quotes, then \ doubled again
    let exe: String = exe.chars().flat_map(|c| match c {
        '\\' => vec!['\\'; 4],
        '"' | '`' | '$' => vec!['\\', '\\', c],
        c => vec![c],
    }).collect();
    let body = format!("[Desktop Entry]\nType=Application\nName=YTune\nExec=\"{exe}\" --minimized\nX-GNOME-Autostart-enabled=true\n");
    f.parent().map(std::fs::create_dir_all);
    std::fs::write(&f, body).is_ok()
}

/// Copies text to the clipboard through GTK (initialized by the player pump at startup).
pub(super) fn set_clipboard(text: &str) -> bool {
    if !gtk::is_initialized_main_thread() {
        return false;
    }
    let c = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    c.set_text(text);
    c.store();
    true
}

extern "C" {
    fn malloc_trim(pad: usize) -> i32;
}

/// Gives freed heap pages back to the system (glibc keeps them otherwise). Debounced like on Windows.
pub(super) fn compact_heap_soon() {
    use slint::{Timer, TimerMode};
    use std::time::Duration;
    thread_local! { static T: Timer = Timer::default(); }
    T.with(|t| {
        t.start(TimerMode::SingleShot, Duration::from_millis(1500), || {
            let n = unsafe { malloc_trim(0) };
            log("heap-compact", json!({ "trimmed": n }));
        })
    });
}
