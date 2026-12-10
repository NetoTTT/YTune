// "Listen together": the front-end neutral math every client of the relay shares (the service today,
// a mobile front end that embeds the player later). Clock offset to the relay, the host position a
// guest estimates, and what a guest does to follow the host. No network and no player here.
use std::time::{SystemTime, UNIX_EPOCH};

/// A guest seeks when its position is further than this from the host's (seconds).
pub const DRIFT_SECS: f64 = 2.0;

/// The default relay (a Cloudflare Worker; spec in relay/PROTOCOL.md).
pub const DEFAULT_RELAY: &str = "https://ytune-relay.foque222.workers.dev";

/// This machine's clock in ms since the epoch.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The offset to add to the local clock to get the relay's, from one `sync` round trip: the request
/// left at `at` (local ms), the relay stamped `relay_now`, the answer came back at `recv` (local ms).
/// The relay stamped it about half the round trip before the answer arrived.
pub fn clock_offset(at: i64, relay_now: i64, recv: i64) -> i64 {
    let rtt = (recv - at).max(0);
    relay_now + rtt / 2 - recv
}

/// The host's last `state` as a guest keeps it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostState {
    pub vid: String,
    /// seconds, when the host sent it
    pub pos: f64,
    pub playing: bool,
    /// relay ms when the relay received it
    pub rt: i64,
    pub title: String,
    pub artist: String,
    pub thumb: String,
    pub dur: f64,
}

impl HostState {
    /// From a relay `state` message; None without a video id.
    pub fn from_msg(m: &serde_json::Value) -> Option<HostState> {
        let vid = m["vid"].as_str().filter(|v| !v.is_empty())?.to_string();
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        Some(HostState {
            vid,
            pos: m["pos"].as_f64().unwrap_or(0.0).max(0.0),
            playing: m["playing"] == true,
            rt: m["rt"].as_i64().unwrap_or(0),
            title: s("title"),
            artist: s("artist"),
            thumb: s("thumb"),
            dur: m["dur"].as_f64().unwrap_or(0.0),
        })
    }

    /// Where the host is now: `pos` plus the time since the relay got it while playing, never past
    /// the end. `relay_now`: the local clock plus the measured offset.
    pub fn estimate(&self, relay_now: i64) -> f64 {
        let mut t = self.pos;
        if self.playing {
            t += (relay_now - self.rt).max(0) as f64 / 1000.0;
        }
        if self.dur > 0.0 {
            t = t.min(self.dur);
        }
        t
    }
}

/// What the guest's own player is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mine {
    pub want: String,
    pub t: f64,
    pub playing: bool,
    /// an ad is playing: never skipped, the guest catches up once it ends
    pub ad: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Follow {
    Stay,
    /// load the host's track at this position
    Load(String, f64),
    Seek(f64),
    Play,
    Pause,
}

/// The one step a guest takes to follow the host (`est`: the host position now).
pub fn follow(me: &Mine, host: &HostState, est: f64) -> Follow {
    if me.ad {
        // the ad plays out (never skipped); it only needs to run while the host plays
        return if host.playing && !me.playing { Follow::Play } else { Follow::Stay };
    }
    if me.want != host.vid {
        return Follow::Load(host.vid.clone(), est);
    }
    if host.playing != me.playing {
        return if host.playing { Follow::Play } else { Follow::Pause };
    }
    if (me.t - est).abs() > DRIFT_SECS {
        return Follow::Seek(est);
    }
    Follow::Stay
}

/// A room code as the relay makes them: 6 of `A-Z` and `2-9` without `0/O/1/I` (typed codes are
/// upper-cased first).
pub fn valid_code(c: &str) -> bool {
    c.len() == 6 && c.chars().all(|ch| (ch.is_ascii_uppercase() && ch != 'O' && ch != 'I') || ('2'..='9').contains(&ch))
}

