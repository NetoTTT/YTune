// Hidden YouTube Music player on Linux: a GTK window kept shown off-screen hosting a wry WebKitGTK
// view with the official music.youtube.com watch page, driven through the same player_bridge.js as on
// Windows. Slint runs on winit, so GTK (WebKit, the tray, the sign-in window) is pumped from a Slint
// timer (`init`). Ads are never skipped or blocked automatically; `skip_ad` only runs after the user
// pressed "Pular anúncio".
use crate::log::log;
use gtk::prelude::*;
use serde_json::{json, Value};
use slint::{Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use webkit2gtk::{CookieManagerExt, WebViewExt, WebsiteDataManagerExt};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

pub use ytune_core::player::is_logged;
pub use ytune_platform::chrome::Handle;

/// Player option "GPU off". Kept for the shared settings; WebKitGTK keeps its default acceleration
/// policy (forcing "never" alone kills its web process).
pub static GPU_OFF: AtomicBool = AtomicBool::new(true);

/// Starts GTK and pumps it from the Slint event loop. Pending GTK events are drained without blocking
/// on every tick, with a cap so a busy page never starves the Slint side.
pub fn init() {
    if let Err(e) = gtk::init() {
        log("error", json!({ "where": "gtk-init", "e": e.to_string() }));
        return;
    }
    let t = Timer::default();
    let first = Cell::new(true);
    t.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        if first.replace(false) {
            x_errors_split();
        }
        let mut n = 0;
        while n < 64 && gtk::events_pending() {
            gtk::main_iteration_do(false);
            n += 1;
        }
    });
    std::mem::forget(t);
}

/// Xlib has one error handler per process. winit's (installed when its loop starts, after GTK's) keeps
/// the last error of any display and fails its next call with it, so an error WebKit's GL makes on the
/// GTK display could panic a Slint window call. Errors of the GTK display are dropped here (GTK traps
/// them itself), the rest go on to winit. Runs once from inside the Slint loop, after winit's setup.
fn x_errors_split() {
    use std::ffi::{c_int, c_void};
    use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
    type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    extern "C" {
        fn dlsym(h: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
    }
    static GDK_DPY: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static PREV: AtomicUsize = AtomicUsize::new(0);
    static DROPPED: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn on_error(d: *mut c_void, e: *mut c_void) -> c_int {
        if d == GDK_DPY.load(Ordering::Relaxed) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return 0;
        }
        match PREV.load(Ordering::Relaxed) {
            0 => 0,
            p => std::mem::transmute::<usize, Handler>(p)(d, e),
        }
    }
    unsafe {
        let set = dlsym(std::ptr::null_mut(), c"XSetErrorHandler".as_ptr());
        let xdpy = dlsym(std::ptr::null_mut(), c"gdk_x11_display_get_xdisplay".as_ptr());
        let Some(gdk) = gtk::gdk::Display::default() else { return };
        if set.is_null() || xdpy.is_null() || !gdk.type_().name().contains("X11") {
            return;
        }
        let xdpy: unsafe extern "C" fn(*mut c_void) -> *mut c_void = std::mem::transmute(xdpy);
        let set: unsafe extern "C" fn(Option<Handler>) -> Option<Handler> = std::mem::transmute(set);
        use gtk::glib::translate::ToGlibPtr;
        let gp: *mut gtk::gdk::ffi::GdkDisplay = gdk.to_glib_none().0;
        GDK_DPY.store(xdpy(gp as *mut c_void), Ordering::Relaxed);
        let prev = set(Some(on_error));
        PREV.store(prev.map(|f| f as usize).unwrap_or(0), Ordering::Relaxed);
    }
    log("x-errors", json!({ "split": true }));
}

/// Native handle for the Windows-only window tweaks (title bar, backdrop, z-order): none on Linux.
pub fn hwnd_of(_w: &slint::Window) -> Option<Handle> {
    None
}

/// X11 window id of a Slint window (None on Wayland or before the native window exists).
pub fn xid_of(w: &slint::Window) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let h = w.window_handle();
    match h.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(x) => Some(x.window as u32),
        RawWindowHandle::Xcb(x) => Some(x.window.get()),
        _ => None,
    }
}

