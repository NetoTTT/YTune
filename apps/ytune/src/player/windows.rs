// Hidden YouTube Music player: a Slint window kept shown off-screen (never hidden: a hidden WebView2
// freezes playback) hosting a wry WebView2 with the official music.youtube.com watch page.
// The page is driven through player_bridge.js (`window.__ytl.cmd`). Ads are never skipped or blocked
// automatically; `skip_ad` only runs after the user pressed "Pular anúncio".
use crate::log::log;
use crate::{LoginHost, PlayerHost};
use serde_json::{json, Value};
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::rc::Rc;
use std::time::Duration;
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

pub struct Player {
    host: PlayerHost,
    wv: RefCell<Option<WebView>>,
    ad_layout: Cell<bool>,
    pending: RefCell<Vec<String>>,
    /// The watch page to open once the extension profile sync finished (the web view waits on
    /// about:blank: extensions are never added/removed under a loading music.youtube.com).
    nav: RefCell<Option<String>>,
    /// Page commands wait in `pending` until the held page finished its first navigation.
    held: Cell<bool>,
    data_dir: std::path::PathBuf,
}

/// Player option "GPU off" (read once at startup: every WebView2 on the shared profile must be created
/// with the same browser arguments, so a change applies after a restart).
pub static GPU_OFF: AtomicBool = AtomicBool::new(true);

pub fn browser_args() -> String {
    let mut a = String::from(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,SpareRendererForSitePerProcess \
         --autoplay-policy=no-user-gesture-required --disable-accelerated-video-decode",
    );
    if GPU_OFF.load(Ordering::Relaxed) {
        a.push_str(" --disable-gpu --disable-gpu-compositing");
    }
    a
}

thread_local! { static CTX: Cell<Option<&'static RefCell<WebContext>>> = const { Cell::new(None) }; }

/// One WebContext (= one WebView2 profile) for the player, the login window and the cookie probe,
/// so the Google session set by the login window is the player's session too.
pub fn web_ctx(dir: &std::path::Path) -> std::cell::RefMut<'static, WebContext> {
    let c = CTX.with(|c| match c.get() {
        Some(x) => x,
        None => {
            std::fs::create_dir_all(dir).ok();
            let x: &'static RefCell<WebContext> = Box::leak(Box::new(RefCell::new(WebContext::new(Some(dir.to_path_buf())))));
            c.set(Some(x));
            x
        }
    });
    c.borrow_mut()
}

thread_local! {
    static ENV: RefCell<Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>> = const { RefCell::new(None) };
}

/// Every WebView2 (player, login, probe) is built on ONE CoreWebView2Environment: with several
/// environments on the same profile, closing one controller crashes the shared browser (and the player).
fn with_shared_env(b: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    match ENV.with(|e| e.borrow().clone()) {
        Some(env) => b.with_environment(env),
        // the builder that creates the shared environment carries its options (M0 extension test)
        None => ytune_service::player::ext::builder(b),
    }
}

fn remember_env(wv: &WebView) {
    ENV.with(|e| {
        if e.borrow().is_none() {
            *e.borrow_mut() = Some(wv.environment());
        }
    });
}

/// Forget the shared environment once its browser process died (the next WebView makes a new one).
pub fn reset_env() {
    ENV.with(|e| *e.borrow_mut() = None);
}

pub use ytune_core::player::is_logged;

/// Async cookie read (CookieManager.GetCookies); `done` runs later on the UI thread.
pub fn get_cookies(wv: &WebView, done: impl FnOnce(Result<HashMap<String, String>, String>) + 'static) {
    use webview2_com::GetCookiesCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
    use windows_core::{Interface, HSTRING, PWSTR};
    let done: Rc<RefCell<Option<Box<dyn FnOnce(Result<HashMap<String, String>, String>)>>>> = Rc::new(RefCell::new(Some(Box::new(done))));
    let d2 = done.clone();
    let r: Result<(), String> = (|| unsafe {
        let core = wv.controller().CoreWebView2().map_err(|e| e.to_string())?;
        let cm = core.cast::<ICoreWebView2_2>().and_then(|c| c.CookieManager()).map_err(|e| e.to_string())?;
        let uri = HSTRING::from("https://music.youtube.com");
        let h = GetCookiesCompletedHandler::create(Box::new(move |res, list| {
            let mut out = HashMap::new();
            let r = (|| -> windows_core::Result<()> {
                res?;
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let c = list.GetValueAtIndex(i)?;
                        let (mut name, mut value) = (PWSTR::null(), PWSTR::null());
                        c.Name(&mut name)?;
                        c.Value(&mut value)?;
                        out.insert(webview2_com::take_pwstr(name), webview2_com::take_pwstr(value));
                    }
                }
                Ok(())
            })();
            let f = d2.borrow_mut().take();
            if let Some(d) = f {
                d(r.map(|_| out).map_err(|e| e.to_string()));
            }
            Ok(())
        }));
        cm.GetCookies(&uri, &h).map_err(|e| e.to_string())
    })();
    if let Err(e) = r {
        let f = done.borrow_mut().take();
        if let Some(d) = f {
            d(Err(e));
        }
    }
}

