// Wire protocol: newline-delimited JSON.
//   request   {"id": 1, "cmd": "next", "args": {...}}
//   response  {"id": 1, "ok": true, "data": ...} | {"id": 1, "ok": false, "error": "..."}
//   subscribe {"id": 1, "cmd": "subscribe"} -> {"id": 1, "ok": true, "data": hello}, then events
//   event     {"ev": "state" | "now" | "time" | "queue" | "session" | "toast", "data": ...}
// A connection that subscribed only receives from then on.
use serde_json::{json, Value};

/// Bumped when a message changes shape. Clients accept any service at or above their minimum
/// (`client::MIN_PROTO`) and look at `caps` for optional features.
/// 2: the UI sends the badge colour (`badge`) and the service fetches covers with no UI.
/// 3: `config` command, hibernation (`session.player` = "hibernating"), `caps` in the hello.
/// 4: one session for every binary: queue host + player link + lists built by the service.
pub const PROTO_VERSION: u32 = 4;

/// The cap of a service that builds lists itself (`radio`, `play_list`, `play_query`, radio
/// continuation, a fresh radio when the queue runs out; see PROTOCOL.md "Lists").
pub const CAP_LISTS: &str = "lists";

/// `save_queue_options` / `save_queue` (saving the played part of the queue into a playlist).
pub const CAP_SAVE_QUEUE: &str = "save_queue";

/// `play_tracks` also plays the user's own files (see PROTOCOL.md "Local songs").
pub const CAP_LOCAL: &str = "local";

/// Optional features the service offers (hello `caps`).
pub const CAPS: &[&str] = &["badge", "config", "hibernate", "scrobble", CAP_PLAYER, CAP_QUEUE, CAP_LISTS, CAP_TOGETHER, CAP_TOGETHER_V2, CAP_TOGETHER_V3, CAP_TOGETHER_V4, CAP_TOGETHER_V5, CAP_SAVE_QUEUE, CAP_LOCAL];

/// The cap of a service that can listen together through the relay (`together_*` commands,
/// `session.together`; see PROTOCOL.md "Listen together").
pub const CAP_TOGETHER: &str = "together";

/// Listen together v2: room settings, the shared room queue and sends (`together_settings`,
/// `together_send`, `together_queue_op`; `session.together.settings / room_queue / can_send`).
pub const CAP_TOGETHER_V2: &str = "together_v2";

/// Listen together v3: the host's upcoming list for guests, the temporary DJ role and the host's
/// "play now or queue" choice in requests mode (`together_dj`, `together_host_pick`,
/// `session.together.my_role / can_control / host_upcoming`, error `room_pick_needed`).
pub const CAP_TOGETHER_V3: &str = "together_v3";

/// Listen together v4: the host's queue window for guests (`session.together.host_cur /
/// host_at`) and `together_jump` (the host, or a DJ through a v4 relay, plays a listed track now).
pub const CAP_TOGETHER_V4: &str = "together_v4";

/// 0.2.5 service: room likes and who-added stamps, `together_host_pick` with `how: next` for the host
/// and DJs, the alpha AI scan. Front ends require it so an older service (e.g. one started by an
/// older install of the other app) is replaced instead of refusing their commands.
pub const CAP_TOGETHER_V5: &str = "together_v5";

/// The cap of a service that hosts the player for a front end that keeps its own queue
/// (`player` command, `player` events; see PROTOCOL.md "Player link").
pub const CAP_PLAYER: &str = "player";

/// The cap of a service that owns the queue for a front end that only mirrors it
/// (`queue_session::QueueSession`; see PROTOCOL.md "Queue host").
pub const CAP_QUEUE: &str = "queue";

static APP_VERSION: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The version the hello reports: the binary hosting the service (set once by `run`).
pub fn set_app_version(v: &'static str) {
    let _ = APP_VERSION.set(v);
}

pub fn hello() -> Value {
    hello_caps(CAPS)
}

/// The hello of a session offering `caps` (each session announces its own optional features).
pub fn hello_caps(caps: &[&str]) -> Value {
    let version = APP_VERSION.get().copied().unwrap_or(env!("CARGO_PKG_VERSION"));
    json!({ "app": "ytune", "proto": PROTO_VERSION, "caps": caps, "version": version, "pid": std::process::id() })
}

pub fn request(id: u64, cmd: &str, args: Value) -> String {
    json!({ "id": id, "cmd": cmd, "args": args }).to_string()
}

pub fn ok(id: &Value, data: Value) -> String {
    json!({ "id": id, "ok": true, "data": data }).to_string()
}

