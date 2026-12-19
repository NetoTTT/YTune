// "Listen together": the front-end neutral math every client of the relay shares (the service today,
// a mobile front end that embeds the player later). Clock offset to the relay, the host position a
// guest estimates, and what a guest does to follow the host. No network and no player here.
use std::time::{SystemTime, UNIX_EPOCH};

/// A guest seeks when its position is further than this from the host's (seconds).
pub const DRIFT_SECS: f64 = 2.0;

/// The default relay (a Cloudflare Worker; spec in relay/PROTOCOL.md). The address in use can move:
/// clients follow RELAY_INDEX and only fall back to this one.
pub const DEFAULT_RELAY: &str = "https://relay.asktome.com.br";
/// Where the current relay address is published (the project site): `{"relay": "https://..."}`.
pub const RELAY_INDEX: &str = "https://netottt.github.io/YTune/relay.json";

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

/// The icon of the YTune a member runs, in the icon font (Segoe Fluent codepoints: desktop,
/// terminal window, phone); the person icon when unknown.
pub fn app_glyph(app: &str) -> char {
    match app {
        "lite" => '\u{E977}',
        "tui" => '\u{E756}',
        "android" => '\u{E8EA}',
        _ => '\u{E77B}',
    }
}

/// The relay protocol version that carries members' likes and photos (`likes` message, v5).
pub const RELAY_V_LIKES: u64 = 5;
/// Most video ids a member's `likes` message carries (and the relay keeps).
pub const LIKES_MAX: usize = 60;
/// Longest profile photo URL sent to (and kept by) the relay.
pub const PHOTO_MAX: usize = 400;

/// A profile photo URL the relay accepts: https on Google's image hosts, sane length.
pub fn valid_photo(url: &str) -> bool {
    if url.len() > PHOTO_MAX || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.contains(['@', ':']) && [".googleusercontent.com", ".ggpht.com"].iter().any(|d| host.ends_with(d) && host.len() > d.len())
}

/// The video ids of a room's shared lists (the host's window, the room queue), each once, valid
/// ones only, at most `LIKES_MAX`, in list order.
pub fn room_vids<'a>(lists: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in lists {
        if out.len() >= LIKES_MAX {
            break;
        }
        if valid_vid(v) && !out.iter().any(|o| o == v) {
            out.push(v.to_string());
        }
    }
    out
}

/// Which of the room's vids this account liked (`liked` answers per vid), in list order. Only the
/// room's songs are ever shared, never the library.
pub fn my_room_likes(room: &[String], liked: impl Fn(&str) -> bool) -> Vec<String> {
    room.iter().filter(|v| liked(v)).take(LIKES_MAX).cloned().collect()
}

/// The relay `likes` message (v5): the liked vids (empty when sharing is off) and the photo when
/// it is one the relay keeps.
pub fn likes_msg(vids: &[String], photo: &str) -> serde_json::Value {
    let mut m = serde_json::json!({ "t": "likes", "vids": room_vids(vids.iter().map(|s| s.as_str())) });
    if valid_photo(photo) {
        m["photo"] = serde_json::json!(photo);
    }
    m
}

/// A room member who liked a song: name and photo (empty: none, show the initial).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Liker {
    pub id: String,
    pub name: String,
    pub photo: String,
}

