// Windows: tao event loop on a non-main thread + WebView2 (wry) in an off-screen tool window that stays
// shown (a never-visible WebView2 gets throttled and freezes playback), like the desktop app's player.
use super::{browser_args, bridge_cmd, Emit, PCmd, LOGIN_URL};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::{EventLoopBuilderExtWindows, WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use windows::Win32::Foundation::HWND;
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const BRIDGE_JS: &str = ytune_core::player::BRIDGE_JS;
const LEAN_CSS: &str = ytune_core::player::LEAN_CSS;

pub fn spawn(dir: PathBuf, gpu_off: bool, emit: Emit) -> Result<EventLoopProxy<PCmd>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ytune-player".into())
        .spawn(move || run(dir, gpu_off, emit, tx))
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(std::time::Duration::from_secs(30)).map_err(|e| format!("player thread: {e}"))?
}

fn hwnd(w: &Window) -> HWND {
    HWND(w.hwnd() as _)
}

/// Tool window, never activated: no taskbar button and the terminal keeps the focus.
fn quiet_window(h: HWND, show: bool) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let want = (ex & !(WS_EX_APPWINDOW.0 as isize)) | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize;
        if want != ex {
            SetWindowLongPtrW(h, GWL_EXSTYLE, want);
        }
        let _ = SetWindowPos(h, None, -4000, -4000, 0, 0, SWP_FRAMECHANGED | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if show {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
    }
}

struct Player {
    args: String,
    emit: Emit,
    proxy: EventLoopProxy<PCmd>,
    window: Window,
    ctx: WebContext,
    env: Option<ICoreWebView2Environment>,
    wv: Option<WebView>,
    on_watch: bool,
    ad_layout: bool,
    login: Option<(Window, WebView)>,
    /// The extension profile sync is running: page commands wait in `held` (the page stays on
    /// about:blank, so extensions are never added/removed under a loading music.youtube.com).
    syncing: bool,
    held: Vec<PCmd>,
}