/// Logout: removes every cookie of the shared profile (Google session included).
pub fn delete_all_cookies(wv: &WebView) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
    use windows_core::Interface;
    unsafe {
        let core = wv.controller().CoreWebView2().map_err(|e| e.to_string())?;
        let cm = core.cast::<ICoreWebView2_2>().and_then(|c| c.CookieManager()).map_err(|e| e.to_string())?;
        cm.DeleteAllCookies().map_err(|e| e.to_string())
    }
}

pub type Slot = Rc<RefCell<Option<WebView>>>;

/// Builds a WebView2 into `win` once winit has created its native window (a few event-loop ticks
/// after `show`), then calls `ready`.
fn build_deferred(
    win: slint::Weak<impl ComponentHandle + 'static>,
    dir: std::path::PathBuf,
    url: &'static str,
    on_page: Option<Rc<dyn Fn(String)>>,
    slot: Slot,
    ready: Box<dyn FnOnce()>,
) {
    let t = Rc::new(Timer::default());
    let t2 = t.clone();
    let ready = RefCell::new(Some(ready));
    let tries = Cell::new(0);
    // weak: a window closed before its WebView exists must not get one (owner dropped the slot)
    let slot = Rc::downgrade(&slot);
    t.start(TimerMode::Repeated, Duration::from_millis(50), move || {
        tries.set(tries.get() + 1);
        let Some(w) = win.upgrade() else { return t2.stop() };
        let Some(slot) = slot.upgrade() else { return t2.stop() };
        if hwnd_of(w.window()).is_none() {
            if tries.get() > 200 {
                log("error", json!({ "where": "webview-deferred", "e": "no window handle" }));
                t2.stop();
            }
            return;
        }
        t2.stop();
        let mut ctx = web_ctx(&dir);
        let handle = w.window().window_handle();
        let mut b = with_shared_env(WebViewBuilder::new_with_web_context(&mut ctx)).with_url(url).with_additional_browser_args(&browser_args());
        if let Some(cb) = on_page.clone() {
            b = b.with_on_page_load_handler(move |ev, u| {
                if matches!(ev, wry::PageLoadEvent::Finished) {
                    cb(u);
                }
            });
        }
        let built = b.build(&handle);
        drop(ctx);
        match built {
            Ok(wv) => {
                remember_env(&wv);
                *slot.borrow_mut() = Some(wv);
                if let Some(r) = ready.borrow_mut().take() {
                    r();
                }
            }
            Err(e) => log("error", json!({ "where": "webview-deferred", "e": e.to_string() })),
        }
    });
    std::mem::forget(t);
}

/// Bare WebView2 in a hidden off-screen window on the shared profile: reads or deletes cookies when
/// the player does not exist yet (startup with a saved session, logout before any play).
pub struct Probe {
    host: PlayerHost,
    pub wv: Slot,
}

impl Probe {
    pub fn new(dir: &std::path::Path, ready: Box<dyn FnOnce()>) -> Result<Probe, String> {
        let host = PlayerHost::new().map_err(|e| e.to_string())?;
        host.window().set_size(slint::LogicalSize::new(64.0, 64.0));
        host.window().set_position(slint::PhysicalPosition::new(-4000, -4000));
        host.show().map_err(|e| e.to_string())?;
        let wv: Slot = Default::default();
        build_deferred(host.as_weak(), dir.to_path_buf(), "about:blank", None, wv.clone(), ready);
        Ok(Probe { host, wv })
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.wv.borrow_mut().take();
        let _ = self.host.hide();
    }
}