/// A cover URL the relay accepts in `thumb` (https on YouTube's image hosts); else empty.
pub fn relay_thumb(url: &str) -> String {
    let ok = url.strip_prefix("https://").and_then(|r| r.split('/').next()).is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        ["ytimg.com", "googleusercontent.com", "ggpht.com"].iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
    });
    if ok { url.to_string() } else { String::new() }
}

/// How a room picks what plays (v2 room settings, set by the host).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// the host plays their own queue; members suggest
    #[default]
    Host,
    /// only sent songs play: the shared room queue, in arrival order
    Requests,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Host => "host",
            Mode::Requests => "requests",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "host" => Some(Mode::Host),
            "requests" => Some(Mode::Requests),
            _ => None,
        }
    }
}

/// Room settings (relay `room` message). Defaults are v1 behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomSettings {
    pub mode: Mode,
    /// members may send songs (suggestions in `Host` mode, queue entries in `Requests` mode)
    pub accept_sends: bool,
    /// `Host` mode: suggestions go straight to the host's queue
    pub auto_play: bool,
}

impl Default for RoomSettings {
    fn default() -> Self {
        RoomSettings { mode: Mode::Host, accept_sends: true, auto_play: false }
    }
}

impl RoomSettings {
    /// These settings with the fields present in `a` changed (`mode`, `accept_sends`,
    /// `auto_play`); missing or null fields keep their value. Err names the bad field.
    pub fn merged(&self, a: &serde_json::Value) -> Result<RoomSettings, String> {
        let mut s = *self;
        if let Some(m) = a.get("mode").filter(|v| !v.is_null()) {
            s.mode = m.as_str().and_then(Mode::parse).ok_or("'mode' must be \"host\" or \"requests\"")?;
        }
        for (k, f) in [("accept_sends", &mut s.accept_sends), ("auto_play", &mut s.auto_play)] {
            if let Some(v) = a.get(k).filter(|v| !v.is_null()) {
                *f = v.as_bool().ok_or_else(|| format!("'{k}' must be true or false"))?;
            }
        }
        Ok(s)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "mode": self.mode.as_str(), "accept_sends": self.accept_sends, "auto_play": self.auto_play })
    }

    /// Whether a member may send a song now (`host`: this member is the host). The host may always
    /// send (in `Host` mode it goes to its own queue); others only while the room accepts sends.
    pub fn can_send(&self, host: bool) -> bool {
        host || self.accept_sends
    }

    /// The host's player plays the shared room queue (not its own).
    pub fn plays_room_queue(&self) -> bool {
        self.mode == Mode::Requests
    }
}

