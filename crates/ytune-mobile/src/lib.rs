// The Rust side of YTune for Android. The phone only joins rooms (listener or DJ): the official
// YouTube Music app plays, the Kotlin side drives it through Android's media controls, and the room
// logic lives here so it follows the same rules as the desktop apps. Exposed through UniFFI
// (Kotlin package `uniffi.ytune_mobile`).
//
uniffi::setup_scaffolding!();

/// This library's version (shown in the app, proves the bridge works).
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// The published relay index (the app downloads it and hands it here).
#[uniffi::export]
pub fn relay_index_url() -> String {
    ytune_core::together::RELAY_INDEX.to_string()
}

/// The relay to use: the `relay` of the index when it is a plain https URL, else the default.
#[uniffi::export]
pub fn relay_from_index(index_json: String) -> String {
    let v: serde_json::Value = serde_json::from_str(&index_json).unwrap_or_default();
    let u = v["relay"].as_str().unwrap_or("").trim().trim_end_matches('/');
    if u.starts_with("https://") && u.len() > 8 && !u.contains(char::is_whitespace) {
        u.to_string()
    } else {
        ytune_core::together::DEFAULT_RELAY.to_string()
    }
}

/// The video id of a YouTube Music / YouTube link, or the id itself.
#[uniffi::export]
pub fn video_id(input: String) -> Option<String> {
    let s = input.trim();
    let ok = |id: &str| id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok(s) {
        return Some(s.to_string());
    }
    let id = if let Some(i) = s.find("v=") {
        &s[i + 2..]
    } else if let Some(i) = s.find("youtu.be/") {
        &s[i + 9..]
    } else {
        return None;
    };
    let id: String = id.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    ok(&id).then_some(id)
}

// ---- rooms (listener / DJ) ----

use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use ytune_core::together::{follow, now_ms, valid_code, Follow, HostState, Mine};
use ytune_together::{Link, Role, TEv};

/// Where the room's events go (Kotlin). `json`: one event, `{"e": ...}` (see `event_json`).
#[uniffi::export(callback_interface)]
pub trait RoomListener: Send + Sync {
    fn on_event(&self, json: String);
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum RoomError {
    #[error("bad room code")]
    BadCode,
}

/// What the phone's player should do now to follow the host.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum Step {
    Stay,
    /// play this video, then go to `pos` seconds
    Load { vid: String, pos: f64 },
    Seek { pos: f64 },
    Play,
    Pause,
    /// the host is not playing anything yet
    Wait,
}

/// The host's track as the room shows it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostTrack {
    pub vid: String,
    pub title: String,
    pub artist: String,
    pub thumb: String,
    pub dur: f64,
    /// where the host is now (seconds)
    pub pos: f64,
    pub playing: bool,
}

/// A song of the host's queue window or of the room queue.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Track {
    pub vid: String,
    pub title: String,
    pub artist: String,
    pub thumb: String,
    pub dur: f64,
    /// who added it (display name), "" when the host did
    pub from: String,
    /// room queue entry id ("" for the host's own queue)
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub host: bool,
    pub dj: bool,
    /// `lite`, `tui`, `android` (v6 relays), "" when unknown
    pub app: String,
    pub me: bool,
    /// the account's profile photo (v5, when the member's app shares it), "" when none
    pub photo: String,
    /// the room's songs this member's account liked (v5)
    pub likes: Vec<String>,
}

/// Everything the room screen shows besides the host's track.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RoomView {
    pub connected: bool,
    /// the host made us DJ (controls go to the host)
    pub dj: bool,
    /// `host` (the host's own queue) or `requests` (the shared room queue)
    pub mode: String,
    pub members: Vec<Member>,
    /// the host's queue window
    pub upcoming: Vec<Track>,
    /// index of the playing track in `upcoming`, -1 when unknown
    pub cur: i32,
    /// the shared room queue (`requests` mode)
    pub queue: Vec<Track>,
}

/// A room joined as a listener. Dropping it (or `leave`) leaves the room.
#[derive(uniffi::Object)]
pub struct Room {
    link: Mutex<Option<Link>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    offset: AtomicI64,
    host: Mutex<Option<HostState>>,
    st: Mutex<St>,
}

#[derive(Default)]
struct St {
    connected: bool,
    me: String,
    members: Vec<Value>,
    upcoming: Vec<Value>,
    cur: Option<i64>,
    queue: Vec<Value>,
    mode: String,
}

impl St {
    fn on_msg(&mut self, m: &Value) {
        match m["t"].as_str().unwrap_or("") {
            "members" => self.members = m["list"].as_array().cloned().unwrap_or_default(),
            "upcoming" => {
                self.upcoming = m["list"].as_array().cloned().unwrap_or_default();
                self.cur = m["cur"].as_i64();
            }
            "queue" => self.queue = m["list"].as_array().cloned().unwrap_or_default(),
            "room" => {
                if let Some(md) = m["mode"].as_str() {
                    self.mode = md.to_string();
                }
            }
            _ => {}
        }
    }

