// The hidden official YouTube Music player, as the app sees it. Each platform implements it with its own
// web view (WebView2 on Windows; WebKitGTK on Linux next) running player_bridge.js on the watch page.
// Ads are never blocked: `skip_ad` only presses YouTube's own Skip button once it is offered.
use std::collections::HashMap;

pub type Cookies = HashMap<String, String>;

pub trait PlayerBackend {
    /// Plays a video id in the official player.
    fn load(&self, id: &str);
    /// Bridge command, e.g. `{op:'pauseVideo'}` (queued by the bridge until the player exists).
    fn cmd(&self, c: &str);
    /// Runs script in the page (queued until the page exists).
    fn eval(&self, js: &str);
    /// Reloads the watch page (after login/logout, so the player picks up the new session).
    fn reload(&self, id: &str);
    /// An ad is on screen: the platform may show/place the player differently.
    fn set_ad(&self, ad: bool);
    /// User-initiated skip: presses YouTube's own Skip button once, only if it is shown and enabled.
    fn skip_ad(&self);
    /// music.youtube.com cookies of the player's profile (async; `done` runs later on the UI thread).
    fn cookies(&self, done: Box<dyn FnOnce(Result<Cookies, String>)>);
    fn delete_cookies(&self) -> Result<(), String>;
}

/// Signed in when the Google session cookies are present.
pub fn is_logged(c: &Cookies) -> bool {
    c.contains_key("SAPISID") || c.contains_key("__Secure-3PAPISID")
}

/// Order-free fingerprint of a cookie jar (names and values hashed): tells whether a new copy
/// differs from the last one without keeping or logging any value. 0 is the empty jar.
pub fn jar_fingerprint(c: &Cookies) -> u64 {
    use std::hash::{Hash, Hasher};
    if c.is_empty() {
        return 0;
    }
    let mut kv: Vec<_> = c.iter().collect();
    kv.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    kv.hash(&mut h);
    h.finish() | 1
}

/// The script every hidden player injects into the watch page (`window.__ytl`); shared by the
/// desktop app and the service so all front ends drive the page the same way.
pub const BRIDGE_JS: &str = include_str!("../assets/player_bridge.js");
/// The lean-mode stylesheet the bridge applies (exposed to the page as `window.__YTL_LEAN_CSS`).
pub const LEAN_CSS: &str = include_str!("../assets/lean.css");