impl Liker {
    /// The letter shown when there is no photo.
    pub fn initial(&self) -> String {
        self.name.trim().chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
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

/// A room queue or suggestion entry as a playable queue item (`kind: song, videoId, title,
/// artist, thumb, duration`; the kind lets the front ends show the artist line); None without a
/// valid video id.
pub fn entry_item(e: &serde_json::Value) -> Option<serde_json::Value> {
    let vid = e["vid"].as_str().filter(|v| valid_vid(v))?;
    let title = e["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(vid);
    Some(serde_json::json!({ "kind": "song", "videoId": vid, "title": title, "artist": e["artist"].as_str().unwrap_or(""),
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

/// Who added a host queue item while in a room (v5): its `by` (member id, 1-16 of
/// `[A-Za-z0-9-]`) and `from` (name, at most 32 chars); None when unstamped or malformed.
pub fn sender(x: &serde_json::Value) -> Option<(String, String)> {
    let by = x["by"].as_str().filter(|b| (1..=16).contains(&b.len()) && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))?;
    let from: String = x["from"].as_str().unwrap_or("").chars().take(32).collect();
    Some((by.to_string(), from))
}

/// Stamps a queue item with who added it (`by` / `from`, validated as `sender` reads them).
pub fn stamp(x: &mut serde_json::Value, by: &str, from: &str) {
    let probe = serde_json::json!({ "by": by, "from": from });
    if let (Some((by, from)), Some(o)) = (sender(&probe), x.as_object_mut()) {
        o.insert("by".into(), by.into());
        o.insert("from".into(), from.into());
    }
}

/// A cover URL at its smallest useful size for a list row: YouTube's `default.jpg` (120x90) for
/// an i.ytimg.com video frame, `=w120-h120` for a googleusercontent / ggpht picture; others as is.
pub fn small_thumb(t: &str) -> String {
    if let Some(rest) = t.strip_prefix("https://i.ytimg.com/vi/") {
        if let Some((id, _)) = rest.split_once('/') {
            return format!("https://i.ytimg.com/vi/{id}/default.jpg");
        }
    }
    if t.contains("googleusercontent.com/") || t.contains("ggpht.com/") {
        if let Some((base, sz)) = t.rsplit_once('=') {
            if sz.starts_with('w') || sz.starts_with('s') {
                return format!("{base}=w120-h120-l90-rj");
            }
        }
    }
    t.to_string()
}

/// Most items after the current one in the host's shared list (v3).
pub const UPCOMING_MAX: usize = 20;
/// Most already-played items before the current one in the host's shared list (v4 window).
pub const UPCOMING_BEFORE: usize = 10;
/// The shared list's JSON stays under this many bytes (the relay takes at most 16 KB from a host).
pub const UPCOMING_BYTES: usize = 14_000;

/// The host's shared queue window (v3 `upcoming`, `cur` / `at` since v4): up to
/// `UPCOMING_BEFORE` items before the playing one (`idx`), the playing one and up to
/// `UPCOMING_MAX` after it, as `{vid, title?, artist?, thumb?, dur?}` (the relay's track fields).
/// Returns `(list, cur, at)`: `cur` the playing item's index in `list` (None when nothing plays
/// or it has no video id: the list then holds only what comes next), `at` the host queue index of
/// `list[0]`. Titles are trimmed (and thumbs dropped) to keep the message small.
pub fn upcoming_window(items: &[serde_json::Value], idx: Option<usize>) -> (Vec<serde_json::Value>, Option<usize>, usize) {
    let track = |x: &serde_json::Value| -> Option<serde_json::Value> {
        let a = send_args(x)?;
        let mut m = send_msg(&a).ok()?;
        m.as_object_mut()?.remove("t");
        if let Some(t) = m["thumb"].as_str() {
            m["thumb"] = small_thumb(t).into();
        }
        for k in ["title", "artist"] {
            if let Some(t) = m[k].as_str() {
                m[k] = t.chars().take(100).collect::<String>().into();
            }
        }
        if let Some((by, from)) = sender(x) {
            m["by"] = by.into();
            if !from.is_empty() {
                m["from"] = from.into();
            }
        }
        Some(m)
    };
    let mut list: Vec<serde_json::Value> = Vec::new();
    let mut cur = None;
    let mut at = idx.map(|i| i + 1).unwrap_or(0);
    if let Some(i) = idx.filter(|&i| i < items.len()) {
        if let Some(c) = track(&items[i]) {
            let mut before: Vec<(usize, serde_json::Value)> = Vec::new();
            for j in (0..i).rev() {
                if before.len() >= UPCOMING_BEFORE {
                    break;
                }
                if let Some(t) = track(&items[j]) {
                    before.push((j, t));
                }
            }
            before.reverse();
            at = before.first().map(|b| b.0).unwrap_or(i);
            list.extend(before.into_iter().map(|b| b.1));
            cur = Some(list.len());
            list.push(c);
        }
    }
    let from = idx.map(|i| i + 1).unwrap_or(0);
    list.extend(items.iter().skip(from).filter_map(track).take(UPCOMING_MAX));
    // keep it small: shorten the texts, then (a last resort) drop the covers farthest from the
    // playing track first
    let size = |l: &[serde_json::Value]| serde_json::to_string(l).map(|s| s.len()).unwrap_or(0);
    for n in [60, 30] {
        if size(&list) <= UPCOMING_BYTES {
            break;
        }
        for m in list.iter_mut() {
            for k in ["title", "artist"] {
                if let Some(t) = m[k].as_str() {
                    m[k] = t.chars().take(n).collect::<String>().into();
                }
            }
        }
    }
    let c = cur.unwrap_or(0);
    let mut far: Vec<usize> = (0..list.len()).collect();
    far.sort_by_key(|&i| std::cmp::Reverse(i.abs_diff(c)));
    for i in far {
        if size(&list) <= UPCOMING_BYTES {
            break;
        }
        if let Some(o) = list[i].as_object_mut() {
            o.remove("thumb");
        }
    }
    (list, cur, at)
}

/// The host's next `UPCOMING_MAX` queue items after `idx` (the v3 list without the window).
pub fn upcoming_list(items: &[serde_json::Value], idx: Option<usize>) -> Vec<serde_json::Value> {
    let (l, cur, _) = upcoming_window(items, idx);
    match cur {
        Some(c) => l[c + 1..].to_vec(),
        None => l,
    }
}

/// The host's shared window as a guest got it (`list`, `cur`): `(played, current, next)`
/// slices. Without `cur` (an older host) the whole list is what comes next.
pub fn split_window(list: &[serde_json::Value], cur: Option<usize>) -> (&[serde_json::Value], Option<&serde_json::Value>, &[serde_json::Value]) {
    match cur.filter(|&c| c < list.len()) {
        Some(c) => (&list[..c], Some(&list[c]), &list[c + 1..]),
        None => (&[], None, list),
    }
}

/// What a member is in a room: `"host"`, `"dj"` (a guest the host lets control playback and the
/// queues, for this session only, v3), `"guest"`, or `"none"` outside a room.
pub fn my_role(role: &str, me: &str, members: &serde_json::Value) -> &'static str {
    match role {
        "host" => "host",
        "guest" => {
            let dj = members.as_array().is_some_and(|l| l.iter().any(|m| m["id"] == me && m["dj"] == true));
            if dj { "dj" } else { "guest" }
        }
        _ => "none",
    }
}

/// Ops a DJ may ask the host to run (relay `ctl`, v3).
pub const CTL_OPS: &[&str] = &["next", "prev", "play", "pause", "add", "queue_op", "jump"];

/// The relay version that forwards the `jump` ctl and the window's `cur` / `at`.
pub const RELAY_V_JUMP: u64 = 4;

/// The relay `ctl` message a DJ sends: `op` one of `CTL_OPS`; `add` takes the `together_send`
/// arguments, `queue_op` takes `{op: remove|move|clear, id, to}` (sent as `qop`), `jump` takes
/// `{vid, id?}` (play that track of the host's queue, or that room queue entry, now; v4).
pub fn ctl_msg(op: &str, a: &serde_json::Value) -> Result<serde_json::Value, String> {
    match op {
        "next" | "prev" | "play" | "pause" => Ok(serde_json::json!({ "t": "ctl", "op": op })),
        "add" => {
            let mut m = send_msg(a)?;
            m["t"] = "ctl".into();
            m["op"] = "add".into();
            // "play next" (a relay that predates it drops the flag: added at the end)
            if a["next"] == true {
                m["next"] = true.into();
            }
            Ok(m)
        }
        "queue_op" => {
            let q = a["op"].as_str().unwrap_or("");
            if !["remove", "move", "clear"].contains(&q) {
                return Err(format!("unknown queue op '{q}'"));
            }
            let mut m = serde_json::json!({ "t": "ctl", "op": "queue_op", "qop": q });
            if let Some(id) = a["id"].as_str() {
                m["id"] = id.into();
            }
            if let Some(to) = a["to"].as_i64() {
                m["to"] = to.into();
            }
            Ok(m)
        }
        "jump" => jump_msg(a, "ctl"),
        // v6: go to `t` seconds of the host's track
        "seek" => {
            let t = a["t"].as_f64().filter(|t| t.is_finite() && *t >= 0.0).ok_or("missing 't'")?;
            Ok(serde_json::json!({ "t": "ctl", "op": "seek", "pos": t.min(86_400.0) }))
        }
        o => Err(format!("unknown control op '{o}'")),
    }
}

/// A room queue entry id as the relay makes them (short, `[A-Za-z0-9-]`).
pub fn valid_entry_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 16 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `jump` arguments `{vid, id?}` checked: a `ctl` (`t` = "ctl") or `together_jump` args (`t` = "").
pub fn jump_msg(a: &serde_json::Value, t: &str) -> Result<serde_json::Value, String> {
    let vid = a["vid"].as_str().filter(|v| valid_vid(v)).ok_or("missing 'vid'")?;
    let mut m = if t.is_empty() { serde_json::json!({ "vid": vid }) } else { serde_json::json!({ "t": t, "op": "jump", "vid": vid }) };
    if let Some(id) = a["id"].as_str().filter(|i| !i.is_empty()) {
        if !valid_entry_id(id) {
            return Err("bad 'id'".into());
        }
        m["id"] = id.into();
    }
    Ok(m)
}

/// `together_jump` arguments for a row: `id` set for a room queue entry.
pub fn jump_args(vid: &str, id: &str) -> serde_json::Value {
    if id.is_empty() { serde_json::json!({ "vid": vid }) } else { serde_json::json!({ "vid": vid, "id": id }) }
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
    /// "host" | "dj" | "guest" | "none" (v3)
    pub my_role: String,
    /// this member drives playback and the queues (the host, or a DJ) (v3)
    pub can_control: bool,
    /// ids of the members that are DJ now (v3)
    pub djs: Vec<String>,
    /// guest: the host's queue window in "host" mode (v3; played tracks and the current one too
    /// since v4)
    pub host_upcoming: Vec<Entry>,
    /// guest: the index of the host's playing track in `host_upcoming` (v4; None: all upcoming)
    pub host_cur: Option<usize>,
    /// guest: the host queue index of `host_upcoming[0]` (v4; 0 when unknown)
    pub host_at: usize,
    /// members' photos (v5; empty: none) and the room vids each one liked
    pub photos: Vec<(String, String)>,
    pub likes: Vec<(String, Vec<String>)>,
    /// which YTune each member runs (v6: `lite`, `tui`, `android`; empty: unknown)
    pub apps: Vec<(String, String)>,
}

/// Where a row of a guest's "up next" stands (v4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Played,
    Current,
    Next,
}

/// A row of a guest's "up next": the entry, where it stands and its number in the host's queue
/// (1-based; the room queue's own position in "requests" mode).
#[derive(Clone, Debug, PartialEq)]
pub struct ListRow {
    pub entry: Entry,
    pub state: RowState,
    pub num: usize,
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
            my_role: if in_room { my_role(&role, d["me"].as_str().unwrap_or(""), &d["members"]).to_string() } else { "none".into() },
            can_control: in_room && (role == "host" || d["can_control"] == true),
            djs: list("members").iter().filter(|m| m["dj"] == true).map(|m| s(&m["id"])).collect(),
            host_upcoming: if in_room { list("host_upcoming").iter().map(Entry::from_json).collect() } else { Vec::new() },
            host_cur: if in_room { d["host_cur"].as_u64().map(|c| c as usize).filter(|&c| c < list("host_upcoming").len()) } else { None },
            host_at: if in_room { d["host_at"].as_u64().unwrap_or(0) as usize } else { 0 },
            photos: list("members").iter().map(|m| (s(&m["id"]), m["photo"].as_str().filter(|p| valid_photo(p)).unwrap_or("").to_string())).collect(),
            apps: list("members").iter().map(|m| (s(&m["id"]), s(&m["app"]))).collect(),
            likes: if in_room {
                list("members")
                    .iter()
                    .map(|m| (s(&m["id"]), m["likes"].as_array().map(|l| l.iter().filter_map(|v| v.as_str()).filter(|v| valid_vid(v)).take(LIKES_MAX).map(String::from).collect()).unwrap_or_default()))
                    .filter(|e: &(String, Vec<String>)| !e.1.is_empty())
                    .collect()
            } else {
                Vec::new()
            },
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

    /// A guest the host made DJ for this session (v3).
    pub fn dj(&self) -> bool {
        self.my_role == "dj"
    }

    /// The room plays only songs sent by its members.
    pub fn requests(&self) -> bool {
        self.settings.mode == Mode::Requests
    }

    /// The members (this one included) who liked `vid`, in member order (v5).
    pub fn likers(&self, vid: &str) -> Vec<Liker> {
        self.members
            .iter()
            .filter(|(id, _, _)| self.likes.iter().any(|(m, l)| m == id && l.iter().any(|v| v == vid)))
            .map(|(id, name, _)| Liker {
                id: id.clone(),
                name: name.clone(),
                photo: self.photos.iter().find(|(m, _)| m == id).map(|(_, p)| p.clone()).unwrap_or_default(),
            })
            .collect()
    }

    /// Whether a member id is DJ now (v3).
    /// Which YTune member `id` runs (`lite`, `tui`, `android`), "" when unknown.
    pub fn app_of(&self, id: &str) -> &str {
        self.apps.iter().find(|(m, _)| m == id).map(|(_, a)| a.as_str()).unwrap_or("")
    }

    pub fn is_dj(&self, id: &str) -> bool {
        self.djs.iter().any(|d| d == id)
    }

    /// A guest's "up next" (read-only, v3): the room queue in "requests" mode, else the host's
    /// shared upcoming list. Empty for the host and outside a room.
    pub fn guest_up_next(&self) -> &[Entry] {
        if !self.following() {
            return &[];
        }
        if self.requests() { &self.room_queue } else { &self.host_upcoming }
    }

    /// A guest's "up next" rows (v4): the host's window (played dimmed, the current one marked,
    /// numbered like the host's queue), or the room queue in "requests" mode.
    pub fn guest_rows(&self) -> Vec<ListRow> {
        let l = self.guest_up_next();
        let (cur, at) = if self.requests() { (None, 0) } else { (self.host_cur, if self.host_cur.is_some() { self.host_at } else { 0 }) };
        l.iter()
            .enumerate()
            .map(|(i, e)| {
                let state = match cur {
                    Some(c) if i < c => RowState::Played,
                    Some(c) if i == c => RowState::Current,
                    _ => RowState::Next,
                };
                ListRow { entry: e.clone(), state, num: at + i + 1 }
            })
            .collect()
    }

    /// The row a guest's "up next" scrolls to: the host's current track (v4).
    pub fn guest_cur_row(&self) -> Option<usize> {
        if self.following() && !self.requests() { self.host_cur } else { None }
    }

    /// A click / Enter on a row of a guest's "up next" plays it (`together_jump`): only a DJ (v4).
    pub fn guest_rows_jump(&self) -> bool {
        self.following() && self.dj() && self.can_control
    }

    /// A click / Enter on a room queue entry plays it now (`together_jump`): the host, or a DJ,
    /// while the room plays its queue (v4).
    pub fn room_queue_jumps(&self) -> bool {
        self.requests() && self.edits_room_queue()
    }

    /// A DJ guest's sends go straight in (the host's queue, or the room queue) instead of being
    /// suggested (v3).
    pub fn sends_directly(&self) -> bool {
        self.host() || (self.dj() && self.can_control)
    }

    /// The front end asks "play now, play next or add to the queue" before playing a song or a
    /// list (`together_host_pick`): the host (both modes), or a connected DJ (v3).
    pub fn asks_pick(&self) -> bool {
        self.host() || (self.following() && self.dj() && self.can_control)
    }

    /// The pick offers "Tocar em seguida": only in "host" mode (the room queue keeps arrival order).
    pub fn pick_offers_next(&self) -> bool {
        self.asks_pick() && !self.requests()
    }

    /// Whether this member may edit the room queue (the host, or a connected DJ) (v3).
    pub fn edits_room_queue(&self) -> bool {
        self.in_room() && self.can_control
    }
}

impl Entry {
    /// The entry as a list item (`kind: song`) for a front end's queue view.
    pub fn item(&self) -> serde_json::Value {
        serde_json::json!({ "kind": "song", "videoId": self.vid, "title": self.title, "artist": self.artist,
            "thumb": self.thumb, "duration": dur_text(self.dur) })
    }
}

/// `together_host_pick` arguments: `x` the song or playlist / album item, `now` play it at once
/// (else add it to the room queue) (v3).
pub fn host_pick_args(x: &serde_json::Value, now: bool) -> serde_json::Value {
    serde_json::json!({ "x": x, "how": if now { "now" } else { "queue" } })
}

/// `together_host_pick` arguments with every choice: `how` `now` / `next` / `queue`; for `now`,
/// `orig` the command the click meant (`play_tracks` / `play_list` / `radio` and its arguments),
/// which the host's service replays (a DJ's becomes an add + jump).
pub fn pick_args(x: &serde_json::Value, how: &str, orig: Option<(&str, &serde_json::Value)>) -> serde_json::Value {
    let mut a = serde_json::json!({ "x": x, "how": how });
    if let Some((cmd, args)) = orig {
        a["cmd"] = cmd.into();
        a["args"] = args.clone();
    }
    a
}

/// `together_dj` arguments: grant (`on`) or revoke the DJ role of member `id` (v3).
pub fn dj_args(id: &str, on: bool) -> serde_json::Value {
    serde_json::json!({ "id": id, "on": on })
}

/// The error a host's `play_tracks` / `play_list` answers while the room is in "requests" mode.
pub const ROOM_PICK_NEEDED: &str = "room_pick_needed";

/// What a `room_pick_needed` answer was about: the item to ask about, from the refused command
/// (`play_list {x}`, `play_tracks {tracks, i}`).
pub fn pick_item(cmd: &str, args: &serde_json::Value) -> Option<serde_json::Value> {
    match cmd {
        "play_list" => Some(args["x"].clone()).filter(|x| x.is_object()),
        "play_tracks" => {
            let l = args["tracks"].as_array()?;
            let i = (args["i"].as_u64().unwrap_or(0) as usize).min(l.len().checked_sub(1)?);
            Some(l[i].clone())
        }
        _ => None,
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
        assert_eq!(it["kind"], "song", "a song item: the front ends show its artist line");
        // who added a host queue item (v5): kept in the window when well formed
        let mut a = json!({ "kind": "song", "videoId": "a0000000000", "title": "A", "artist": "X" });
        stamp(&mut a, "m-1", &"N".repeat(40));
        let mut b = json!({ "kind": "song", "videoId": "b0000000000", "title": "B" });
        stamp(&mut b, "bad id!", "Z");
        let (w, _, _) = upcoming_window(&[a, b, json!({ "kind": "song", "videoId": "c0000000000", "by": "x".repeat(17) })], None);
        assert_eq!((w[0]["by"].clone(), w[0]["from"].as_str().unwrap().chars().count()), (json!("m-1"), 32));
        assert_eq!(w[0]["artist"], "X");
        assert!(w[1].get("by").is_none() && w[1].get("from").is_none(), "a malformed stamp is not set");
        assert!(w[2].get("by").is_none(), "a too long id is dropped");
        // a typical 31-row window keeps every cover, at its small size
        let items: Vec<serde_json::Value> = (0..31)
            .map(|i| json!({ "kind": "song", "videoId": format!("v{i:010}"), "title": format!("A fairly long song title number {i} (Official Audio)"),
                "artist": "Some Artist, Another Artist", "duration": "3:45", "by": "abcd1234", "from": "Somebody",
                "thumb": if i % 2 == 0 { format!("https://lh3.googleusercontent.com/{}=w544-h544-l90-rj", "x".repeat(120)) } else { format!("https://i.ytimg.com/vi/v{i:010}/sddefault.jpg?sqp=abc&rs=xyz") } }))
            .collect();
        let (w, cur, _) = upcoming_window(&items, Some(10));
        assert_eq!((w.len(), cur), (31, Some(10)));
        assert!(w.iter().all(|m| m["thumb"].as_str().is_some_and(|t| t.ends_with("=w120-h120-l90-rj") || t.ends_with("/default.jpg"))), "{w:?}");
        assert!(serde_json::to_string(&w).unwrap().len() <= UPCOMING_BYTES);
        // past the cap the farthest covers go first
        let huge: Vec<serde_json::Value> = items.iter().map(|x| { let mut x = x.clone(); x["thumb"] = format!("https://lh3.googleusercontent.com/{}", "y".repeat(290)).into(); x }).collect();
        let (w, _, _) = upcoming_window(&huge, Some(10));
        assert!(w[10]["thumb"].is_string() && w[30].get("thumb").is_none());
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

    #[test]
    fn v3_view_helpers() {
        let part = |role: &str, mode: &str, dj: bool| RoomView::from_part(&json!({ "role": role, "me": "2", "connected": true, "can_control": dj,
            "settings": { "mode": mode },
            "members": [{ "id": "1", "host": true }, { "id": "2", "dj": dj }],
            "room_queue": [{ "id": "q1", "vid": "a0000000000" }], "host_upcoming": [{ "vid": "b0000000000", "title": "B", "dur": 61 }] }));
        let g = part("guest", "host", false);
        assert_eq!(g.guest_up_next().iter().map(|e| e.vid.as_str()).collect::<Vec<_>>(), ["b0000000000"]);
        assert!(!g.sends_directly() && !g.edits_room_queue() && !g.asks_pick());
        assert_eq!(part("guest", "requests", false).guest_up_next()[0].vid, "a0000000000");
        let d = part("guest", "requests", true);
        assert!(d.dj() && d.is_dj("2") && d.sends_directly() && d.edits_room_queue());
        assert!(d.asks_pick() && !d.pick_offers_next() && part("guest", "host", true).pick_offers_next(), "a DJ is asked too");
        let h = part("host", "requests", false);
        assert!(h.asks_pick() && h.guest_up_next().is_empty() && h.edits_room_queue());
        assert!(part("host", "host", false).asks_pick() && part("host", "host", false).pick_offers_next());
        assert!(!h.pick_offers_next(), "requests mode: no play next");
        assert_eq!(g.host_upcoming[0].item()["duration"], "1:01");
        assert_eq!(host_pick_args(&json!({ "playlistId": "PL" }), false), json!({ "x": { "playlistId": "PL" }, "how": "queue" }));
        assert_eq!(pick_args(&json!({ "videoId": "v" }), "next", None), json!({ "x": { "videoId": "v" }, "how": "next" }));
        assert_eq!(pick_args(&json!({}), "now", Some(("play_tracks", &json!({ "i": 2 })))), json!({ "x": {}, "how": "now", "cmd": "play_tracks", "args": { "i": 2 } }));
        assert_eq!(ctl_msg("add", &json!({ "vid": "a0000000000", "next": true })).unwrap()["next"], true);
        assert!(ctl_msg("add", &json!({ "vid": "a0000000000" })).unwrap().get("next").is_none());
        assert_eq!(dj_args("2", true), json!({ "id": "2", "on": true }));
        assert_eq!(pick_item("play_tracks", &json!({ "tracks": [{ "videoId": "a" }, { "videoId": "b" }], "i": 1 })).unwrap()["videoId"], "b");
        assert_eq!(pick_item("play_list", &json!({ "x": { "playlistId": "PL" } })).unwrap()["playlistId"], "PL");
        assert!(pick_item("play_tracks", &json!({ "tracks": [] })).is_none());
    }

    #[test]
    fn v3_upcoming_roles_and_ctl() {
        let items: Vec<serde_json::Value> = (0..30).map(|i| json!({ "videoId": format!("a{i:010}"), "title": "t".repeat(150), "artist": "A", "duration": "1:00" })).collect();
        let up = upcoming_list(&items, Some(4));
        assert_eq!(up.len(), UPCOMING_MAX);
        assert_eq!(up[0]["vid"], "a0000000005");
        assert_eq!(up[0]["title"].as_str().unwrap().len(), 100);
        assert!(up[0].get("t").is_none());
        assert!(upcoming_list(&items, Some(29)).is_empty());
        let members = json!([{ "id": "1", "host": true }, { "id": "2", "dj": true }, { "id": "3" }]);
        assert_eq!(my_role("guest", "2", &members), "dj");
        assert_eq!(my_role("guest", "3", &members), "guest");
        assert_eq!(my_role("host", "1", &members), "host");
        assert_eq!(my_role("none", "", &members), "none");
        assert_eq!(ctl_msg("next", &json!({})).unwrap(), json!({ "t": "ctl", "op": "next" }));
        assert_eq!(ctl_msg("add", &json!({ "vid": "a0000000000" })).unwrap(), json!({ "t": "ctl", "op": "add", "vid": "a0000000000" }));
        assert_eq!(ctl_msg("queue_op", &json!({ "op": "move", "id": "q", "to": 1 })).unwrap(), json!({ "t": "ctl", "op": "queue_op", "qop": "move", "id": "q", "to": 1 }));
        assert!(ctl_msg("queue_op", &json!({ "op": "pop" })).is_err());
        assert!(ctl_msg("seek", &json!({})).is_err());
        let v = RoomView::from_part(&json!({ "role": "guest", "me": "2", "members": members, "can_control": true, "host_upcoming": [{ "vid": "b0000000000" }] }));
        assert!(v.dj() && v.can_control && v.following());
        assert_eq!(v.djs, vec!["2".to_string()]);
        assert_eq!(v.host_upcoming[0].vid, "b0000000000");
    }

    #[test]
    fn v4_window_cur_and_edges() {
        let items: Vec<serde_json::Value> = (0..40).map(|i| json!({ "videoId": format!("a{i:010}"), "title": format!("T{i}"), "duration": "1:00" })).collect();
        let vid = |l: &[serde_json::Value], i: usize| l[i]["vid"].as_str().unwrap().to_string();
        // middle: 10 before + current + 20 after
        let (l, cur, at) = upcoming_window(&items, Some(15));
        assert_eq!((l.len(), cur, at), (31, Some(10), 5));
        assert_eq!(vid(&l, 10), "a0000000015");
        assert_eq!(vid(&l, 0), "a0000000005");
        // start: nothing played yet
        let (l, cur, at) = upcoming_window(&items, Some(0));
        assert_eq!((l.len(), cur, at), (21, Some(0), 0));
        // end: the last track, nothing after
        let (l, cur, at) = upcoming_window(&items, Some(39));
        assert_eq!((l.len(), cur, at), (11, Some(10), 29));
        // nothing playing: only what comes next, no cur
        let (l, cur, at) = upcoming_window(&items, None);
        assert_eq!((l.len(), cur, at), (20, None, 0));
        // an out-of-range index: no cur
        assert_eq!(upcoming_window(&items, Some(99)).1, None);
        // items without a video id are skipped (and not counted)
        let mut odd = items[..5].to_vec();
        odd.insert(1, json!({ "title": "no id" }));
        let (l, cur, at) = upcoming_window(&odd, Some(3));
        assert_eq!((l.len(), cur, at), (5, Some(2), 0));
        assert_eq!(vid(&l, 2), "a0000000002");
        // big lists stay under the relay's limit
        let big: Vec<serde_json::Value> = (0..40)
            .map(|i| json!({ "videoId": format!("b{i:010}"), "title": "x".repeat(300), "artist": "y".repeat(300), "thumb": format!("https://i.ytimg.com/vi/{}/{}", i, "z".repeat(200)), "duration": "3:00" }))
            .collect();
        let (l, cur, _) = upcoming_window(&big, Some(15));
        assert_eq!((l.len(), cur), (31, Some(10)));
        assert!(serde_json::to_string(&l).unwrap().len() <= UPCOMING_BYTES);
        // a guest's split
        let (p, c, n) = split_window(&l, cur);
        assert_eq!((p.len(), c.is_some(), n.len()), (10, true, 20));
        assert_eq!(split_window(&l, None).2.len(), 31);
    }

    #[test]
    fn v4_guest_rows_and_jump() {
        let members = json!([{ "id": "1", "host": true }, { "id": "2", "dj": true }, { "id": "3" }]);
        let up = json!([{ "vid": "a0000000000" }, { "vid": "b0000000000" }, { "vid": "c0000000000" }]);
        let v = RoomView::from_part(&json!({ "role": "guest", "me": "3", "members": members, "host_upcoming": up, "host_cur": 1, "host_at": 7 }));
        let rows = v.guest_rows();
        assert_eq!(rows.iter().map(|r| (r.state, r.num)).collect::<Vec<_>>(), vec![(RowState::Played, 8), (RowState::Current, 9), (RowState::Next, 10)]);
        assert_eq!(v.guest_cur_row(), Some(1));
        assert!(!v.guest_rows_jump(), "a plain guest's rows are read-only");
        // an older host: no cur, all upcoming, numbered from 1
        let old = RoomView::from_part(&json!({ "role": "guest", "me": "2", "members": members, "can_control": true, "host_upcoming": up }));
        assert_eq!(old.guest_rows().iter().map(|r| (r.state, r.num)).collect::<Vec<_>>(), vec![(RowState::Next, 1), (RowState::Next, 2), (RowState::Next, 3)]);
        assert!(old.guest_rows_jump() && !old.room_queue_jumps());
        // a bad cur is ignored
        assert_eq!(RoomView::from_part(&json!({ "role": "guest", "host_upcoming": up, "host_cur": 9 })).host_cur, None);
        let h = RoomView::from_part(&json!({ "role": "host", "me": "1", "members": members, "settings": { "mode": "requests" } }));
        assert!(h.room_queue_jumps() && !h.guest_rows_jump());
        // ctl / args
        assert_eq!(ctl_msg("jump", &json!({ "vid": "a0000000000" })).unwrap(), json!({ "t": "ctl", "op": "jump", "vid": "a0000000000" }));
        assert_eq!(ctl_msg("jump", &json!({ "vid": "a0000000000", "id": "e1" })).unwrap()["id"], "e1");
        assert!(ctl_msg("jump", &json!({ "vid": "short" })).is_err());
        assert!(ctl_msg("jump", &json!({ "vid": "a0000000000", "id": "bad id!" })).is_err());
        assert_eq!(jump_args("a0000000000", ""), json!({ "vid": "a0000000000" }));
        assert_eq!(jump_args("a0000000000", "q1"), json!({ "vid": "a0000000000", "id": "q1" }));
    }

    #[test]
    fn room_likes_mapping_and_caps() {
        let a = "a0000000000";
        let lists = [a, "bad", "b0000000000", a, "c0000000000"];
        assert_eq!(room_vids(lists), ["a0000000000", "b0000000000", "c0000000000"], "valid, each once, in order");
        let many: Vec<String> = (0..100).map(|i| format!("v{i:010}")).collect();
        let room = room_vids(many.iter().map(|s| s.as_str()));
        assert_eq!(room.len(), LIKES_MAX);
        assert_eq!(my_room_likes(&room, |_| true).len(), LIKES_MAX);
        let liked = ["b0000000000".to_string(), "zz000000000".to_string()];
        let room = room_vids(lists);
        assert_eq!(my_room_likes(&room, |v| liked.iter().any(|l| l == v)), ["b0000000000"], "only the room's songs");
        assert_eq!(likes_msg(&[], ""), json!({ "t": "likes", "vids": [] }));
        let m = likes_msg(&["b0000000000".into(), "x".into()], "https://lh3.googleusercontent.com/a/abc=s88");
        assert_eq!(m["vids"], json!(["b0000000000"]));
        assert_eq!(m["photo"], "https://lh3.googleusercontent.com/a/abc=s88");
        for bad in ["http://lh3.googleusercontent.com/a", "https://evil.com/x.googleusercontent.com", "https://googleusercontent.com/a",
            "https://lh3.googleusercontent.com.evil.com/a", "https://x@lh3.googleusercontent.com/a", "javascript:alert(1)"] {
            assert!(!valid_photo(bad), "{bad}");
        }
        assert!(valid_photo("https://yt3.ggpht.com/abc"));
        assert!(!valid_photo(&format!("https://yt3.ggpht.com/{}", "a".repeat(PHOTO_MAX))));
    }

    #[test]
    fn room_view_likers() {
        let members = json!([
            { "id": "1", "name": "Ana", "host": true, "photo": "https://lh3.googleusercontent.com/a/x", "likes": ["a0000000000", "bad"] },
            { "id": "2", "name": "bia", "photo": "https://evil.com/p.png", "likes": ["a0000000000", "b0000000000"] },
            { "id": "3", "name": "Caio" }
        ]);
        let v = RoomView::from_part(&json!({ "role": "guest", "me": "2", "members": members }));
        let l = v.likers("a0000000000");
        assert_eq!(l.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Ana", "bia"]);
        assert_eq!(l[0].photo, "https://lh3.googleusercontent.com/a/x");
        assert_eq!(l[1].photo, "", "a photo off Google's hosts is dropped");
        assert_eq!(l[1].initial(), "B");
        assert!(v.likers("c0000000000").is_empty());
        assert!(RoomView::from_part(&json!({ "role": "none", "members": members })).likers("a0000000000").is_empty());
    }
}