/// Kind of the next Slint window created (set right before `Component::new()`): 1 = the floating
/// player (utility window), 2 = the skip notice (notification: never takes the focus).
pub static NEXT_WINDOW: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// winit attributes hook (main.rs): X11 window type of popups, picked from `NEXT_WINDOW`.
pub fn window_attrs(a: slint::winit_030::winit::window::WindowAttributes) -> slint::winit_030::winit::window::WindowAttributes {
    use slint::winit_030::winit::platform::x11::{WindowAttributesExtX11, WindowType};
    match NEXT_WINDOW.swap(0, std::sync::atomic::Ordering::Relaxed) {
        1 => a.with_x11_window_type(vec![WindowType::Utility]),
        2 => a.with_x11_window_type(vec![WindowType::Notification]).with_active(false),
        _ => a,
    }
}

/// Popup hints (no taskbar entry, above) now and again shortly after, once the window manager has
/// mapped the window, plus a focus request with `focus`; `xid` looks the window up each time (it may
/// be gone by then).
pub fn popup_hints_soon(focus: bool, xid: impl Fn() -> Option<u32> + 'static) {
    let xid = Rc::new(xid);
    for ms in [0u64, 150, 600] {
        let xid = xid.clone();
        Timer::single_shot(Duration::from_millis(ms), move || {
            if let Some(h) = xid() {
                ytune_platform::x11::popup_hints(h);
                if focus && ms > 0 && ytune_platform::x11::focus() != Some(h) {
                    ytune_platform::x11::activate(h);
                }
            }
        });
    }
}

thread_local! { static CTX: Cell<Option<&'static RefCell<WebContext>>> = const { Cell::new(None) }; }

/// One WebContext (= one WebKit data directory) for the player, the login window and the cookie probe,
/// so the Google session set by the login window is the player's session too.
pub fn web_ctx(dir: &std::path::Path) -> std::cell::RefMut<'static, WebContext> {
    let c = CTX.with(|c| match c.get() {
        Some(x) => x,
        None => {
            jsc_defaults();
            std::fs::create_dir_all(dir).ok();
            let x: &'static RefCell<WebContext> = Box::leak(Box::new(RefCell::new(WebContext::new(Some(dir.to_path_buf())))));
            c.set(Some(x));
            x
        }
    });
    c.borrow_mut()
}

/// WebView2 keeps one shared browser environment; WebKit has nothing to forget.
pub fn reset_env() {}

/// Async cookie read (WebKit cookie manager); `done` runs later on the UI thread.
pub fn get_cookies(wv: &WebView, done: impl FnOnce(Result<HashMap<String, String>, String>) + 'static) {
    let Some(cm) = wv.webview().website_data_manager().and_then(|m| m.cookie_manager()) else {
        return done(Err("no cookie manager".into()));
    };
    cm.cookies("https://music.youtube.com", None::<&gtk::gio::Cancellable>, move |r| {
        let r = r.map_err(|e| e.to_string()).map(|list| {
            let mut out = HashMap::new();
            for mut c in list {
                if let (Some(n), Some(v)) = (c.name(), c.value()) {
                    out.insert(n.to_string(), v.to_string());
                }
            }
            out
        });
        // leave the GLib callback before the app reacts (it may drop this very WebView)
        Timer::single_shot(Duration::from_millis(0), move || done(r));
    });
}

/// Logout: removes every cookie of the shared profile (Google session included).
pub fn delete_all_cookies(wv: &WebView) -> Result<(), String> {
    let m = wv.webview().website_data_manager().ok_or("no data manager")?;
    webkit2gtk::WebsiteDataManagerExtManual::clear(&m, webkit2gtk::WebsiteDataTypes::COOKIES, gtk::glib::TimeSpan::from_seconds(0), None::<&gtk::gio::Cancellable>, |r| {
        if let Err(e) = r {
            log("error", json!({ "where": "delete-cookies", "e": e.to_string() }));
        }
    });
    Ok(())
}

pub type Slot = Rc<RefCell<Option<WebView>>>;