/// Google sign-in window (accounts.google.com -> music.youtube.com) on the shared profile. The user
/// signs in there; each finished page load is reported and the app checks the cookies once it lands on
/// music.youtube.com. Nothing here types or submits anything.
pub struct Login {
    pub host: LoginHost,
    pub wv: Slot,
}

pub const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com";

impl Login {
    pub fn open(dir: &std::path::Path, on_page: Rc<dyn Fn(String)>, on_close: impl Fn() + 'static) -> Result<Login, String> {
        let host = LoginHost::new().map_err(|e| e.to_string())?;
        host.window().set_size(slint::LogicalSize::new(520.0, 720.0));
        host.show().map_err(|e| e.to_string())?;
        host.window().on_close_requested(move || {
            on_close();
            slint::CloseRequestResponse::HideWindow
        });
        let wv: Slot = Default::default();
        build_deferred(host.as_weak(), dir.to_path_buf(), LOGIN_URL, Some(on_page), wv.clone(), Box::new(|| log("login", json!({ "webview": true }))));
        Ok(Login { host, wv })
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.wv.borrow_mut().take();
        let _ = self.host.hide();
    }
}

/// No taskbar button / thumbnail: tool window without WS_EX_APPWINDOW (winit sets it, and it wins
/// over both the tool style and the owner).
fn hide_from_taskbar(h: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let want = (ex & !(WS_EX_APPWINDOW.0 as isize)) | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize;
        if want != ex {
            SetWindowLongPtrW(h, GWL_EXSTYLE, want);
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// A plain window that is never shown, used as owner of the hidden player (no taskbar entry).
fn hidden_owner() -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::*;
    thread_local!(static OWNER: Cell<isize> = Cell::new(0));
    let cur = OWNER.with(|o| o.get());
    if cur != 0 {
        return Some(windows::Win32::Foundation::HWND(cur as _));
    }
    let h = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!("YTune player owner"), WS_POPUP, 0, 0, 0, 0, None, None, None, None) }.ok()?;
    OWNER.with(|o| o.set(h.0 as isize));
    Some(h)
}

pub fn hwnd_of(w: &slint::Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let h = w.window_handle();
    match h.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(x) => Some(windows::Win32::Foundation::HWND(x.hwnd.get() as _)),
        _ => None,
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.wv.borrow_mut().take();
        let _ = self.host.hide();
    }
}

