// Linux: GTK on its own thread (own main loop) + WebKitGTK (wry) in an override-redirect popup kept
// shown off-screen, like the desktop app's player. Commands arrive through a channel polled by a GLib
// timer; events go out through `Emit`.
use super::{bridge_cmd, Emit, PCmd, LOGIN_URL};
use gtk::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;
use webkit2gtk::{CookieManagerExt, WebViewExt, WebsiteDataManagerExt};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

const BRIDGE_JS: &str = ytune_core::player::BRIDGE_JS;
const LEAN_CSS: &str = ytune_core::player::LEAN_CSS;

pub fn spawn(dir: PathBuf, emit: Emit) -> Result<Sender<PCmd>, String> {
    let (ctx_tx, ctx_rx) = std::sync::mpsc::channel();
    let (tx, rx) = std::sync::mpsc::channel::<PCmd>();
    let tx2 = tx.clone();
    std::thread::Builder::new()
        .name("ytune-player".into())
        .spawn(move || run(dir, emit, tx2, rx, ctx_tx))
        .map_err(|e| e.to_string())?;
    ctx_rx.recv_timeout(Duration::from_secs(30)).map_err(|e| format!("player thread: {e}"))??;
    Ok(tx)
}

/// Popup = override-redirect: never managed by the window manager, never in the taskbar, never focused.
fn offscreen_window(w: i32, h: i32) -> gtk::Window {
    let win = gtk::Window::new(gtk::WindowType::Popup);
    win.set_title("YTune player");
    win.set_accept_focus(false);
    win.set_default_size(w, h);
    win.move_(-4000, -4000);
    win
}

struct Player {
    emit: Emit,
    tx: Sender<PCmd>,
    win: gtk::Window,
    ctx: WebContext,
    dir: PathBuf,
    wv: Option<WebView>,
    on_watch: bool,
    ad_layout: bool,
    login: Option<(gtk::Window, WebView)>,
}

thread_local! { static SKIP_VIEW: RefCell<Option<webkit2gtk::WebView>> = const { RefCell::new(None) }; }