/// Undecorated window off-screen: still "shown" for WebKit (playback and timers keep running), but out
/// of the taskbar, the pager and the focus chain.
fn offscreen_window(w: i32, h: i32) -> gtk::Window {
    // Popup = override-redirect: the window manager does not manage it, so it cannot pull it back
    // on-screen (Muffin put a Toplevel at 0,0) and it never shows in the taskbar.
    let win = gtk::Window::new(gtk::WindowType::Popup);
    win.set_title("YTune player");
    win.set_accept_focus(false);
    win.set_default_size(w, h);
    win.move_(-4000, -4000);
    win
}

fn with_page_load(b: WebViewBuilder<'_>, on_page: Option<Rc<dyn Fn(String)>>) -> WebViewBuilder<'_> {
    match on_page {
        Some(cb) => b.with_on_page_load_handler(move |ev, u| {
            if matches!(ev, wry::PageLoadEvent::Finished) {
                cb(u);
            }
        }),
        None => b,
    }
}

/// Bare web view in a hidden off-screen window on the shared profile: reads or deletes cookies when
/// the player does not exist yet (startup with a saved session, logout before any play).
pub struct Probe {
    win: gtk::Window,
    pub wv: Slot,
}

impl Probe {
    pub fn new(dir: &std::path::Path, ready: Box<dyn FnOnce()>) -> Result<Probe, String> {
        let win = offscreen_window(64, 64);
        let mut ctx = web_ctx(dir);
        let built = WebViewBuilder::new_with_web_context(&mut ctx).with_url("about:blank").build_gtk(&win);
        drop(ctx);
        let wv = built.map_err(|e| e.to_string())?;
        win.show_all();
        win.move_(-4000, -4000);
        // the caller stores the probe first, then `ready` looks it up
        Timer::single_shot(Duration::from_millis(0), ready);
        Ok(Probe { win, wv: Rc::new(RefCell::new(Some(wv))) })
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.wv.borrow_mut().take();
        unsafe { self.win.destroy() };
    }
}

/// The sign-in window as the app sees it (shown again when the user asks to sign in twice).
pub struct LoginWin(gtk::Window);

impl LoginWin {
    pub fn show(&self) -> Result<(), String> {
        self.0.present();
        Ok(())
    }
    pub fn hide(&self) -> Result<(), String> {
        self.0.hide();
        Ok(())
    }
}

/// Google sign-in window (accounts.google.com -> music.youtube.com) on the shared profile. The user
/// signs in there; each finished page load is reported and the app checks the cookies once it lands on
/// music.youtube.com. Nothing here types or submits anything.
pub struct Login {
    pub host: LoginWin,
    pub wv: Slot,
}

pub const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com";

impl Login {
    pub fn open(dir: &std::path::Path, on_page: Rc<dyn Fn(String)>, on_close: impl Fn() + 'static) -> Result<Login, String> {
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title(&crate::i18n::tr("Entrar com o Google - YTune"));
        win.set_default_size(520, 720);
        win.set_position(gtk::WindowPosition::Center);
        let icon = gtk::gdk_pixbuf::PixbufLoader::new();
        if icon.write(include_bytes!("../../assets/icon-64.png")).is_ok() && icon.close().is_ok() {
            win.set_icon(icon.pixbuf().as_ref());
        }
        win.connect_delete_event(move |_, _| {
            on_close();
            gtk::glib::Propagation::Stop
        });
        let mut ctx = web_ctx(dir);
        let built = with_page_load(WebViewBuilder::new_with_web_context(&mut ctx).with_url(LOGIN_URL), Some(on_page)).build_gtk(&win);
        drop(ctx);
        let wv = built.map_err(|e| e.to_string())?;
        win.show_all();
        log("login", json!({ "webview": true }));
        Ok(Login { host: LoginWin(win), wv: Rc::new(RefCell::new(Some(wv))) })
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.wv.borrow_mut().take();
        unsafe { self.host.0.destroy() };
    }
}

pub struct Player {
    win: gtk::Window,
    wv: RefCell<Option<WebView>>,
    ad_layout: Cell<bool>,
    pending: RefCell<Vec<String>>,
    data_dir: std::path::PathBuf,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.wv.borrow_mut().take();
        unsafe { self.win.destroy() };
    }
}