impl Player {
    /// Starts the host window; the WebView2 is created on the first event-loop ticks, straight on
    /// the watch page of `first_id` (no idle about:blank process).
    pub fn start(data_dir: std::path::PathBuf, first_id: &str, on_msg: Rc<dyn Fn(Value)>) -> Rc<Player> {
        let p = Rc::new(Player {
            host: PlayerHost::new().unwrap(),
            wv: RefCell::new(None),
            ad_layout: Cell::new(false),
            pending: RefCell::new(Vec::new()),
            nav: RefCell::new(None),
            held: Cell::new(false),
            data_dir,
        });
        p.host.show().unwrap();
        p.place();
        let url = format!("https://music.youtube.com/watch?v={first_id}");
        // weak: the creation timer must not keep a dropped (recovered) player and its host window alive
        let pp = Rc::downgrade(&p);
        let t = Rc::new(Timer::default());
        let t2 = t.clone();
        t.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            let Some(pp) = pp.upgrade() else { return t2.stop() };
            if pp.wv.borrow().is_some() || pp.create(&url, on_msg.clone()) {
                t2.stop();
            }
        });
        std::mem::forget(t);
        p
    }

    fn place(&self) {
        // winit may put the taskbar style back when the window changes
        if let Some(h) = hwnd_of(self.host.window()) {
            hide_from_taskbar(h);
        }
        // Desktop size while an ad runs so YouTube lays out its skip button; tiny otherwise.
        let (w, h) = if self.ad_layout.get() { (1280.0, 720.0) } else { (480.0, 360.0) };
        self.host.window().set_size(slint::LogicalSize::new(w, h));
        self.host.window().set_position(slint::PhysicalPosition::new(-4000, -4000));
    }

    fn create(self: &Rc<Self>, url: &str, on_msg: Rc<dyn Fn(Value)>) -> bool {
        let Some(hwnd) = hwnd_of(self.host.window()) else { return false };
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::*;
            hide_from_taskbar(hwnd);
            // owned by a never-shown window: Windows gives owned windows no taskbar button / thumbnail
            // (winit may rewrite the extended style later, the owner stays)
            if let Some(o) = hidden_owner() {
                SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, o.0 as isize);
            }
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        self.place();
        let lean_js = format!("window.__YTL_LEAN_CSS = {};", serde_json::to_string(ytune_core::player::LEAN_CSS).unwrap());
        let handle = self.host.window().window_handle();
        let on_fail = on_msg.clone();
        let mut ctx = web_ctx(&self.data_dir);
        // first web view of the process: the extension sync runs before the watch page opens
        let gate = !ytune_service::player::ext::synced();
        let built = with_shared_env(WebViewBuilder::new_with_web_context(&mut ctx))
            .with_url(if gate { "about:blank" } else { url })
            .with_additional_browser_args(&browser_args())
            .with_initialization_script(&lean_js)
            .with_initialization_script(ytune_core::player::BRIDGE_JS)
            .with_ipc_handler(move |req| on_msg(serde_json::from_str(req.body()).unwrap_or_default()))
            .build(&handle);
        drop(ctx);
        let wv = match built {
            Ok(w) => w,
            Err(e) => {
                log("error", json!({ "where": "webview", "e": e.to_string() }));
                return true;
            }
        };
        remember_env(&wv);
        let mut waiting = false;
        if gate {
            if let Ok(core) = unsafe { wv.controller().CoreWebView2() } {
                let me = Rc::downgrade(self);
                waiting = ytune_service::player::ext::sync(&core, Box::new(move |n| {
                    if let Some(p) = me.upgrade() {
                        p.release(Some(n));
                    }
                }));
                if waiting {
                    self.drain_on_navigated(&core);
                }
            }
        }
        unsafe { tune_webview(&wv) };
        unsafe { watch_process(&wv, on_fail) };
        log("webview", json!({ "data": self.data_dir, "ext_sync": waiting }));
        if waiting {
            *self.nav.borrow_mut() = Some(url.to_string());
            self.held.set(true);
            *self.wv.borrow_mut() = Some(wv);
            // never stuck on about:blank if a completion handler does not come back
            let me = Rc::downgrade(self);
            Timer::single_shot(Duration::from_secs(20), move || {
                if let Some(p) = me.upgrade() {
                    p.release(None);
                }
            });
            return true;
        }
        if gate {
            let _ = wv.load_url(url);
        }
        *self.wv.borrow_mut() = Some(wv);
        for js in self.pending.borrow_mut().drain(..).collect::<Vec<_>>() {
            self.eval(&js);
        }
        true
    }

    /// The extension sync finished (Some(changes)) or timed out (None): opens the watch page.
    fn release(&self, n: Option<usize>) {
        let Some(url) = self.nav.borrow_mut().take() else { return };
        ytune_service::player::ext::log(json!({ "step": "sync-before-nav", "changed": n, "timeout": n.is_none(), "held": self.pending.borrow().len() }));
        if let Some(w) = self.wv.borrow().as_ref() {
            let _ = w.load_url(&url);
        }
    }

    /// Runs the held page commands once the watch page (opened by `release`) finished navigating.
    fn drain_on_navigated(self: &Rc<Self>, core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) {
        use webview2_com::NavigationCompletedEventHandler;
        let me = Rc::downgrade(self);
        let h = NavigationCompletedEventHandler::create(Box::new(move |_, _| {
            if let Some(p) = me.upgrade() {
                if p.held.get() && p.nav.borrow().is_none() {
                    p.held.set(false);
                    let js: Vec<String> = p.pending.borrow_mut().drain(..).collect();
                    for j in js {
                        p.eval(&j);
                    }
                }
            }
            Ok(())
        }));
        let mut tok = Default::default();
        let _ = unsafe { core.add_NavigationCompleted(&h, &mut tok) };
    }

    pub fn eval(&self, js: &str) {
        if self.held.get() {
            return self.pending.borrow_mut().push(js.to_string());
        }
        match self.wv.borrow().as_ref() {
            Some(w) => {
                let _ = w.evaluate_script(js);
            }
            None => self.pending.borrow_mut().push(js.to_string()),
        }
    }

    /// Reads the music.youtube.com cookies of the shared profile (async, result on the UI thread).
    pub fn cookies(&self, done: impl FnOnce(Result<HashMap<String, String>, String>) + 'static) {
        match self.wv.borrow().as_ref() {
            Some(w) => get_cookies(w, done),
            None => done(Err("player not ready".into())),
        }
    }

    /// Reloads the watch page (after login/logout, so the player picks up the new session).
    pub fn reload(&self, id: &str) {
        if let Some(u) = self.nav.borrow_mut().as_mut() {
            *u = format!("https://music.youtube.com/watch?v={id}");
            return;
        }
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

    /// Bridge command, e.g. `{op:'pauseVideo'}` (queued by the bridge until #movie_player exists).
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
    /// sends exactly one trusted click on it through the DevTools protocol (no retry, no timer).
    pub fn skip_ad(&self) {
        let wv = self.wv.borrow();
        let Some(wv) = wv.as_ref() else { return };
        unsafe {
            use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, ExecuteScriptCompletedHandler};
            use windows_core::{w, HSTRING};
            let Ok(core) = wv.controller().CoreWebView2() else { return };
            let core2 = core.clone();
            let done = ExecuteScriptCompletedHandler::create(Box::new(move |res, json| {
                res?;
                let v: Value = serde_json::from_str(&json).unwrap_or_default();
                let (Some(x), Some(y)) = (v["x"].as_f64(), v["y"].as_f64()) else {
                    log("skip", json!({ "found": false }));
                    return Ok(());
                };
                for (kind, button, count) in [("mouseMoved", "none", 0), ("mousePressed", "left", 1), ("mouseReleased", "left", 1)] {
                    let params = json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": count });
                    let cb = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = core2.CallDevToolsProtocolMethod(w!("Input.dispatchMouseEvent"), &HSTRING::from(params.to_string()), &cb);
                }
                log("skip", json!({ "found": true, "onBtn": v["onBtn"] }));
                Ok(())
            }));
            let _ = core.ExecuteScript(w!("window.__ytuneSkipRect ? window.__ytuneSkipRect() : null"), &done);
        }
    }
}