    fn dj(&self) -> bool {
        self.members.iter().any(|x| x["id"] == self.me.as_str() && x["dj"] == true)
    }
}

fn track(v: &Value) -> Option<Track> {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let vid = s("vid");
    (!vid.is_empty()).then(|| Track { vid, title: s("title"), artist: s("artist"), thumb: s("thumb"), dur: v["dur"].as_f64().unwrap_or(0.0), from: s("from"), id: s("id") })
}

/// One link event as the Kotlin side reads it.
fn event_json(e: &TEv) -> Value {
    match e {
        TEv::Created(c) => json!({"e": "created", "code": c}),
        TEv::Up(h) => json!({"e": "up", "hello": h}),
        TEv::Msg(m) => json!({"e": "msg", "msg": m}),
        TEv::Offset(o) => json!({"e": "offset", "ms": o}),
        TEv::Down { error, retry_in } => json!({"e": "down", "error": error, "retry_in": retry_in}),
        TEv::Ended(why) => json!({"e": "ended", "why": why}),
    }
}

impl Room {
    fn send(&self, m: Value) -> bool {
        match self.link.lock().unwrap().as_ref() {
            Some(l) if self.shared.st.lock().unwrap().dj() => {
                l.send(&m);
                true
            }
            _ => false,
        }
    }
}

#[uniffi::export]
impl Room {
    /// Joins room `code` on `relay` as a listener named `name`. Events go to `listener` (on a
    /// worker thread).
    #[uniffi::constructor]
    pub fn join(relay: String, code: String, name: String, listener: Box<dyn RoomListener>) -> Result<Arc<Room>, RoomError> {
        let code = code.trim().to_uppercase();
        if !valid_code(&code) {
            return Err(RoomError::BadCode);
        }
        ytune_together::set_app("android");
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let emit = Arc::new(move |e: TEv| {
            match &e {
                TEv::Offset(o) => s.offset.store(*o, Ordering::Relaxed),
                TEv::Up(h) => {
                    let mut st = s.st.lock().unwrap();
                    st.connected = true;
                    st.me = h["id"].as_str().unwrap_or("").to_string();
                }
                TEv::Down { .. } => s.st.lock().unwrap().connected = false,
                TEv::Msg(m) if m["t"] == "state" => *s.host.lock().unwrap() = HostState::from_msg(m),
                TEv::Msg(m) => s.st.lock().unwrap().on_msg(m),
                TEv::Ended(_) => {
                    *s.host.lock().unwrap() = None;
                    s.st.lock().unwrap().connected = false;
                }
                _ => {}
            }
            listener.on_event(event_json(&e).to_string());
        });
        let name: String = name.trim().chars().take(32).collect();
        let link = Link::start(&relay, Role::Guest, Some(code), if name.is_empty() { "Android" } else { &name }, emit);
        Ok(Arc::new(Room { link: Mutex::new(Some(link)), shared }))
    }

    pub fn leave(&self) {
        self.link.lock().unwrap().take();
    }

    /// The host's track now, when it is playing something.
    pub fn host(&self) -> Option<HostTrack> {
        let h = self.shared.host.lock().unwrap().clone()?;
        let pos = h.estimate(now_ms() + self.shared.offset.load(Ordering::Relaxed));
        Some(HostTrack { vid: h.vid, title: h.title, artist: h.artist, thumb: h.thumb, dur: h.dur, pos, playing: h.playing })
    }

