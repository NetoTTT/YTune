// The hidden official YouTube Music web player, on its own thread. Commands go in through an event
// loop proxy; everything the page (player_bridge.js) reports comes out as `{ev, p}` JSON through
// `Emit`, like the GUI's IPC messages, plus a few events of our own:
//   tui-ready, tui-cookies {ok, cookies|e}, tui-login {state}, process-failed.
// Ads are never blocked or skipped here: SkipAd presses YouTube's own Skip button once, only when
// the page reports it shown and enabled.
use serde_json::Value;
use std::cell::RefCell;
use std::sync::Arc;

pub mod fake;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod win;
#[cfg(windows)]
#[path = "ext_win.rs"]
pub mod ext;
#[cfg(target_os = "linux")]
#[path = "ext_linux.rs"]
pub mod ext;

pub type Emit = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Debug)]
pub enum PCmd {
    Load(String),
    Cmd(String),
    Eval(String),
    Reload(String),
    SetAd(bool),
    SkipAd,
    Cookies,
    DeleteCookies(std::sync::mpsc::Sender<Result<(), String>>),
    Login,
    CloseLogin,
    LoginPage(String),
    /// Browser process died: rebuild the web view on this track.
    Recreate(String),
    /// Windows: the first web view's extension profile sync finished (Some(changes)) or timed out
    /// (None); the page commands held meanwhile run now.
    ExtSynced(Option<usize>),
    Shutdown,
}

pub const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com";

/// Same browser arguments as the desktop app: every WebView2 on the shared profile must use
/// identical ones. `gpu_off` follows the desktop app's "player_gpu_off" setting.
#[cfg(windows)]
pub fn browser_args(gpu_off: bool) -> String {
    let mut a = String::from(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,SpareRendererForSitePerProcess,CalculateNativeWinOcclusion \
         --autoplay-policy=no-user-gesture-required --disable-accelerated-video-decode \
         --disable-background-timer-throttling --disable-renderer-backgrounding --disable-backgrounding-occluded-windows",
    );
    if gpu_off {
        a.push_str(" --disable-gpu --disable-gpu-compositing");
    }
    a
}

/// Desktop app setting read from its settings.json (default on, like the desktop app).
pub fn gpu_off_setting() -> bool {
    std::fs::read_to_string(ytune_core::paths::data_dir().join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["player_gpu_off"].as_bool())
        .unwrap_or(true)
}

pub struct PlayerHandle {
    send: Box<dyn Fn(PCmd) -> bool + Send>,
    cookie_waiters: RefCell<Vec<Box<dyn FnOnce(Result<ytune_core::player::Cookies, String>)>>>,
}

impl PlayerHandle {
    pub fn new(send: Box<dyn Fn(PCmd) -> bool + Send>) -> PlayerHandle {
        PlayerHandle { send, cookie_waiters: RefCell::new(vec![]) }
    }

    pub fn send(&self, c: PCmd) -> bool {
        (self.send)(c)
    }

    /// Called by the app loop with a `tui-cookies` event: hands the result to `cookies()` callers.
    pub fn deliver_cookies(&self, r: Result<ytune_core::player::Cookies, String>) {
        let waiters: Vec<_> = self.cookie_waiters.borrow_mut().drain(..).collect();
        for w in waiters {
            w(r.clone());
        }
    }
}

impl Drop for PlayerHandle {
    fn drop(&mut self) {
        (self.send)(PCmd::Shutdown);
    }
}

/// Starts the player thread with the web view on the shared profile (`dir`).
#[cfg(windows)]
pub fn start(dir: std::path::PathBuf, gpu_off: bool, emit: Emit) -> Result<PlayerHandle, String> {
    if fake_requested() {
        return Ok(fake::start(emit, None));
    }
    let proxy = win::spawn(dir, gpu_off, emit)?;
    Ok(PlayerHandle::new(Box::new(move |c| proxy.send_event(c).is_ok())))
}

/// WebKitGTK keeps its own acceleration policy: `gpu_off` is ignored (forcing it off kills its web process).
#[cfg(target_os = "linux")]
pub fn start(dir: std::path::PathBuf, _gpu_off: bool, emit: Emit) -> Result<PlayerHandle, String> {
    if fake_requested() {
        return Ok(fake::start(emit, None));
    }
    let tx = linux::spawn(dir, emit)?;
    Ok(PlayerHandle::new(Box::new(move |c| tx.send(c).is_ok())))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn start(_dir: std::path::PathBuf, _gpu_off: bool, emit: Emit) -> Result<PlayerHandle, String> {
    if fake_requested() {
        return Ok(fake::start(emit, None));
    }
    Err("the web player is not available on this platform yet (browse-only)".into())
}

/// YTUNE_FAKE_PLAYER=1: the fake player instead of the web view (tests, service debugging).
pub fn fake_requested() -> bool {
    std::env::var("YTUNE_FAKE_PLAYER").map(|v| v == "1").unwrap_or(false)
}

/// Bridge command for `window.__ytl.cmd`.
pub fn bridge_cmd(c: &str) -> String {
    format!("window.__ytl && window.__ytl.cmd({c})")
}

impl ytune_core::player::PlayerBackend for PlayerHandle {
    fn load(&self, id: &str) {
        self.send(PCmd::Load(id.to_string()));
    }
    fn cmd(&self, c: &str) {
        self.send(PCmd::Cmd(c.to_string()));
    }
    fn eval(&self, js: &str) {
        self.send(PCmd::Eval(js.to_string()));
    }
    fn reload(&self, id: &str) {
        self.send(PCmd::Reload(id.to_string()));
    }
    fn set_ad(&self, ad: bool) {
        self.send(PCmd::SetAd(ad));
    }
    fn skip_ad(&self) {
        self.send(PCmd::SkipAd);
    }
    fn cookies(&self, done: Box<dyn FnOnce(Result<ytune_core::player::Cookies, String>)>) {
        self.cookie_waiters.borrow_mut().push(done);
        self.send(PCmd::Cookies);
    }
    fn delete_cookies(&self) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        if !self.send(PCmd::DeleteCookies(tx)) {
            return Err("player not running".into());
        }
        rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?
    }
}

/// Is the desktop app running? (two players on one profile would both play)
pub fn gui_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq ytune-lite.exe", "/NH"])
            .creation_flags(0x0800_0000)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("ytune-lite.exe"))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("pgrep")
            .args(["-x", "ytune-lite"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}