impl Player {
    /// Creates the off-screen window; the web view is created on the next event-loop turn, straight on
    /// the watch page of `first_id` (no idle about:blank process).
    pub fn start(data_dir: std::path::PathBuf, first_id: &str, on_msg: Rc<dyn Fn(Value)>) -> Rc<Player> {
        let p = Rc::new(Player {
            win: offscreen_window(480, 360),
            wv: RefCell::new(None),
            ad_layout: Cell::new(false),
            pending: RefCell::new(Vec::new()),
            data_dir,
        });
        let url = format!("https://music.youtube.com/watch?v={first_id}");
        let pp = Rc::downgrade(&p);
        Timer::single_shot(Duration::from_millis(0), move || {
            if let Some(pp) = pp.upgrade() {
                if pp.wv.borrow().is_none() {
                    pp.create(&url, on_msg);
                }
            }
        });
        p
    }

    fn place(&self) {
        // Desktop size while an ad runs so YouTube lays out its skip button; small otherwise.
        let (w, h) = if self.ad_layout.get() { (1280, 720) } else { (480, 360) };
        self.win.resize(w, h);
        self.win.move_(-4000, -4000);
    }

    fn create(&self, url: &str, on_msg: Rc<dyn Fn(Value)>) {
        let slim_js = ytune_core::slim::script();
        let lean_js = format!("window.__YTL_LEAN_CSS = {};", serde_json::to_string(ytune_core::player::LEAN_CSS).unwrap());
        let on_fail = on_msg.clone();
        let mut ctx = web_ctx(&self.data_dir);
        let built = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_url(url)
            .with_autoplay(true)
            .with_initialization_script(&lean_js)
            .with_initialization_script(&slim_js)
            .with_initialization_script(ytune_core::player::BRIDGE_JS)
            .with_ipc_handler(move |req| on_msg(serde_json::from_str(req.body()).unwrap_or_default()))
            .build_gtk(&self.win);
        drop(ctx);
        let wv = match built {
            Ok(w) => w,
            Err(e) => {
                log("error", json!({ "where": "webview", "e": e.to_string() }));
                return;
            }
        };
        watch_process(&wv, on_fail);
        tune_webview(&wv, &self.data_dir);
        ytune_service::player::ext::apply(&wv.webview(), &self.data_dir);
        self.win.show_all();
        self.place();
        log("webview", json!({ "data": self.data_dir, "engine": "webkitgtk" }));
        *self.wv.borrow_mut() = Some(wv);
        for js in self.pending.borrow_mut().drain(..) {
            self.eval(&js);
        }
    }

    pub fn eval(&self, js: &str) {
        match self.wv.borrow().as_ref() {
            Some(w) => {
                let _ = w.evaluate_script(js);
            }
            None => self.pending.borrow_mut().push(js.to_string()),
        }
    }

    pub fn cookies(&self, done: impl FnOnce(Result<HashMap<String, String>, String>) + 'static) {
        match self.wv.borrow().as_ref() {
            Some(w) => get_cookies(w, done),
            None => done(Err("player not ready".into())),
        }
    }

    pub fn reload(&self, id: &str) {
        if let Some(w) = self.wv.borrow().as_ref() {
            let _ = w.load_url(&format!("https://music.youtube.com/watch?v={id}"));
        }
    }

    pub fn delete_cookies(&self) -> Result<(), String> {
        match self.wv.borrow().as_ref() {
            Some(w) => delete_all_cookies(w),
            None => Err("player not ready".into()),
        }
    }

    pub fn cmd(&self, c: &str) {
        self.eval(&format!("window.__ytl && window.__ytl.cmd({c})"));
    }

