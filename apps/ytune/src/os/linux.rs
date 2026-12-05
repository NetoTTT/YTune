// Linux side of the app's OS specifics: XDG data folder, XDG autostart entry, GTK clipboard, malloc_trim
// instead of HeapCompact, GDK work areas, X11 cursor and focus queries, popup hints and MPRIS.
use crate::app::APP_ID;
use crate::log::log;
use serde_json::json;
use slint::{ComponentHandle, Timer, TimerMode};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::Duration;
use ytune_platform::x11;

/// No installer: the update only points to the download page, opened in the browser.
pub const INSTALLS_UPDATES: bool = false;

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var).filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(fallback),
    }
}

/// $XDG_DATA_HOME/<APP_ID> (~/.local/share/io.github.netottt.ytune-lite).
pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join(APP_ID)
}

fn autostart_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("autostart").join(format!("{APP_ID}.desktop"))
}

pub fn autostart_on() -> bool {
    autostart_file().is_file()
}

pub fn set_autostart(on: bool) -> bool {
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
pub fn set_clipboard(text: &str) -> bool {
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
pub fn compact_heap_soon() {
    thread_local! { static T: Timer = Timer::default(); }
    T.with(|t| {
        t.start(TimerMode::SingleShot, Duration::from_millis(1500), || {
            let n = unsafe { malloc_trim(0) };
            log("heap-compact", json!({ "trimmed": n }));
        })
    });
}

/// Work area (physical) of the monitor that contains the point (or the primary one), through GDK.
pub fn work_area(x: i32, y: i32) -> (i32, i32, i32, i32) {
    use gtk::prelude::MonitorExt;
    let d = gtk::is_initialized_main_thread().then(gtk::gdk::Display::default).flatten();
    let m = d.as_ref().and_then(|d| {
        let k = d.monitor(0).map(|m| m.scale_factor()).unwrap_or(1).max(1);
        d.monitor_at_point(x / k, y / k).or_else(|| d.primary_monitor())
    });
    match m {
        Some(m) => {
            let (r, k) = (m.workarea(), m.scale_factor().max(1));
            (r.x() * k, r.y() * k, r.width() * k, r.height() * k)
        }
        None => (0, 0, 1920, 1040),
    }
}

/// Cursor position (physical) on the root window, through X11.
pub fn cursor_pos() -> (i32, i32) {
    x11::pointer().map(|(x, y, _)| (x, y)).unwrap_or((0, 0))
}

/// Skip-click diagnostics: cursor position, whether the left button is down and how long ago the last
/// physical input (mouse/keyboard) happened (-1 if unknown).
pub fn input_state() -> ((i32, i32), bool, i64) {
    let (x, y, down) = x11::pointer().unwrap_or((0, 0, false));
    ((x, y), down, x11::idle_ms().map(|v| v as i64).unwrap_or(-1))
}

/// Kind of the next Slint window created (see `player::NEXT_WINDOW`): 1 = floating player, 2 = skip notice.
pub fn next_window(kind: u8) {
    crate::player::NEXT_WINDOW.store(kind, std::sync::atomic::Ordering::Relaxed);
}

/// The skip notice was shown: popup hints, without taking the focus.
pub fn toast_shown<C: ComponentHandle + 'static>(t: &C, _x: i32, _y: i32, _pw: i32, _ph: i32) {
    let weak = t.as_weak();
    crate::player::popup_hints_soon(false, move || weak.upgrade().and_then(|w| crate::player::xid_of(w.window())));
}

/// The skip notice is dropped on the next turn of the event loop; nothing to do right away.
pub fn toast_hide(_w: &slint::Window) {}

/// X11: no taskbar entry, kept above, and ask the window manager for the focus.
pub fn mini_shown<C: ComponentHandle + 'static>(win: &C, _x: i32, _y: i32, _pw: i32, _ph: i32) {
    if let Some(id) = crate::player::xid_of(win.window()) {
        x11::activate(id);
    }
    let weak = win.as_weak();
    crate::player::popup_hints_soon(true, move || weak.upgrade().and_then(|w| crate::player::xid_of(w.window())));
}

/// Focus watch of the floating player through X11 (input focus, pointer and button state on the root
/// window), 200 ms on `timer`: `on_lost_focus` once another window takes the focus, or on a press outside it.
pub fn mini_focus_watch<C: ComponentHandle + 'static>(timer: &Timer, win: &C, on_lost_focus: impl Fn() + 'static) {
    let weak = win.as_weak();
    let had2 = Cell::new(false);
    let was_down = Cell::new(true);
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        let Some(w) = weak.upgrade() else { return };
        let Some(h) = crate::player::xid_of(w.window()) else { return };
        let fg = x11::focus();
        if fg == Some(h) {
            had2.set(true);
        } else if had2.get() {
            log("mini-focus", json!({ "lost_to": fg, "me": h }));
            on_lost_focus();
            return;
        }
        let Some((px, py, down)) = x11::pointer() else { return };
        let inside = x11::rect(h).is_some_and(|(x, y, w, h)| px >= x && px < x + w && py >= y && py < y + h);
        let pressed_now = down && !was_down.get();
        was_down.set(down);
        if pressed_now && !inside {
            log("mini-focus", json!({ "press_outside": [px, py] }));
            on_lost_focus();
        }
    });
}