/// Browser/renderer process died (the shared profile's browser can go down with another window, e.g. a
/// cancelled sign-in): reported to the app as a bridge event, deferred so the handler never drops its own
/// WebView.
unsafe fn watch_process(wv: &WebView, on_msg: Rc<dyn Fn(Value)>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::ProcessFailedEventHandler;
    let Ok(core) = wv.controller().CoreWebView2() else { return };
    let handler = ProcessFailedEventHandler::create(Box::new(move |_, a| {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        if let Some(a) = a {
            let _ = a.ProcessFailedKind(&mut kind);
        }
        let fatal = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE;
        log("process-failed", json!({ "kind": kind.0, "fatal": fatal }));
        if fatal {
            let m = on_msg.clone();
            Timer::single_shot(Duration::from_millis(0), move || m(json!({ "ev": "process-failed", "p": { "kind": kind.0 } })));
        }
        Ok(())
    }));
    let mut tok = Default::default();
    let _ = core.add_ProcessFailed(&handler, &mut tok);
}

/// Memory target LOW + image requests answered with 204 (the page is never seen).
unsafe fn tune_webview(wv: &WebView) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::WebResourceRequestedEventHandler;
    use windows_core::{w, Interface};
    let Ok(core) = wv.controller().CoreWebView2() else { return };
    if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
        let _ = c19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
    }
    let Ok(env) = core.cast::<ICoreWebView2_2>().and_then(|c| c.Environment()) else { return };
    for f in [w!("https://i.ytimg.com/*"), w!("https://lh3.googleusercontent.com/*"), w!("https://yt3.ggpht.com/*"), w!("https://yt3.googleusercontent.com/*")] {
        let _ = core.AddWebResourceRequestedFilter(f, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE);
    }
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
        if let Some(a) = a {
            if let Ok(r) = env.CreateWebResourceResponse(None, 204, w!("No Content"), w!("")) {
                let _ = a.SetResponse(&r);
            }
        }
        Ok(())
    }));
    let mut tok = Default::default();
    let _ = core.add_WebResourceRequested(&handler, &mut tok);
}

/// The WebView2 player behind the app-wide player interface.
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

/// Picks the Slint backend (software renderer on winit).
pub fn select_backend() {
    slint::BackendSelector::new().renderer_name("software".into()).select().ok();
}