    pub fn load(&self, id: &str) {
        self.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(id).unwrap()));
    }

    pub fn set_ad(&self, ad: bool) {
        if ad != self.ad_layout.get() {
            self.ad_layout.set(ad);
            self.place();
        }
    }

    /// User-initiated skip: re-checks that YouTube's own skip button is visible and enabled, then
    /// sends exactly one real (GDK) click on it (no retry, no timer).
    pub fn skip_ad(&self) {
        let wv = self.wv.borrow();
        let Some(wv) = wv.as_ref() else { return };
        SKIP_VIEW.with(|v| *v.borrow_mut() = Some(wv.webview()));
        // wry wants a Send callback: hop back to the UI thread with the JSON only
        let _ = wv.evaluate_script_with_callback("window.__ytuneSkipRect ? window.__ytuneSkipRect() : null", move |res| {
            let _ = slint::invoke_from_event_loop(move || {
                let Some(view) = SKIP_VIEW.with(|v| v.borrow_mut().take()) else { return };
                let v: Value = serde_json::from_str(&res).unwrap_or_default();
                let (Some(x), Some(y)) = (v["x"].as_f64(), v["y"].as_f64()) else {
                    log("skip", json!({ "found": false }));
                    return;
                };
                click(view.upcast_ref(), x, y);
                log("skip", json!({ "found": true, "onBtn": v["onBtn"] }));
            });
        });
    }
}

thread_local! { static SKIP_VIEW: RefCell<Option<webkit2gtk::WebView>> = const { RefCell::new(None) }; }

/// One left click at (x, y) in widget coordinates, delivered as real GDK button events.
fn click(w: &gtk::Widget, x: f64, y: f64) {
    let Some(gw) = w.window() else { return };
    let seat = gw.display().default_seat();
    for t in [gtk::gdk::EventType::ButtonPress, gtk::gdk::EventType::ButtonRelease] {
        let mut ev = gtk::gdk::Event::new(t);
        if let Some(s) = &seat {
            ev.set_device(s.pointer().as_ref());
        }
        unsafe {
            let b = ev.as_ptr() as *mut gtk::gdk::ffi::GdkEventButton;
            (*b).window = gtk::glib::translate::ToGlibPtr::<*mut gtk::gdk::ffi::GdkWindow>::to_glib_full(&gw);
            (*b).send_event = 1;
            (*b).time = gtk::current_event_time();
            (*b).x = x;
            (*b).y = y;
            (*b).button = 1;
            (*b).state = if t == gtk::gdk::EventType::ButtonRelease { gtk::gdk::ffi::GDK_BUTTON1_MASK } else { 0 };
        }
        gtk::main_do_event(&mut ev);
    }
}

/// The web process died: reported to the app as a bridge event, deferred so the handler never drops
/// its own web view.
fn watch_process(wv: &WebView, on_msg: Rc<dyn Fn(Value)>) {
    wv.webview().connect_web_process_terminated(move |_, reason| {
        let kind = gtk::glib::translate::IntoGlib::into_glib(reason);
        log("process-failed", json!({ "kind": kind, "fatal": true }));
        let m = on_msg.clone();
        Timer::single_shot(Duration::from_millis(0), move || m(json!({ "ev": "process-failed", "p": { "kind": kind } })));
    });
}