// MPRIS (D-Bus org.mpris.MediaPlayer2.ytune): the desktop's sound applet, media keys and lock screen see
// the track and drive play/pause/next/prev. Fed from the same spot as Discord.
thread_local! {
    static CONTROLS: RefCell<Option<MediaControls>> = const { RefCell::new(None) };
}

/// Registers on the session bus; D-Bus calls arrive on souvlaki's thread and hop to the UI thread.
pub fn media_start(on_cmd: impl Fn(super::MediaCmd) + Send + Clone + 'static) {
    use super::MediaCmd;
    let cfg = PlatformConfig { dbus_name: "ytune", display_name: "YTune", hwnd: None };
    let mut c = match MediaControls::new(cfg) {
        Ok(c) => c,
        Err(e) => return log("mpris", json!({ "ok": false, "e": format!("{e:?}") })),
    };
    let r = c.attach(move |ev: MediaControlEvent| {
        let on_cmd = on_cmd.clone();
        let _ = slint::invoke_from_event_loop(move || {
            log("mpris-cmd", json!({ "ev": format!("{ev:?}") }));
            let cmd = match ev {
                MediaControlEvent::Toggle => MediaCmd::Toggle,
                MediaControlEvent::Play => MediaCmd::Play,
                MediaControlEvent::Pause | MediaControlEvent::Stop => MediaCmd::Pause,
                MediaControlEvent::Next => MediaCmd::Next,
                MediaControlEvent::Previous => MediaCmd::Prev,
                MediaControlEvent::SetPosition(MediaPosition(t)) => MediaCmd::SetPosition(t),
                MediaControlEvent::Raise => MediaCmd::Raise,
                MediaControlEvent::Quit => MediaCmd::Quit,
                _ => return,
            };
            on_cmd(cmd);
        });
    });
    log("mpris", json!({ "ok": r.is_ok(), "e": r.err().map(|e| format!("{e:?}")) }));
    CONTROLS.with(|x| *x.borrow_mut() = Some(c));
}

pub fn media_stop() {
    CONTROLS.with(|x| x.borrow_mut().take());
}

/// Current track and play state (called with every presence change: track, play/pause, seek).
pub fn media_update(p: &crate::discord::Presence) {
    CONTROLS.with(|x| {
        let mut x = x.borrow_mut();
        let Some(c) = x.as_mut() else { return };
        let _ = c.set_metadata(MediaMetadata {
            title: Some(&p.title),
            artist: Some(&p.artist),
            album: None,
            cover_url: (!p.thumb.is_empty()).then_some(p.thumb.as_str()),
            duration: (p.d > 0.0).then(|| Duration::from_secs_f64(p.d)),
        });
        let pos = Some(MediaPosition(Duration::from_secs((crate::discord::now_secs() - p.start).max(0) as u64)));
        let _ = c.set_playback(if p.playing { MediaPlayback::Playing { progress: pos } } else { MediaPlayback::Paused { progress: pos } });
    });
}

/// Where Linux users get a new version: there is no installer to run, the update only points here.
pub const DOWNLOAD_PAGE: &str = "https://github.com/NetoTTT/YTune/releases";

/// Linux: only whether the feed has a newer version (its Windows installer is of no use here); the
/// update's url is the download page.
pub fn check_update(agent: &ureq::Agent, url: &str) -> Result<Option<crate::updater::Update>, String> {
    use crate::updater::{is_newer, Update, VERSION};
    use ytune_core::i18n::{tr, trf};
    let mut r = agent.get(url).call().map_err(|e| trf("falha ao buscar {}: {}", &[url, &e.to_string()]))?;
    let j: serde_json::Value = r.body_mut().read_json().map_err(|e| trf("latest.json inválido: {}", &[&e.to_string()]))?;
    let version = j["version"].as_str().ok_or_else(|| tr("latest.json sem \"version\""))?.to_string();
    if !is_newer(&version, VERSION) {
        return Ok(None);
    }
    let notes = j["notes"].as_str().unwrap_or("").to_string();
    Ok(Some(Update { version, notes, url: DOWNLOAD_PAGE.to_string(), signature: String::new() }))
}
