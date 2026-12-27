// Windows side of the app's OS specifics: LOCALAPPDATA data folder, Run-key autostart, Win32 clipboard,
// HeapCompact, monitor work areas, cursor and focus queries, and the popup window styles.
use crate::app::APP_ID;
use crate::log::log;
use serde_json::json;
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Data folder of the pre-release builds (moved to APP_ID on first start).
const OLD_APP_ID: &str = "io.github.netottt.ytune-native-mvp";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "YTuneLite";

/// The update is a signed installer, downloaded and run by the app.
pub const INSTALLS_UPDATES: bool = true;


/// Gives freed heap pages back to Windows (decoded covers of a page we left are large, and the
/// process heap otherwise keeps them committed as private memory). Debounced: runs 1.5 s after the
/// last call.
pub fn compact_heap_soon() {
    thread_local! { static T: Timer = Timer::default(); }
    T.with(|t| {
        t.start(TimerMode::SingleShot, Duration::from_millis(1500), || {
            let n = unsafe {
                windows::Win32::System::Memory::GetProcessHeap()
                    .map(|h| windows::Win32::System::Memory::HeapCompact(h, windows::Win32::System::Memory::HEAP_FLAGS(0)))
                    .unwrap_or(0)
            };
            log("heap-compact", json!({ "largest_free": n }));
        })
    });
}

fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output().map(|o| o.status.success()).unwrap_or(false)
}

/// Opens a web page in the default browser (url.dll, no console window); the child is reaped off-thread.
pub fn open_url(url: &str) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000)
        .stdin(std::process::Stdio::null()).spawn()
        .map(|mut c| std::thread::spawn(move || c.wait())).is_ok()
}

pub fn autostart_on() -> bool {
    reg(&["query", RUN_KEY, "/v", RUN_NAME])
}

pub fn set_autostart(on: bool) -> bool {
    if on {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        let cmd = format!("\"{exe}\" --minimized");
        reg(&["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &cmd, "/f"])
    } else {
        reg(&["delete", RUN_KEY, "/v", RUN_NAME, "/f"])
    }
}

const SCHEME_KEY: &str = r"HKCU\Software\Classes\ytune";

/// Points the ytune:// scheme (share page links) at this exe, per user. HKCU wins over HKLM, so this
/// also takes over from an older YTune build registered machine-wide. Written only when it differs.
pub fn register_scheme() {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    let cmd = format!("\"{exe}\" \"%1\"");
    let cmd_key = format!(r"{SCHEME_KEY}\shell\open\command");
    let current = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("reg").args(["query", &cmd_key, "/ve"]).creation_flags(0x0800_0000).output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    // reg prints "    (Default)    REG_SZ    <value>" (the label is localized): compare the value only
    let same = current.lines().any(|l| l.trim_end().ends_with(&cmd) && l.contains("REG_SZ"));
    let url_protocol = reg(&["query", SCHEME_KEY, "/v", "URL Protocol"]);
    if same && url_protocol {
        return;
    }
    let icon = format!("\"{exe}\",0");
    let ok = reg(&["add", SCHEME_KEY, "/ve", "/t", "REG_SZ", "/d", "URL:YTune", "/f"])
        && reg(&["add", SCHEME_KEY, "/v", "URL Protocol", "/t", "REG_SZ", "/d", "", "/f"])
        && reg(&["add", &format!(r"{SCHEME_KEY}\DefaultIcon"), "/ve", "/t", "REG_SZ", "/d", &icon, "/f"])
        && reg(&["add", &cmd_key, "/ve", "/t", "REG_SZ", "/d", &cmd, "/f"]);
    log("scheme", json!({ "registered": ok }));
}

pub fn data_dir() -> PathBuf {
    let base = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()));
    let dir = base.join(APP_ID);
    // pre-release builds kept login and settings under another name: move them once
    if !dir.exists() {
        let old = base.join(OLD_APP_ID);
        if old.exists() {
            let _ = std::fs::rename(&old, &dir);
        }
    }
    dir
}

/// Copies text to the Windows clipboard (Unicode).
pub fn set_clipboard(text: &str) -> bool {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = (|| {
            let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2).ok()?;
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(h);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).ok()
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

/// Work area (physical) of the monitor that contains the point (or the primary one).
pub fn work_area(x: i32, y: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() {
            let r = mi.rcWork;
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            (0, 0, 1920, 1040)
        }
    }
}

