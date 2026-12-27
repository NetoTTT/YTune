// Linux side of the app's OS specifics: XDG data folder, XDG autostart entry, GTK clipboard, malloc_trim
// instead of HeapCompact, GDK work areas, X11 cursor and focus queries, popup hints and MPRIS.
use crate::app::APP_ID;
use crate::log::log;
use serde_json::json;
use slint::{ComponentHandle, Timer, TimerMode};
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

/// Opens a web page in the default browser (xdg-open); the child is reaped off-thread.
pub fn open_url(url: &str) -> bool {
    std::process::Command::new("xdg-open").arg(url).stdin(std::process::Stdio::null()).spawn()
        .map(|mut c| std::thread::spawn(move || c.wait())).is_ok()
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

/// Points the ytune:// scheme (share page links) at this copy. The .deb declares it in its own
/// desktop entry; a portable copy (tar.gz or AppImage) writes a user entry and registers it with
/// xdg-mime, best-effort. Written only when it differs.
pub fn register_scheme() {
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok());
    let Some(exe) = exe else { return };
    if exe.starts_with("/usr") {
        // packaged: the system desktop entry handles x-scheme-handler/ytune; take the link back if
        // another app (YTune TUI) became the default since
        reclaim_packaged();
        return;
    }
    // Exec quoting (desktop entry spec), as in set_autostart
    let exe: String = exe.display().to_string().chars().flat_map(|c| match c {
        '\\' => vec!['\\'; 4],
        '"' | '`' | '$' => vec!['\\', '\\', c],
        c => vec![c],
    }).collect();
    let name = format!("{APP_ID}.desktop");
    let f = xdg("XDG_DATA_HOME", ".local/share").join("applications").join(&name);
    let body = format!("[Desktop Entry]\nType=Application\nName=YTune\nExec=\"{exe}\" %u\nCategories=Audio;AudioVideo;\nMimeType=x-scheme-handler/ytune;\nNoDisplay=true\n");
    if std::fs::read_to_string(&f).ok().as_deref() == Some(body.as_str()) {
        return;
    }
    f.parent().map(std::fs::create_dir_all);
    let ok = std::fs::write(&f, body).is_ok()
        && std::process::Command::new("xdg-mime").args(["default", &name, "x-scheme-handler/ytune"]).stdin(std::process::Stdio::null())
            .status().map(|s| s.success()).unwrap_or(false);
    log("scheme", json!({ "registered": ok }));
}

fn reclaim_packaged() {
    use std::process::{Command, Stdio};
    let Ok(dir) = std::fs::read_dir("/usr/share/applications") else { return };
    let name = dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| {
        n.ends_with(".desktop") && std::fs::read_to_string(format!("/usr/share/applications/{n}")).is_ok_and(|b| b.contains("x-scheme-handler/ytune"))
    });
    let Some(name) = name else { return };
    let cur = Command::new("xdg-mime").args(["query", "default", "x-scheme-handler/ytune"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let Ok(cur) = cur else { return };
    if String::from_utf8_lossy(&cur.stdout).trim() != name {
        let ok = Command::new("xdg-mime").args(["default", &name, "x-scheme-handler/ytune"]).stdin(Stdio::null()).stderr(Stdio::null())
            .status().is_ok_and(|s| s.success());
        log("scheme", json!({ "reclaimed": ok }));
    }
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
// the track and drive play/pause/next/prev. Fed from the same spot as Discord. The D-Bus side lives in
// ytune-media (shared with the TUI); this keeps the controls on the UI thread.
thread_local! {
    static CONTROLS: RefCell<Option<ytune_media::Media>> = const { RefCell::new(None) };
}

/// Registers on the session bus; D-Bus calls arrive on souvlaki's thread and hop to the UI thread.
pub fn media_start(on_cmd: impl Fn(super::MediaCmd) + Send + Sync + Clone + 'static) {
    use super::MediaCmd;
    use ytune_media::MediaCmd as M;
    let cfg = ytune_media::Config { dbus_name: "ytune", display_name: "YTune" };
    let r = ytune_media::Media::start(cfg, move |ev| {
        let on_cmd = on_cmd.clone();
        let _ = slint::invoke_from_event_loop(move || {
            log("mpris-cmd", json!({ "ev": format!("{ev:?}") }));
            on_cmd(match ev {
                M::Toggle => MediaCmd::Toggle,
                M::Play => MediaCmd::Play,
                M::Pause | M::Stop => MediaCmd::Pause,
                M::Next => MediaCmd::Next,
                M::Prev => MediaCmd::Prev,
                M::SetPosition(t) => MediaCmd::SetPosition(t),
                M::Raise => MediaCmd::Raise,
                M::Quit => MediaCmd::Quit,
            });
        });
    });
    log("mpris", json!({ "ok": r.is_ok(), "e": r.as_ref().err() }));
    if let Ok(m) = r {
        CONTROLS.with(|x| *x.borrow_mut() = Some(m));
    }
}

pub fn media_stop() {
    CONTROLS.with(|x| x.borrow_mut().take());
}

/// Current track and play state (called with every presence change: track, play/pause, seek).
pub fn media_update(p: &crate::discord::Presence) {
    CONTROLS.with(|x| {
        let mut x = x.borrow_mut();
        let Some(c) = x.as_mut() else { return };
        c.update(&ytune_media::MediaInfo {
            track_id: p.video_id.clone(),
            title: p.title.clone(),
            artist: p.artist.clone(),
            album: None,
            cover_url: p.thumb.clone(),
            duration: p.d,
            playing: p.playing,
            position: (crate::discord::now_secs() - p.start).max(0) as f64,
        });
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

/// Extensions are Windows-only for now: no picker here.
pub fn pick_path(_folder: bool) -> Option<PathBuf> {
    None
}

/// "Adicionar pasta" (Library > Locais): GTK's native folder chooser (the desktop portal when there is
/// one), driven by the GTK pump in the Slint loop, so nothing blocks; `done` gets the folder (None
/// when cancelled) on the UI thread.
pub fn pick_folder(done: Box<dyn FnOnce(Option<PathBuf>) + Send>) {
    use gtk::prelude::*;
    // one picker at a time
    if !gtk::is_initialized_main_thread() || PICKER.with(|x| x.borrow().is_some()) {
        return done(None);
    }
    let d = gtk::FileChooserNative::new(Some(&crate::i18n::tr("Adicionar pasta")), None::<&gtk::Window>, gtk::FileChooserAction::SelectFolder, None, None);
    d.set_modal(true);
    let done = std::cell::Cell::new(Some(done));
    d.connect_response(move |d, r| {
        let p = (r == gtk::ResponseType::Accept).then(|| d.filename()).flatten();
        d.destroy();
        PICKER.with(|x| x.borrow_mut().take());
        if let Some(f) = done.take() {
            f(p);
        }
    });
    d.show();
    // GTK holds no reference of its own to the dialog: kept until it answers
    PICKER.with(|x| *x.borrow_mut() = Some(d));
}

thread_local! {
    static PICKER: std::cell::RefCell<Option<gtk::FileChooserNative>> = const { std::cell::RefCell::new(None) };
}