impl Player {
    fn build(&mut self, url: &str) {
        self.wv = None;
        let slim_js = ytune_core::slim::script();
        let lean_js = format!("window.__YTL_LEAN_CSS = {};", serde_json::to_string(LEAN_CSS).unwrap());
        let emit = self.emit.clone();
        let built = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_url(url)
            .with_autoplay(true)
            .with_initialization_script(&lean_js)
            .with_initialization_script(&slim_js)
            .with_initialization_script(BRIDGE_JS)
            .with_ipc_handler(move |req| emit(serde_json::from_str(req.body()).unwrap_or_default()))
            .build_gtk(&self.win);
        match built {
            Ok(wv) => {
                watch_process(&wv, self.emit.clone());
                tune_webview(&wv, &self.dir, self.emit.clone());
                super::ext::apply(&wv.webview(), &self.dir);
                no_hidden_throttling(&wv);
                self.win.show_all();
                self.place();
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
        // desktop size while an ad runs so YouTube lays out its skip button
        let (w, h) = if self.ad_layout { (1280, 720) } else { (480, 360) };
        self.win.resize(w, h);
        self.win.move_(-4000, -4000);
    }

    fn cookies(&self, then_close_login: bool) {
        let emit = self.emit.clone();
        let tx = self.tx.clone();
        let Some(wv) = &self.wv else {
            return emit(json!({ "ev": "tui-cookies", "p": { "ok": false, "e": "player not ready" } }));
        };
        get_cookies(wv, move |r| match r {
            Ok(c) => {
                let logged = ytune_core::player::is_logged(&c);
                emit(json!({ "ev": "tui-cookies", "p": { "ok": true, "cookies": c } }));
                if then_close_login && logged {
                    let _ = tx.send(PCmd::CloseLogin);
                }
            }
            Err(e) => emit(json!({ "ev": "tui-cookies", "p": { "ok": false, "e": e } })),
        });
    }

    fn skip_ad(&self) {
        let Some(wv) = &self.wv else { return };
        SKIP_VIEW.with(|v| *v.borrow_mut() = Some(wv.webview()));
        let emit = self.emit.clone();
        // the callback runs on this (GTK) thread
        let _ = wv.evaluate_script_with_callback("window.__ytuneSkipRect ? window.__ytuneSkipRect() : null", move |res| {
            let Some(view) = SKIP_VIEW.with(|v| v.borrow_mut().take()) else { return };
            let v: Value = serde_json::from_str(&res).unwrap_or_default();
            let (Some(x), Some(y)) = (v["x"].as_f64(), v["y"].as_f64()) else {
                emit(json!({ "ev": "tui-skip", "p": { "found": false } }));
                return;
            };
            click(view.upcast_ref(), x, y);
            emit(json!({ "ev": "tui-skip", "p": { "found": true, "onBtn": v["onBtn"] } }));
        });
    }

    fn open_login(&mut self) {
        if self.login.is_some() {
            return;
        }
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title("YTune - sign in to YouTube Music");
        win.set_default_size(520, 720);
        win.set_position(gtk::WindowPosition::Center);
        let tx = self.tx.clone();
        win.connect_delete_event(move |_, _| {
            let _ = tx.send(PCmd::CloseLogin);
            gtk::glib::Propagation::Stop
        });
        let tx = self.tx.clone();
        let built = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_url(LOGIN_URL)
            .with_on_page_load_handler(move |ev, url| {
                if matches!(ev, wry::PageLoadEvent::Finished) {
                    let _ = tx.send(PCmd::LoginPage(url));
                }
            })
            .build_gtk(&win);
        match built {
            Ok(wv) => {
                win.show_all();
                self.login = Some((win, wv));
                (self.emit)(json!({ "ev": "tui-login", "p": { "state": "open" } }));
            }
            Err(e) => {
                unsafe { win.destroy() };
                (self.emit)(json!({ "ev": "tui-login", "p": { "state": "error", "e": e.to_string() } }));
            }
        }
    }

    fn handle(&mut self, cmd: PCmd) -> bool {
        match cmd {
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
            PCmd::SkipAd => self.skip_ad(),
            PCmd::Cookies => self.cookies(false),
            PCmd::DeleteCookies(tx) => {
                let r = match &self.wv {
                    Some(w) => delete_all_cookies(w),
                    None => Err("player not ready".into()),
                };
                let _ = tx.send(r);
            }
            PCmd::Login => self.open_login(),
            PCmd::LoginPage(url) => {
                if url.starts_with("https://music.youtube.com") {
                    self.cookies(true);
                }
            }
            PCmd::CloseLogin => {
                if let Some((w, wv)) = self.login.take() {
                    drop(wv);
                    unsafe { w.destroy() };
                    (self.emit)(json!({ "ev": "tui-login", "p": { "state": "closed" } }));
                }
            }
            PCmd::Recreate(id) => {
                let url = if id.is_empty() { "about:blank".to_string() } else { watch_url(&id) };
                self.build(&url);
            }
            PCmd::ExtSynced(_) => {}
            PCmd::Shutdown => return false,
        }
        true
    }
}

fn watch_url(id: &str) -> String {
    format!("https://music.youtube.com/watch?v={id}")
}

fn run(dir: PathBuf, emit: Emit, tx: Sender<PCmd>, rx: Receiver<PCmd>, ready: Sender<Result<(), String>>) {
    if let Err(e) = gtk::init() {
        let _ = ready.send(Err(format!("GTK: {e} (needs a graphical session: DISPLAY or WAYLAND_DISPLAY)")));
        return;
    }
    jsc_defaults();
    let _ = std::fs::create_dir_all(&dir);
    let p = RefCell::new(Player {
        emit,
        tx,
        win: offscreen_window(480, 360),
        ctx: WebContext::new(Some(dir.clone())),
        dir,
        wv: None,
        on_watch: false,
        ad_layout: false,
        login: None,
    });
    let _ = ready.send(Ok(()));
    // about:blank until the first track: cookies can be read before anything plays
    p.borrow_mut().build("about:blank");
    gtk::glib::timeout_add_local(Duration::from_millis(15), move || {
        loop {
            let cmd = match rx.try_recv() {
                Ok(c) => c,
                Err(std::sync::mpsc::TryRecvError::Empty) => return gtk::glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => PCmd::Shutdown,
            };
            let mut pl = p.borrow_mut();
            if !pl.handle(cmd) {
                pl.login = None;
                pl.wv = None;
                unsafe { pl.win.destroy() };
                gtk::main_quit();
                return gtk::glib::ControlFlow::Break;
            }
        }
    });
    gtk::main();
}

/// Async cookie read (WebKit cookie manager); `done` runs later on the player thread.
fn get_cookies(wv: &WebView, done: impl FnOnce(Result<HashMap<String, String>, String>) + 'static) {
    let Some(cm) = wv.webview().website_data_manager().and_then(|m| m.cookie_manager()) else {
        return done(Err("no cookie manager".into()));
    };
    cm.cookies("https://music.youtube.com", None::<&gtk::gio::Cancellable>, move |r| {
        done(r.map_err(|e| e.to_string()).map(|list| {
            let mut out = HashMap::new();
            for mut c in list {
                if let (Some(n), Some(v)) = (c.name(), c.value()) {
                    out.insert(n.to_string(), v.to_string());
                }
            }
            out
        }))
    });
}

fn delete_all_cookies(wv: &WebView) -> Result<(), String> {
    let m = wv.webview().website_data_manager().ok_or("no data manager")?;
    webkit2gtk::WebsiteDataManagerExtManual::clear(&m, webkit2gtk::WebsiteDataTypes::COOKIES, gtk::glib::TimeSpan::from_seconds(0), None::<&gtk::gio::Cancellable>, |_| {});
    Ok(())
}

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

/// Web process died: reported to the app, which asks for a new web view (deferred so the handler
/// never drops its own view).
fn watch_process(wv: &WebView, emit: Emit) {
    wv.webview().connect_web_process_terminated(move |_, reason| {
        let kind = gtk::glib::translate::IntoGlib::into_glib(reason);
        let e = emit.clone();
        gtk::glib::idle_add_local_once(move || e(json!({ "ev": "process-failed", "p": { "kind": kind } })));
    });
}

/// Thumbnail image requests are blocked (the page is never seen): a WebKit content rule list compiled
/// once into the profile folder, same rules as the desktop app.
fn tune_webview(wv: &WebView, dir: &std::path::Path, emit: Emit) {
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
    struct Data {
        ucm: webkit2gtk::UserContentManager,
        emit: Emit,
    }
    unsafe extern "C" fn saved(src: *mut gtk::glib::gobject_ffi::GObject, res: *mut gtk::gio::ffi::GAsyncResult, data: gtk::glib::ffi::gpointer) {
        let d = Box::from_raw(data as *mut Data);
        let mut err = std::ptr::null_mut();
        let f = ffi::webkit_user_content_filter_store_save_finish(src as *mut _, res, &mut err);
        if f.is_null() {
            let e = gtk::glib::Error::from_glib_full(err);
            (d.emit)(json!({ "ev": "tui-error", "p": { "where": "webview-filter", "e": e.to_string() } }));
        } else {
            ffi::webkit_user_content_manager_add_filter(d.ucm.to_glib_none().0, f);
            ffi::webkit_user_content_filter_unref(f);
        }
        gtk::glib::gobject_ffi::g_object_unref(src);
    }
    let Some(ucm) = wv.webview().user_content_manager() else { return };
    let path = std::ffi::CString::new(dir.join("content-filters").to_string_lossy().as_bytes()).unwrap_or_default();
    let bytes = gtk::glib::Bytes::from_owned(rules.into_bytes());
    unsafe {
        let store = ffi::webkit_user_content_filter_store_new(path.as_ptr());
        ffi::webkit_user_content_filter_store_save(store, name.as_ptr(), bytes.to_glib_none().0, std::ptr::null_mut(), Some(saved), Box::into_raw(Box::new(Data { ucm, emit })) as _);
    }
}

/// The page is never on screen, so WebKit treats it as a hidden page: its timers are throttled and
/// its web process may be suppressed, which made a new track take ~10 s to start. Turns those off
/// through WebKit's feature API (2.42+), looked up at run time so older WebKitGTK still works.
fn no_hidden_throttling(wv: &WebView) {
    use gtk::glib::translate::ToGlibPtr;
    type GetAll = unsafe extern "C" fn() -> *mut libc::c_void;
    type Len = unsafe extern "C" fn(*mut libc::c_void) -> usize;
    type Get = unsafe extern "C" fn(*mut libc::c_void, usize) -> *mut libc::c_void;
    type Ident = unsafe extern "C" fn(*mut libc::c_void) -> *const libc::c_char;
    type SetOn = unsafe extern "C" fn(*mut libc::c_void, *mut libc::c_void, libc::c_int);
    type Unref = unsafe extern "C" fn(*mut libc::c_void);
    const OFF: [&str; 4] = ["HiddenPageDOMTimerThrottling", "DOMTimersThrottling", "PageVisibilityBasedProcessSuppression", "HiddenPageCSSAnimationSuspension"];
    unsafe fn sym<T>(name: &std::ffi::CStr) -> Option<T> {
        let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        (!p.is_null()).then(|| std::mem::transmute_copy(&p))
    }
    let Some(settings) = WebViewExt::settings(&wv.webview()) else { return };
    unsafe {
        let (Some(get_all), Some(len), Some(get), Some(ident), Some(set_on), Some(unref)) = (
            sym::<GetAll>(c"webkit_settings_get_all_features"),
            sym::<Len>(c"webkit_feature_list_get_length"),
            sym::<Get>(c"webkit_feature_list_get"),
            sym::<Ident>(c"webkit_feature_get_identifier"),
            sym::<SetOn>(c"webkit_settings_set_feature_enabled"),
            sym::<Unref>(c"webkit_feature_list_unref"),
        ) else {
            return;
        };
        let sp: *mut webkit2gtk::ffi::WebKitSettings = settings.to_glib_none().0;
        let list = get_all();
        if list.is_null() {
            return;
        }
        for i in 0..len(list) {
            let f = get(list, i);
            let id = ident(f);
            if !id.is_null() && OFF.contains(&std::ffi::CStr::from_ptr(id).to_str().unwrap_or("")) {
                set_on(sp as *mut _, f, 0);
            }
        }
        unref(list);
    }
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