/// Cursor position (physical).
pub fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

/// Skip-click diagnostics: cursor position, whether the left button is down and how long ago the last
/// physical input (mouse/keyboard) happened (-1 if unknown).
pub fn input_state() -> ((i32, i32), bool, i64) {
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VK_LBUTTON};
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        let idle = if GetLastInputInfo(&mut li).as_bool() {
            windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(li.dwTime) as i64
        } else {
            -1
        };
        ((pt.x, pt.y), GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0, idle)
    }
}

/// Kind of the next Slint window (see the Linux side); Windows styles windows after they exist.
pub fn next_window(_kind: u8) {}

/// The skip notice was shown at (x, y) with physical size (w, h).
pub fn toast_shown<C: ComponentHandle + 'static>(t: &C, x: i32, y: i32, pw: i32, ph: i32) {
    if let Some(h) = crate::player::hwnd_of(t.window()) {
        unsafe {
            // no taskbar button and never takes the focus from what the user is doing
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize);
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, pw, ph, SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
    }
}

/// Hides the skip notice right away (it is dropped on the next turn of the event loop).
pub fn toast_hide(w: &slint::Window) {
    if let Some(h) = crate::player::hwnd_of(w) {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// The floating player was shown at (x, y) with physical size (w, h).
pub fn mini_shown<C: ComponentHandle + 'static>(win: &C, x: i32, y: i32, pw: i32, ph: i32) {
    if let Some(h) = crate::player::hwnd_of(win.window()) {
        unsafe {
            // No taskbar button (tool window), then bring it to the front with the focus.
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize);
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, pw, ph, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Focus watch of the floating player (200 ms on `timer`): `on_lost_focus` once another window takes
/// the focus, or on a mouse press outside it.
pub fn mini_focus_watch<C: ComponentHandle + 'static>(timer: &Timer, win: &C, on_lost_focus: impl Fn() + 'static) {
    let weak = win.as_weak();
    let had2 = Cell::new(false);
    let was_down = Cell::new(true);   // a press already held when it opens (the tray click) does not count
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        let Some(w) = weak.upgrade() else { return };
        let Some(h) = crate::player::hwnd_of(w.window()) else { return };
        let fg = unsafe { GetForegroundWindow() };
        if fg == h {
            had2.set(true);
        } else if had2.get() {
            on_lost_focus();
            return;
        }
        // a mouse press outside the popup also closes it (it may never have had the focus)
        let (down, inside) = unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
            let down = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 || (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mut r = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(h, &mut r);
            (down, pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom)
        };
        let pressed_now = down && !was_down.get();
        was_down.set(down);
        if pressed_now && !inside {
            on_lost_focus();
        }
    });
}

/// System media controls: none on Windows yet (the Linux side is MPRIS).
pub fn media_start(_on_cmd: impl Fn(super::MediaCmd) + Send + Clone + 'static) {}

pub fn media_stop() {}

pub fn media_update(_p: &crate::discord::Presence) {}

/// Update check against the feed (the update's url is the signed installer).
pub fn check_update(agent: &ureq::Agent, url: &str) -> Result<Option<crate::updater::Update>, String> {
    ytune_core::updater::check(agent, url, crate::updater::VERSION)
}

/// Native "open" dialog: a folder (`folder`) or a .zip file. None when cancelled. Blocking: call it
/// off the UI thread.
pub fn pick_path(folder: bool) -> Option<PathBuf> {
    use windows::core::w;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = (|| -> windows::core::Result<PathBuf> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut o = d.GetOptions()?;
            o |= FOS_FORCEFILESYSTEM;
            if folder {
                o |= FOS_PICKFOLDERS;
            } else {
                d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Zip"), pszSpec: w!("*.zip") }])?;
            }
            d.SetOptions(o)?;
            d.Show(None)?;
            let p = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            Ok(PathBuf::from(s))
        })();
        CoUninitialize();
        r.ok().filter(|p| !p.as_os_str().is_empty())
    }
}

/// "Adicionar pasta" (Library > Locais): the system's folder picker on a worker thread; `done` gets
/// the folder (None when cancelled) on the UI thread.
pub fn pick_folder(done: Box<dyn FnOnce(Option<PathBuf>) + Send>) {
    std::thread::spawn(move || {
        let p = pick_path(true);
        let _ = slint::invoke_from_event_loop(move || done(p));
    });
}