    pub fn view(&self) -> RoomView {
        let st = self.shared.st.lock().unwrap();
        let members = st
            .members
            .iter()
            .map(|m| {
                let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
                Member {
                    id: s("id"),
                    name: s("name"),
                    host: m["host"] == true,
                    dj: m["dj"] == true,
                    app: s("app"),
                    me: m["id"] == st.me.as_str(),
                    photo: s("photo"),
                    likes: m["likes"].as_array().map(|l| l.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default(),
                }
            })
            .collect();
        RoomView {
            connected: st.connected,
            dj: st.dj(),
            mode: if st.mode.is_empty() { "host".into() } else { st.mode.clone() },
            members,
            upcoming: st.upcoming.iter().filter_map(track).collect(),
            cur: st.cur.map(|c| c as i32).unwrap_or(-1),
            queue: st.queue.iter().filter_map(track).collect(),
        }
    }

    /// DJ: `next`, `prev`, `play`, `pause` on the host's player. False when not DJ.
    pub fn control(&self, op: String) -> bool {
        match ytune_core::together::ctl_msg(&op, &json!({})) {
            Ok(m) if ["next", "prev", "play", "pause"].contains(&op.as_str()) => self.send(m),
            _ => false,
        }
    }

    /// DJ: move the host's track to `pos` seconds (v6 relays).
    pub fn seek(&self, pos: f64) -> bool {
        ytune_core::together::ctl_msg("seek", &json!({ "t": pos.max(0.0) })).map(|m| self.send(m)).unwrap_or(false)
    }

    /// DJ: play a listed song now (`id`: its room queue entry, "" for the host's queue).
    pub fn jump(&self, vid: String, id: String) -> bool {
        let a = if id.is_empty() { json!({ "vid": vid }) } else { json!({ "vid": vid, "id": id }) };
        ytune_core::together::ctl_msg("jump", &a).map(|m| self.send(m)).unwrap_or(false)
    }

    /// The step to follow the host, from what the phone's player is doing: `want` the video it was
    /// last told to play ("" when unknown), `pos` seconds, `playing`, `ad` an ad is on.
    pub fn step(&self, want: String, pos: f64, playing: bool, ad: bool) -> Step {
        let Some(h) = self.shared.host.lock().unwrap().clone() else { return Step::Wait };
        let est = h.estimate(now_ms() + self.shared.offset.load(Ordering::Relaxed));
        match follow(&Mine { want, t: pos, playing, ad }, &h, est) {
            Follow::Stay => Step::Stay,
            Follow::Load(vid, pos) => Step::Load { vid, pos },
            Follow::Seek(pos) => Step::Seek { pos },
            Follow::Play => Step::Play,
            Follow::Pause => Step::Pause,
        }
    }
}

// ---- covers and colours (the desktop app's own code) ----

/// A square cover as Android bitmap pixels, with the palette the desktop app builds from it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Cover {
    pub side: u32,
    /// ARGB, row by row (`Bitmap.createBitmap(argb, side, side, ARGB_8888)`)
    pub argb: Vec<i32>,
    /// the "follow the cover" palette, see `palette_argb`
    pub palette: Vec<i32>,
}

fn palette_argb(acc: [u32; 3]) -> Vec<i32> {
    ytune_core::color::palette(acc)
        .iter()
        .map(|c| (0xff00_0000u32 | (c[0].round() as u32) << 16 | (c[1].round() as u32) << 8 | c[2].round() as u32) as i32)
        .collect()
}

/// The Lite's default palette (Noite), ARGB: a1, a2, a3, bg, panel, panel2, paper, paper2, ink,
/// inkmute, text, muted, onacc, edge.
#[uniffi::export]
pub fn default_palette() -> Vec<i32> {
    palette_argb(ytune_core::color::PRESETS[0].1)
}

/// Downloads a cover (YouTube's 16:9 frames cropped square, like the desktop) at `px` pixels.
/// Blocking: call off the main thread.
#[uniffi::export]
pub fn fetch_cover(url: String, px: u32) -> Option<Cover> {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let agent = AGENT.get_or_init(|| ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(15))).build().into());
    let p = ytune_core::covers::fetch(agent, &ytune_core::covers::sized_url(&url, px), px).ok()?;
    let argb = p.rgba.chunks_exact(4).map(|c| (u32::from(c[3]) << 24 | u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])) as i32).collect();
    Some(Cover { side: p.side, argb, palette: palette_argb(ytune_core::color::from_cover(&p.rgba)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_and_ids() {
        assert_eq!(relay_from_index(r#"{"relay":"https://r.example/"}"#.into()), "https://r.example");
        assert_eq!(relay_from_index("nope".into()), ytune_core::together::DEFAULT_RELAY);
        assert_eq!(video_id("dQw4w9WgXcQ".into()).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD".into()).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://youtu.be/dQw4w9WgXcQ?si=x".into()).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("hello".into()), None);
    }

    #[test]
    fn a_listener_follows_the_host() {
        struct Quiet;
        impl RoomListener for Quiet {
            fn on_event(&self, _: String) {}
        }
        assert!(matches!(Room::join("http://127.0.0.1:9".into(), "nope".into(), "x".into(), Box::new(Quiet)), Err(RoomError::BadCode)));
        let room = Room::join("http://127.0.0.1:9".into(), "abcdef".into(), "x".into(), Box::new(Quiet)).unwrap();
        assert_eq!(room.step(String::new(), 0.0, false, false), Step::Wait);
        let m = serde_json::json!({"t": "state", "vid": "dQw4w9WgXcQ", "pos": 30.0, "playing": false, "rt": 0});
        *room.shared.host.lock().unwrap() = HostState::from_msg(&m);
        assert!(matches!(room.step(String::new(), 0.0, false, false), Step::Load { ref vid, .. } if vid == "dQw4w9WgXcQ"));
        assert_eq!(room.step("dQw4w9WgXcQ".into(), 0.0, false, false), Step::Seek { pos: 30.0 });
        assert_eq!(room.step("dQw4w9WgXcQ".into(), 30.5, false, false), Step::Stay);
        assert!(!room.control("next".into()), "not DJ: nothing sent");
        assert_eq!(default_palette().len(), 14);
        room.leave();
    }
}