impl Player {
    fn build(&mut self, url: &str) {
        self.wv = None;
        let lean_js = format!("window.__YTL_LEAN_CSS = {};", serde_json::to_string(LEAN_CSS).unwrap());
        let emit = self.emit.clone();
        let mut b = super::ext::builder(WebViewBuilder::new_with_web_context(&mut self.ctx))
            .with_url(url)
            .with_additional_browser_args(&self.args)
            .with_initialization_script(&lean_js)
            .with_initialization_script(BRIDGE_JS)
            .with_ipc_handler(move |req| emit(serde_json::from_str(req.body()).unwrap_or_default()));
        if let Some(env) = self.env.clone() {
            b = b.with_environment(env);
        }
        match b.build(&self.window) {
            Ok(wv) => {
                if self.env.is_none() {
                    self.env = Some(wv.environment());
                }
                if let Ok(core) = unsafe { wv.controller().CoreWebView2() } {
                    let proxy = self.proxy.clone();
                    if super::ext::sync(&core, Box::new(move |n| {
                        let _ = proxy.send_event(PCmd::ExtSynced(Some(n)));
                    })) {
                        self.syncing = true;
                        let proxy = self.proxy.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(20));
                            let _ = proxy.send_event(PCmd::ExtSynced(None));
                        });
                    }
                }
                unsafe {
                    tune_webview(&wv);
                    watch_process(&wv, self.emit.clone());
                }
                self.on_watch = url.contains("music.youtube.com/watch");
                self.wv = Some(wv);
                (self.emit)(json!({ "ev": "tui-ready", "p": { "url": url } }));
            }
            Err(e) => (self.emit)(json!({ "ev": "tui-error", "p": { "where": "webview", "e": e.to_string() } })),
        }
    }

    fn eval(&self, js: &str) {
        if let Some(w) = &self.wv {
            let _ = w.evaluate_script(js);
        }
    }

    fn place(&self) {
        let (w, h) = if self.ad_layout { (1280.0, 720.0) } else { (480.0, 360.0) };
        self.window.set_inner_size(LogicalSize::new(w, h));
        self.window.set_outer_position(PhysicalPosition::new(-4000, -4000));
        quiet_window(hwnd(&self.window), false);
    }

    fn cookies(&self, then_close_login: bool) {
        let emit = self.emit.clone();
        let proxy = self.proxy.clone();
        let Some(wv) = &self.wv else {
            return emit(json!({ "ev": "tui-cookies", "p": { "ok": false, "e": "player not ready" } }));
        };
        get_cookies(wv, move |r| match r {
            Ok(c) => {
                let logged = ytune_core::player::is_logged(&c);
                emit(json!({ "ev": "tui-cookies", "p": { "ok": true, "cookies": c } }));
                if then_close_login && logged {
                    let _ = proxy.send_event(PCmd::CloseLogin);
                }
            }
            Err(e) => emit(json!({ "ev": "tui-cookies", "p": { "ok": false, "e": e } })),
        });
    }

    fn handle(&mut self, cmd: PCmd, target: &tao::event_loop::EventLoopWindowTarget<PCmd>) -> bool {
        if self.syncing && matches!(cmd, PCmd::Load(_) | PCmd::Cmd(_) | PCmd::Eval(_) | PCmd::Reload(_) | PCmd::SkipAd) {
            self.held.push(cmd);
            return true;
        }
        match cmd {
            PCmd::ExtSynced(n) => {
                if self.syncing {
                    self.syncing = false;
                    let held = std::mem::take(&mut self.held);
                    super::ext::log(json!({ "step": "sync-before-nav", "changed": n, "timeout": n.is_none(), "held": held.len() }));
                    for c in held {
                        self.handle(c, target);
                    }
                }
            }
            PCmd::Load(id) => {
                if self.on_watch {
                    self.eval(&bridge_cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&id).unwrap())));
                } else if let Some(w) = &self.wv {
                    let _ = w.load_url(&watch_url(&id));
                    self.on_watch = true;
                }
            }
            PCmd::Cmd(c) => {
                if self.on_watch {
                    self.eval(&bridge_cmd(&c));
                }
            }
            PCmd::Eval(js) => self.eval(&js),
            PCmd::Reload(id) => {
                if let Some(w) = &self.wv {
                    let _ = w.load_url(&watch_url(&id));
                    self.on_watch = true;
                }
            }
            PCmd::SetAd(ad) => {
                if ad != self.ad_layout {
                    self.ad_layout = ad;
                    self.place();
                }
            }
            PCmd::SkipAd => {
                if let Some(w) = &self.wv {
                    skip_ad(w, self.emit.clone());
                }
            }
            PCmd::Cookies => self.cookies(false),
            PCmd::DeleteCookies(tx) => {
                let r = match &self.wv {
                    Some(w) => delete_all_cookies(w),
                    None => Err("player not ready".into()),
                };
                let _ = tx.send(r);
            }
            PCmd::Login => {
                if self.login.is_some() {
                    return true;
                }
                let win = WindowBuilder::new()
                    .with_title("YTune - sign in to YouTube Music")
                    .with_inner_size(LogicalSize::new(520.0, 720.0))
                    .build(target);
                let win = match win {
                    Ok(w) => w,
                    Err(e) => {
                        (self.emit)(json!({ "ev": "tui-login", "p": { "state": "error", "e": e.to_string() } }));
                        return true;
                    }
                };
                let proxy = self.proxy.clone();
                let mut b = super::ext::builder(WebViewBuilder::new_with_web_context(&mut self.ctx))
                    .with_url(LOGIN_URL)
                    .with_additional_browser_args(&self.args)
                    .with_on_page_load_handler(move |ev, url| {
                        if matches!(ev, wry::PageLoadEvent::Finished) {
                            let _ = proxy.send_event(PCmd::LoginPage(url));
                        }
                    });
                if let Some(env) = self.env.clone() {
                    b = b.with_environment(env);
                }
                match b.build(&win) {
                    Ok(wv) => {
                        if self.env.is_none() {
                            self.env = Some(wv.environment());
                        }
                        self.login = Some((win, wv));
                        (self.emit)(json!({ "ev": "tui-login", "p": { "state": "open" } }));
                    }
                    Err(e) => (self.emit)(json!({ "ev": "tui-login", "p": { "state": "error", "e": e.to_string() } })),
                }
            }
            PCmd::LoginPage(url) => {
                if url.starts_with("https://music.youtube.com") {
                    self.cookies(true);
                }
            }
            PCmd::CloseLogin => {
                if let Some((w, wv)) = self.login.take() {
                    drop(wv);
                    drop(w);
                    (self.emit)(json!({ "ev": "tui-login", "p": { "state": "closed" } }));
                }
            }
            PCmd::Recreate(id) => {
                self.wv = None;
                self.env = None;
                let url = if id.is_empty() { "about:blank".to_string() } else { watch_url(&id) };
                self.build(&url);
            }
            PCmd::Shutdown => return false,
        }
        true
    }
}

fn watch_url(id: &str) -> String {
    format!("https://music.youtube.com/watch?v={id}")
}