/// Image requests to the thumbnail hosts are not loaded (the page is never seen), like the 204 answers
/// of the Windows player: a WebKit content rule list, compiled once into the profile folder.
fn tune_webview(wv: &WebView, dir: &std::path::Path) {
    use gtk::glib::translate::{FromGlibPtrFull, ToGlibPtr};
    use webkit2gtk::ffi;
    const RULES: &str = r#"[
        {"trigger":{"url-filter":"^https://i\\.ytimg\\.com/","resource-type":["image"]},"action":{"type":"block"}},
        {"trigger":{"url-filter":"^https://lh3\\.googleusercontent\\.com/","resource-type":["image"]},"action":{"type":"block"}},
        {"trigger":{"url-filter":"^https://yt3\\.ggpht\\.com/","resource-type":["image"]},"action":{"type":"block"}},
        {"trigger":{"url-filter":"^https://yt3\\.googleusercontent\\.com/","resource-type":["image"]},"action":{"type":"block"}}
    ]"#;
    // yt-slim knobs append their URL blocks to the same rule list
    let (extra, tag) = ytune_core::slim::rules();
    let rules = if extra.is_empty() { RULES.to_string() } else { format!("{},{extra}]", RULES.trim_end().trim_end_matches(']')) };
    let name = std::ffi::CString::new(format!("ytune-images{tag}")).unwrap_or_default();
    // the content-filter API has no safe binding in webkit2gtk-rs: plain FFI, one async save
    unsafe extern "C" fn saved(src: *mut gtk::glib::gobject_ffi::GObject, res: *mut gtk::gio::ffi::GAsyncResult, data: gtk::glib::ffi::gpointer) {
        let ucm = Box::from_raw(data as *mut webkit2gtk::UserContentManager);
        let mut err = std::ptr::null_mut();
        let f = ffi::webkit_user_content_filter_store_save_finish(src as *mut _, res, &mut err);
        if f.is_null() {
            let e = gtk::glib::Error::from_glib_full(err);
            log("error", json!({ "where": "webview-filter", "e": e.to_string() }));
        } else {
            ffi::webkit_user_content_manager_add_filter(ucm.to_glib_none().0, f);
            ffi::webkit_user_content_filter_unref(f);
            log("webview-filter", json!({ "ok": true }));
        }
        gtk::glib::gobject_ffi::g_object_unref(src);
    }
    let Some(ucm) = wv.webview().user_content_manager() else { return };
    let path = std::ffi::CString::new(dir.join("content-filters").to_string_lossy().as_bytes()).unwrap_or_default();
    let bytes = gtk::glib::Bytes::from_owned(rules.into_bytes());
    unsafe {
        let store = ffi::webkit_user_content_filter_store_new(path.as_ptr());
        ffi::webkit_user_content_filter_store_save(store, name.as_ptr(), bytes.to_glib_none().0, std::ptr::null_mut(), Some(saved), Box::into_raw(Box::new(ucm)) as _);
    }
}

/// The WebKitGTK player behind the app-wide player interface.
impl ytune_core::player::PlayerBackend for Player {
    fn load(&self, id: &str) {
        Player::load(self, id)
    }
    fn cmd(&self, c: &str) {
        Player::cmd(self, c)
    }
    fn eval(&self, js: &str) {
        Player::eval(self, js)
    }
    fn reload(&self, id: &str) {
        Player::reload(self, id)
    }
    fn set_ad(&self, ad: bool) {
        Player::set_ad(self, ad)
    }
    fn skip_ad(&self) {
        Player::skip_ad(self)
    }
    fn cookies(&self, done: Box<dyn FnOnce(Result<ytune_core::player::Cookies, String>)>) {
        Player::cookies(self, done)
    }
    fn delete_cookies(&self) -> Result<(), String> {
        Player::delete_cookies(self)
    }
}

/// Starts GTK, then picks the Slint backend (software renderer on winit, popups typed by `window_attrs`).
pub fn select_backend() {
    init();
    slint::BackendSelector::new().renderer_name("software".into()).with_winit_window_attributes_hook(window_attrs).select().ok();
}

/// Issue #7: JavaScriptCore knobs for the hidden player, on by default. JSC reads `JSC_*` from the
/// environment in every WebKit process, so they must be set before the first WebContext exists.
/// Measured on Linux Mint (3 tracks, 180 s, total RSS of WebKit processes + service):
/// - jsc-no-ftl  (YTUNE_WK_NO_FTL=0 to disable): no FTL tier, -3..-5% RSS (938 -> 896 MB with others).
/// - jsc-jit-lean (YTUNE_WK_JIT_LEAN=0 to disable): later baseline/DFG tier-up, shallow inlining,
///   about -80 MB (930 -> 851 MB, -16% web anon), same CPU, playback/ads ok.
/// A `JSC_*` already present in the environment always wins.
fn jsc_defaults() {
    let on = |k: &str| std::env::var(k).map_or(true, |v| v != "0");
    let set = |k: &str, v: &str| {
        if std::env::var_os(k).is_none() {
            std::env::set_var(k, v);
        }
    };
    if on("YTUNE_WK_NO_FTL") {
        set("JSC_useFTLJIT", "false");
    }
    if on("YTUNE_WK_JIT_LEAN") {
        set("JSC_thresholdForJITAfterWarmUp", "5000");
        set("JSC_thresholdForOptimizeAfterWarmUp", "10000");
        set("JSC_maximumInliningDepth", "2");
    }
}