/// An 11-character YouTube video id.
pub fn valid_vid(v: &str) -> bool {
    v.len() == 11 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The relay `send` message for a track (`vid`, `title?`, `artist?`, `thumb?`, `dur?` as the
/// commands take them); Err for a bad video id. Fields the relay would drop are left out.
pub fn send_msg(a: &serde_json::Value) -> Result<serde_json::Value, String> {
    let vid = a["vid"].as_str().unwrap_or("");
    if !valid_vid(vid) {
        return Err("missing 'vid'".into());
    }
    let mut m = serde_json::json!({ "t": "send", "vid": vid });
    for k in ["title", "artist"] {
        let t: String = a[k].as_str().unwrap_or("").chars().take(200).collect();
        if !t.is_empty() {
            m[k] = t.into();
        }
    }
    let thumb = relay_thumb(a["thumb"].as_str().unwrap_or(""));
    if !thumb.is_empty() {
        m["thumb"] = thumb.into();
    }
    if let Some(d) = a["dur"].as_f64().filter(|d| d.is_finite() && *d > 0.0) {
        m["dur"] = d.into();
    }
    Ok(m)
}

/// "m:ss" (empty for no length).
pub fn dur_text(d: f64) -> String {
    if !(d > 0.0) {
        return String::new();
    }
    let s = d.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A room queue or suggestion entry as a playable queue item (`videoId, title, artist, thumb,
/// duration`); None without a valid video id.
pub fn entry_item(e: &serde_json::Value) -> Option<serde_json::Value> {
    let vid = e["vid"].as_str().filter(|v| valid_vid(v))?;
    let title = e["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(vid);
    Some(serde_json::json!({ "videoId": vid, "title": title, "artist": e["artist"].as_str().unwrap_or(""),
        "thumb": e["thumb"].as_str().unwrap_or(""), "duration": dur_text(e["dur"].as_f64().unwrap_or(0.0)) }))
}

/// Applies a host `queue_op` (`remove` / `move` / `clear` / `pop`) to a local copy of the room
/// queue exactly as the relay does, so the host sees the change before the relay's broadcast.
/// Ok(false): nothing changed (unknown id, empty list); Err: unknown op.
pub fn apply_queue_op(list: &mut Vec<serde_json::Value>, op: &str, id: &str, to: Option<i64>) -> Result<bool, String> {
    let i = list.iter().position(|x| x["id"] == id);
    Ok(match op {
        "remove" => match i {
            Some(i) => {
                list.remove(i);
                true
            }
            None => false,
        },
        "move" => match (i, to) {
            (Some(i), Some(to)) => {
                let e = list.remove(i);
                let to = (to.max(0) as usize).min(list.len());
                list.insert(to, e);
                true
            }
            _ => false,
        },
        "clear" => {
            let had = !list.is_empty();
            list.clear();
            had
        }
        "pop" => {
            if list.is_empty() || (!id.is_empty() && list[0]["id"] != id) {
                false
            } else {
                list.remove(0);
                true
            }
        }
        o => return Err(format!("unknown queue op '{o}'")),
    })
}

/// The `together_send` arguments for a page or queue item (`videoId, title, artist|subtitle,
/// thumb, duration`): what every front end's "send to the room" action sends. None for anything
/// that is not a playable track.
pub fn send_args(x: &serde_json::Value) -> Option<serde_json::Value> {
    let vid = x["videoId"].as_str().filter(|v| valid_vid(v))?;
    if x.get("kind").is_some_and(|k| !k.is_null() && k != "song") {
        return None;
    }
    let mut a = serde_json::json!({ "vid": vid, "title": x["title"].as_str().unwrap_or("") });
    let artist = crate::item::song_sub(x);
    if !artist.is_empty() {
        a["artist"] = artist.into();
    }
    let thumb = crate::item::art_thumb(x);
    if !thumb.is_empty() {
        a["thumb"] = thumb.into();
    }
    let dur = crate::item::parse_dur(x["duration"].as_str().unwrap_or(""));
    if dur > 0.0 {
        a["dur"] = dur.into();
    }
    Some(a)
}

/// A room queue or suggestion entry as the service lists it in `session.together`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub vid: String,
    /// the title, or the video id when the sender gave none
    pub title: String,
    pub artist: String,
    pub thumb: String,
    /// seconds, 0 = unknown
    pub dur: f64,
    /// the sender's name (may be empty)
    pub from: String,
    /// the sender's member id
    pub by: String,
}

impl Entry {
    pub fn from_json(e: &serde_json::Value) -> Entry {
        let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
        let vid = s("vid");
        let title = e["title"].as_str().filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| vid.clone());
        Entry { id: s("id"), vid, title, artist: s("artist"), thumb: s("thumb"), dur: e["dur"].as_f64().unwrap_or(0.0), from: s("from"), by: s("by") }
    }
}

/// The service's `session.together` part, front-end neutral (see the service PROTOCOL.md
/// "Listen together"): front ends draw it and only send `together_*` commands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoomView {
    /// "none" | "host" | "guest"
    pub role: String,
    pub code: String,
    /// this member's id
    pub me: String,
    /// (id, name, is host)
    pub members: Vec<(String, String, bool)>,
    pub connected: bool,
    pub last_error: String,
    pub settings: RoomSettings,
    pub room_queue: Vec<Entry>,
    pub suggestions: Vec<Entry>,
    /// a "send to the room" action is offered
    pub can_send: bool,
    /// why the last room ended (empty while in one)
    pub status: String,
}

impl RoomView {
    pub fn from_part(d: &serde_json::Value) -> RoomView {
        let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
        let list = |k: &str| -> Vec<serde_json::Value> { d[k].as_array().cloned().unwrap_or_default() };
        let role = match d["role"].as_str().unwrap_or("") {
            r @ ("host" | "guest") => r.to_string(),
            _ => "none".to_string(),
        };
        let settings = RoomSettings::default().merged(&d["settings"]).unwrap_or_default();
        let in_room = role != "none";
        RoomView {
            code: s(&d["code"]),
            me: s(&d["me"]),
            members: list("members").iter().map(|m| (s(&m["id"]), s(&m["name"]), m["host"] == true)).collect(),
            connected: d["connected"] == true,
            last_error: s(&d["last_error"]),
            settings,
            room_queue: if in_room { list("room_queue").iter().map(Entry::from_json).collect() } else { Vec::new() },
            suggestions: if in_room { list("suggestions").iter().map(Entry::from_json).collect() } else { Vec::new() },
            can_send: in_room && d["can_send"] == true,
            status: s(&d["status"]),
            role,
        }
    }

    pub fn in_room(&self) -> bool {
        self.host() || self.following()
    }

    pub fn host(&self) -> bool {
        self.role == "host"
    }

    /// A guest follows its host: the host owns the transport and the queue.
    pub fn following(&self) -> bool {
        self.role == "guest"
    }

    /// The room plays only songs sent by its members.
    pub fn requests(&self) -> bool {
        self.settings.mode == Mode::Requests
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offset_takes_half_the_round_trip() {
        // sent at 1000, relay at 5050 (its clock is 4000 ahead), back at 1100
        assert_eq!(clock_offset(1000, 5050, 1100), 4000);
        assert_eq!(clock_offset(1000, 900, 1000), -100);
    }

    #[test]
    fn estimate_and_follow() {
        let h = HostState::from_msg(&json!({ "vid": "a0000000000", "pos": 10.0, "playing": true, "rt": 50_000, "dur": 180 })).unwrap();
        assert_eq!(h.estimate(53_000), 13.0);
        assert_eq!(h.estimate(49_000), 10.0, "never before it was sent");
        assert_eq!(h.estimate(500_000), 180.0, "never past the end");
        let paused = HostState { playing: false, ..h.clone() };
        assert_eq!(paused.estimate(90_000), 10.0);
        let mut me = Mine { want: "b0000000000".into(), t: 0.0, playing: true, ad: false };
        assert_eq!(follow(&me, &h, 13.0), Follow::Load("a0000000000".into(), 13.0));
        me.want = h.vid.clone();
        me.t = 12.0;
        assert_eq!(follow(&me, &h, 13.0), Follow::Stay, "1 s off is fine");
        me.t = 9.0;
        assert_eq!(follow(&me, &h, 13.0), Follow::Seek(13.0));
        me.ad = true;
        assert_eq!(follow(&me, &h, 13.0), Follow::Stay, "never during an ad");
        me.playing = false;
        assert_eq!(follow(&me, &h, 13.0), Follow::Play, "a paused ad runs again once the host plays");
        me.playing = true;
        me.ad = false;
        assert_eq!(follow(&me, &paused, 10.0), Follow::Pause);
        me.playing = false;
        me.t = 10.0;
        assert_eq!(follow(&me, &paused, 10.0), Follow::Stay);
        assert_eq!(follow(&me, &h, 13.0), Follow::Play);
        assert!(HostState::from_msg(&json!({ "vid": "" })).is_none());
    }

    #[test]
    fn codes_and_thumbs() {
        assert!(valid_code("AB23XY"));
        assert!(!valid_code("AB01XY") && !valid_code("ABC") && !valid_code("abcdef"));
        assert_eq!(relay_thumb("https://i.ytimg.com/vi/x/hq.jpg"), "https://i.ytimg.com/vi/x/hq.jpg");
        assert_eq!(relay_thumb("https://lh3.googleusercontent.com/a"), "https://lh3.googleusercontent.com/a");
        assert_eq!(relay_thumb("http://i.ytimg.com/x"), "");
        assert_eq!(relay_thumb("https://evil.com/ytimg.com"), "");
    }

    #[test]
    fn room_settings_and_entries() {
        let s = RoomSettings::default();
        assert_eq!(s.to_json(), json!({ "mode": "host", "accept_sends": true, "auto_play": false }));
        let r = s.merged(&json!({ "mode": "requests" })).unwrap();
        assert!(r.plays_room_queue() && r.accept_sends);
        let off = r.merged(&json!({ "accept_sends": false, "auto_play": null })).unwrap();
        assert!(!off.can_send(false) && off.can_send(true));
        assert!(s.merged(&json!({ "mode": "party" })).is_err());
        assert!(s.merged(&json!({ "auto_play": 1 })).is_err());
        let m = send_msg(&json!({ "vid": "a0000000000", "title": "T", "thumb": "http://bad/x", "dur": 61 })).unwrap();
        assert_eq!(m, json!({ "t": "send", "vid": "a0000000000", "title": "T", "dur": 61.0 }));
        assert!(send_msg(&json!({ "vid": "short" })).is_err());
        let it = entry_item(&json!({ "id": "x", "vid": "a0000000000", "dur": 61, "from": "Ana" })).unwrap();
        assert_eq!(it["title"], "a0000000000");
        assert_eq!(it["duration"], "1:01");
        let mut q: Vec<serde_json::Value> = ["a", "b", "c"].iter().map(|i| json!({ "id": i })).collect();
        assert!(apply_queue_op(&mut q, "move", "c", Some(0)).unwrap());
        assert_eq!(q[0]["id"], "c");
        assert!(!apply_queue_op(&mut q, "pop", "a", None).unwrap(), "stale head");
        assert!(apply_queue_op(&mut q, "pop", "c", None).unwrap());
        assert!(apply_queue_op(&mut q, "remove", "b", None).unwrap());
        assert!(!apply_queue_op(&mut q, "remove", "zz", None).unwrap());
        assert!(apply_queue_op(&mut q, "clear", "", None).unwrap() && q.is_empty());
        assert!(apply_queue_op(&mut q, "shuffle", "", None).is_err());
    }
    #[test]
    fn send_args_and_room_view() {
        let a = send_args(&json!({ "kind": "song", "videoId": "a0000000000", "title": "T", "artist": "A", "thumb": "https://i.ytimg.com/x.jpg", "duration": "3:05" })).unwrap();
        assert_eq!(a, json!({ "vid": "a0000000000", "title": "T", "artist": "A", "thumb": "https://i.ytimg.com/x.jpg", "dur": 185.0 }));
        assert!(send_args(&json!({ "kind": "album", "videoId": "a0000000000" })).is_none());
        assert!(send_args(&json!({ "videoId": "short" })).is_none());
        assert_eq!(send_args(&json!({ "videoId": "a0000000000", "subtitle": "3:05" })).unwrap(), json!({ "vid": "a0000000000", "title": "" }));
        let v = RoomView::from_part(&json!({ "role": "host", "code": "AB23XY", "me": "1", "connected": true, "can_send": true,
            "members": [{ "id": "1", "name": "Ana", "host": true }],
            "settings": { "mode": "requests", "accept_sends": false, "auto_play": true },
            "room_queue": [{ "id": "q1", "vid": "b0000000000", "from": "Bia", "by": "2", "dur": 61 }],
            "suggestions": [] }));
        assert!(v.host() && v.requests() && v.can_send);
        assert_eq!(v.settings, RoomSettings { mode: Mode::Requests, accept_sends: false, auto_play: true });
        assert_eq!(v.room_queue[0].title, "b0000000000", "no title: the id");
        assert_eq!((v.room_queue[0].from.as_str(), v.room_queue[0].dur), ("Bia", 61.0));
        let none = RoomView::from_part(&json!({ "role": "", "can_send": true, "room_queue": [{ "vid": "x" }] }));
        assert!(!none.in_room() && !none.can_send && none.room_queue.is_empty());
        assert_eq!(none.settings, RoomSettings::default());
    }
}