pub fn err(id: &Value, e: &str) -> String {
    json!({ "id": id, "ok": false, "error": e }).to_string()
}

pub fn event(ev: &str, data: Value) -> String {
    json!({ "ev": ev, "data": data }).to_string()
}

/// A response line back to the caller's result.
pub fn parse_response(line: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("bad response: {e}"))?;
    if v["ok"] == true {
        Ok(v["data"].clone())
    } else {
        Err(v["error"].as_str().unwrap_or("error").to_string())
    }
}

/// The four parts every client mirrors. Built by the session (the app state behind the service);
/// plain JSON so no front-end type (Slint, ratatui) ever reaches the wire. Shapes: PROTOCOL.md.
/// `queue` is shared: a session keeps the last one it built (it can be a whole music folder) and
/// hands out the same `Arc` until the queue changes, so an unchanged queue costs no copy and no
/// comparison here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parts {
    pub now: Value,
    pub time: Value,
    pub queue: std::sync::Arc<Value>,
    pub session: Value,
}

impl Parts {
    pub fn snapshot(&self) -> Value {
        json!({ "now": self.now, "time": self.time, "queue": *self.queue, "session": self.session })
    }
}

/// What changed since the last broadcast. `time` is sent at most every `TIME_EVERY` and on jumps.
#[derive(Default)]
pub struct Diff {
    now: Value,
    queue: std::sync::Arc<Value>,
    session: Value,
    time: Value,
    time_at: Option<std::time::Instant>,
}

pub const TIME_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

impl Diff {
    pub fn events(&mut self, p: &Parts) -> Vec<String> {
        let mut out = vec![];
        if p.session != self.session {
            out.push(event("session", p.session.clone()));
            self.session = p.session.clone();
        }
        // the same Arc is the same queue: no deep comparison every loop
        if !std::sync::Arc::ptr_eq(&p.queue, &self.queue) {
            if *p.queue != *self.queue {
                out.push(format!("{{\"ev\":\"queue\",\"data\":{}}}", p.queue));
            }
            self.queue = p.queue.clone();
        }
        if p.now != self.now {
            out.push(event("now", p.now.clone()));
            self.now = p.now.clone();
        }
        let t = p.time.clone();
        let changed_state = t["playing"] != self.time["playing"] || t["dur"] != self.time["dur"];
        let jumped = (t["t"].as_f64().unwrap_or(0.0) - self.time["t"].as_f64().unwrap_or(0.0)).abs() > 2.0;
        let due = self.time_at.map(|a| a.elapsed() >= TIME_EVERY).unwrap_or(true);
        if t != self.time && (changed_state || jumped || due) {
            out.push(event("time", t.clone()));
            self.time = t;
            self.time_at = Some(std::time::Instant::now());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_response_lines() {
        let r: Value = serde_json::from_str(&request(7, "seek", json!({ "t": 30 }))).unwrap();
        assert_eq!(r["id"], 7);
        assert_eq!(r["cmd"], "seek");
        assert_eq!(parse_response(&ok(&json!(7), json!({ "a": 1 }))).unwrap()["a"], 1);
        assert_eq!(parse_response(&err(&json!(7), "nope")).unwrap_err(), "nope");
        assert!(!ok(&json!(1), json!("x\ny")).contains('\n'), "one line per message");
        let e: Value = serde_json::from_str(&event("toast", json!({ "text": "hi" }))).unwrap();
        assert_eq!(e["ev"], "toast");
        assert_eq!(hello()["proto"], PROTO_VERSION);
    }

    #[test]
    fn diff_sends_only_changes() {
        let mut p = Parts { now: json!({ "volume": 50 }), time: json!({ "t": 0.0, "dur": 0.0, "playing": false }), queue: json!({}).into(), session: json!({}) };
        let mut d = Diff::default();
        let first = d.events(&p);
        assert_eq!(first.len(), 4);
        assert!(d.events(&p).is_empty());
        p.now["volume"] = json!(10);
        let ev = d.events(&p);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].contains("\"now\""));
        p.time["playing"] = json!(true);
        assert!(d.events(&p).iter().any(|e| e.contains("\"time\"")), "play state goes out at once");
        // a new but equal queue is not sent; a changed one is, as a normal event line
        p.queue = json!({}).into();
        assert!(d.events(&p).is_empty());
        p.queue = json!({ "idx": 1 }).into();
        let ev = d.events(&p);
        let e: Value = serde_json::from_str(&ev[0]).unwrap();
        assert_eq!((ev.len(), e["ev"].as_str(), e["data"]["idx"].as_i64()), (1, Some("queue"), Some(1)));
    }
}
