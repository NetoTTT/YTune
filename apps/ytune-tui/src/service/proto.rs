// Wire protocol: newline-delimited JSON.
//   request   {"id": 1, "cmd": "next", "args": {...}}
//   response  {"id": 1, "ok": true, "data": ...} | {"id": 1, "ok": false, "error": "..."}
//   subscribe {"id": 1, "cmd": "subscribe"} -> {"id": 1, "ok": true, "data": hello}, then events
//   event     {"ev": "state" | "now" | "time" | "queue" | "session" | "toast", "data": ...}
// A connection that subscribed only receives from then on.
use crate::app::{PlayerState, State};
use serde_json::{json, Value};

/// Bumped when a message changes shape; clients refuse a different major.
/// Bumped when a message changes shape; clients refuse a different major.
/// 2: the UI sends the badge colour (`badge`) and the service fetches covers with no UI.
pub const PROTO_VERSION: u32 = 2;

pub fn hello() -> Value {
    json!({ "app": "ytune", "proto": PROTO_VERSION, "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id() })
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

pub fn now_part(st: &State) -> Value {
    let cur = st.queue.current();
    json!({
        "want": st.now.want,
        "title": cur.map(|x| x["title"].clone()).unwrap_or(Value::Null),
        "artist": cur.map(crate::model::song_sub),
        "rating": st.now.rating,
        "ad": st.now.ad,
        "can_skip": st.now.can_skip,
        "ad_cd": [st.now.ad_cd.0, st.now.ad_cd.1],
        "ad_pos": [st.now.ad_pos.0.round(), st.now.ad_pos.1.round()],
        "volume": st.now.volume,
        "muted": st.now.muted,
        "cover": cur.map(crate::model::art_thumb).unwrap_or_default(),
    })
}

pub fn time_part(st: &State) -> Value {
    json!({ "t": (st.now.pos() * 10.0).round() / 10.0, "dur": st.now.dur, "playing": st.now.playing })
}

pub fn queue_part(st: &State) -> Value {
    json!({
        "items": st.queue.items,
        "idx": st.queue.idx,
        "shuffle": st.queue.shuffle,
        "repeat": st.queue.repeat,
        "gen": st.queue.gen,
    })
}

pub fn session_part(st: &State) -> Value {
    let (player, reason) = match &st.player {
        PlayerState::Off => ("off", String::new()),
        PlayerState::Starting => ("starting", String::new()),
        PlayerState::Ready => ("ready", String::new()),
        PlayerState::BrowseOnly(r) => ("browse", r.clone()),
    };
    json!({ "player": player, "reason": reason, "logged": st.logged, "account": st.account, "login_open": st.login_open })
}

pub fn snapshot(st: &State) -> Value {
    json!({ "now": now_part(st), "time": time_part(st), "queue": queue_part(st), "session": session_part(st) })
}

/// What changed since the last broadcast. `time` is sent at most every `TIME_EVERY` and on jumps.
#[derive(Default)]
pub struct Diff {
    now: Value,
    queue: Value,
    session: Value,
    time: Value,
    time_at: Option<std::time::Instant>,
}

pub const TIME_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

impl Diff {
    pub fn events(&mut self, st: &State) -> Vec<String> {
        let mut out = vec![];
        for (name, part, last) in [("session", session_part(st), &mut self.session), ("queue", queue_part(st), &mut self.queue), ("now", now_part(st), &mut self.now)] {
            if &part != last {
                out.push(event(name, part.clone()));
                *last = part;
            }
        }
        let t = time_part(st);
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
        let (mut st, _) = State::new(crate::config::Config::default(), None);
        let mut d = Diff::default();
        let first = d.events(&st);
        assert_eq!(first.len(), 4);
        assert!(d.events(&st).is_empty());
        st.now.volume = 10;
        let ev = d.events(&st);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].contains("\"now\""));
        st.now.playing = true;
        assert!(d.events(&st).iter().any(|e| e.contains("\"time\"")), "play state goes out at once");
    }
}