fn run(dir: PathBuf, gpu_off: bool, emit: Emit, tx: std::sync::mpsc::Sender<Result<EventLoopProxy<PCmd>, String>>) {
    let mut el = EventLoopBuilder::<PCmd>::with_user_event().with_any_thread(true).build();
    let proxy = el.create_proxy();
    let window = match WindowBuilder::new()
        .with_title("YTune player")
        .with_visible(false)
        .with_decorations(false)
        .with_focused(false)
        .with_skip_taskbar(true)
        .with_inner_size(LogicalSize::new(480.0, 360.0))
        .with_position(PhysicalPosition::new(-4000, -4000))
        .build(&el)
    {
        Ok(w) => w,
        Err(e) => {
            let _ = tx.send(Err(e.to_string()));
            return;
        }
    };
    quiet_window(hwnd(&window), true);
    let _ = std::fs::create_dir_all(&dir);
    let ctx = WebContext::new(Some(dir));
    let mut p = Player {
        args: browser_args(gpu_off),
        emit,
        proxy: proxy.clone(),
        window,
        ctx,
        env: None,
        wv: None,
        on_watch: false,
        ad_layout: false,
        login: None,
        syncing: false,
        held: vec![],
    };
    // the app gets the proxy right away; the web view (a second or so) reports `tui-ready` / `tui-error`
    let _ = tx.send(Ok(proxy));
    // about:blank until the first track: cookies can be read before anything plays
    p.build("about:blank");
    el.run_return(move |event, target, cf| {
        *cf = ControlFlow::Wait;
        match event {
            Event::UserEvent(cmd) => {
                if !p.handle(cmd, target) {
                    p.login = None;
                    p.wv = None;
                    *cf = ControlFlow::Exit;
                }
            }
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } => {
                if p.login.as_ref().map(|l| l.0.id() == window_id).unwrap_or(false) {
                    let _ = p.proxy.send_event(PCmd::CloseLogin);
                }
            }
            _ => {}
        }
    });
}

/// Async cookie read (CookieManager.GetCookies); `done` runs later on the player thread.
fn get_cookies(wv: &WebView, done: impl FnOnce(Result<HashMap<String, String>, String>) + 'static) {
    use webview2_com::GetCookiesCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
    use windows_core::{Interface, HSTRING, PWSTR};
    type Done = Box<dyn FnOnce(Result<HashMap<String, String>, String>)>;
    let done: Rc<RefCell<Option<Done>>> = Rc::new(RefCell::new(Some(Box::new(done))));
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

fn delete_all_cookies(wv: &WebView) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
    use windows_core::Interface;
    unsafe {
        let core = wv.controller().CoreWebView2().map_err(|e| e.to_string())?;
        let cm = core.cast::<ICoreWebView2_2>().and_then(|c| c.CookieManager()).map_err(|e| e.to_string())?;
        cm.DeleteAllCookies().map_err(|e| e.to_string())
    }
}

/// User-initiated skip (or the opt-in auto skip): re-checks that YouTube's own Skip button is shown and
/// enabled, then sends exactly one trusted click on it through the DevTools protocol.
fn skip_ad(wv: &WebView, emit: Emit) {
    unsafe {
        use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, ExecuteScriptCompletedHandler};
        use windows_core::{w, HSTRING};
        let Ok(core) = wv.controller().CoreWebView2() else { return };
        let core2 = core.clone();
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |res, json| {
            res?;
            let v: Value = serde_json::from_str(&json).unwrap_or_default();
            let (Some(x), Some(y)) = (v["x"].as_f64(), v["y"].as_f64()) else {
                emit(json!({ "ev": "tui-skip", "p": { "found": false } }));
                return Ok(());
            };
            for (kind, button, count) in [("mouseMoved", "none", 0), ("mousePressed", "left", 1), ("mouseReleased", "left", 1)] {
                let params = json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": count });
                let cb = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = core2.CallDevToolsProtocolMethod(w!("Input.dispatchMouseEvent"), &HSTRING::from(params.to_string()), &cb);
            }
            emit(json!({ "ev": "tui-skip", "p": { "found": true, "onBtn": v["onBtn"] } }));
            Ok(())
        }));
        let _ = core.ExecuteScript(w!("window.__ytuneSkipRect ? window.__ytuneSkipRect() : null"), &done);
    }
}

/// Browser/renderer process died: reported to the app, which asks for a new web view.
unsafe fn watch_process(wv: &WebView, emit: Emit) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::ProcessFailedEventHandler;
    let Ok(core) = wv.controller().CoreWebView2() else { return };
    let handler = ProcessFailedEventHandler::create(Box::new(move |_, a| {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        let (mut reason, mut code) = (COREWEBVIEW2_PROCESS_FAILED_REASON::default(), 0i32);
        if let Some(a) = &a {
            let _ = a.ProcessFailedKind(&mut kind);
            if let Ok(a2) = windows_core::Interface::cast::<ICoreWebView2ProcessFailedEventArgs2>(a) {
                let _ = a2.Reason(&mut reason);
                let _ = a2.ExitCode(&mut code);
            }
        }
        let info = json!({ "kind": kind.0, "reason": reason.0, "exit": code });
        let fatal = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED;
        if fatal {
            emit(json!({ "ev": "process-failed", "p": info }));
        } else {
            // a hidden, throttled page can be reported unresponsive and then recover: recreating the
            // web view for it threw away playback; the stale/err checks reload a really stuck track
            emit(json!({ "ev": "process-warn", "p": info }));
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
