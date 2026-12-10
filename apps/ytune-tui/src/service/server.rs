// `ytune service`: hosts ytune-service's one session (`ytune_service::serve`), exactly as
// `ytune-lite service` does. Nothing of the TUI runs in the service process.
pub use ytune_service::StartError;

/// Runs until `shutdown`. Binds first: a second service reports AlreadyRunning and exits.
/// `fake`: the fake player, no network, no integrations (tests).
pub fn run(ep: String, fake: bool) -> Result<(), StartError> {
    ytune_service::serve_as(ep, env!("CARGO_PKG_VERSION"), fake)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use super::super::{ipc, proto};
    use crate::app::{Msg, State};
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader};
    use std::time::{Duration, Instant};

    fn song(id: &str) -> Value {
        json!({ "kind": "song", "videoId": id, "title": format!("Song {id}"), "artist": "Artist", "duration": "3:00" })
    }

    /// The service as `ytune service` runs it, on the fake player and an isolated endpoint.
    pub fn start_test_service(tag: &str) -> (String, std::thread::JoinHandle<Result<(), StartError>>) {
        let ep = ipc::test_endpoint(tag);
        let ep2 = ep.clone();
        let h = std::thread::spawn(move || run(ep2, true));
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)), "service up");
        (ep, h)
    }

    /// Reads events until `f` matches one (or times out).
    fn wait_event(r: &mut BufReader<Box<dyn ipc::Conn>>, secs: u64, mut f: impl FnMut(&Value) -> bool) -> Option<Value> {
        let t0 = Instant::now();
        let mut line = String::new();
        while t0.elapsed() < Duration::from_secs(secs) {
            line.clear();
            if r.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let v: Value = serde_json::from_str(&line).ok()?;
            if f(&v) {
                return Some(v);
            }
        }
        None
    }

    #[test]
    fn service_end_to_end_with_fake_player() {
        let (ep, h) = start_test_service("e2e");
        // second instance refused: one service, one player
        assert_eq!(run(ep.clone(), true).err(), Some(StartError::AlreadyRunning));
        let (hello, mut events) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
        assert!(hello["proto"].as_u64().unwrap() >= ytune_service::client::MIN_PROTO as u64);
        for c in [proto::CAP_QUEUE, proto::CAP_LISTS, proto::CAP_PLAYER, "config", "hibernate"] {
            assert!(ytune_service::client::has_cap(&hello, c), "{c}");
        }
        let snap = wait_event(&mut events, 5, |v| v["ev"] == "state").expect("snapshot on subscribe");
        assert_eq!(snap["data"]["now"]["want"], "");

        let mut c = ipc::Client::connect(&ep).unwrap();
        let r = c.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("AD111111111"), song("a2222222222")] })).unwrap();
        assert_eq!(r["now"]["want"], "a0000000000");
        wait_event(&mut events, 5, |v| v["ev"] == "time" && v["data"]["playing"] == true && v["data"]["t"].as_f64().unwrap_or(0.0) > 0.0).expect("time ticks");
        c.call("seek", json!({ "t": 60 })).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "time" && v["data"]["t"].as_f64().unwrap_or(0.0) >= 60.0).expect("seek reported");

        // next: an ad plays first; Skip is refused until YouTube offers it
        c.call("next", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "now" && v["data"]["want"] == "AD111111111" && v["data"]["ad"] == true).expect("ad shown");
        c.call("config", json!({ "auto_skip_ads": false })).unwrap();
        c.call("skip_ad", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "toast").expect("not offered yet");
        wait_event(&mut events, 6, |v| v["ev"] == "now" && v["data"]["can_skip"] == true).expect("skip offered");
        c.call("skip_ad", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "now" && v["data"]["ad"] == false).expect("ad gone");

        let st = c.call("status", json!({})).unwrap();
        assert_eq!(st["queue"]["idx"], 1);
        c.call("vol", json!({ "v": 25 })).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "now" && v["data"]["volume"] == 25).expect("volume event");
        c.call("mute", json!({ "on": true })).unwrap();
        assert_eq!(c.call("status", json!({})).unwrap()["now"]["muted"], true);
        assert!(c.call("get_cookies", json!({})).unwrap()["cookies"].is_object());
        // lists built by the service: a radio starts with its song (no network here: only it)
        let r = c.call("radio", json!({ "song": song("r0000000000") })).unwrap();
        assert_eq!(r["now"]["want"], "r0000000000");
        assert!(c.call("radio", json!({ "song": {} })).is_err());
        assert!(c.call("play_query", json!({ "q": " " })).is_err());
        // likes need a session: a notice, no error
        c.call("like", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "toast").expect("sign in first");

        c.call("shutdown", json!({})).unwrap();
        assert!(wait_event(&mut events, 5, |_| false).is_none(), "event stream ends");
        h.join().unwrap().unwrap();
        assert!(ipc::alive(&ep).is_none());
    }

    /// A TUI in client mode: its State mirrors the service's events (no local player).
    fn tui_client(ep: &str) -> (State, std::sync::mpsc::Receiver<Msg>, super::super::client::Link) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (mut st, _) = State::new(crate::config::Config::default(), None);
        st.remote = true;
        let hello = super::super::client::subscribe(ep, tx.clone()).unwrap();
        assert!(ytune_service::client::check_hello(&hello, super::super::client::NEEDS).is_ok());
        (st, rx, super::super::client::Link::start(ep.to_string(), tx))
    }

    /// Feeds service events into the client's State until `f` holds.
    fn pump(st: &mut State, rx: &std::sync::mpsc::Receiver<Msg>, link: &super::super::client::Link, f: impl Fn(&State) -> bool) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            if f(st) {
                return true;
            }
            if let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
                for e in st.update(m) {
                    if let crate::app::Effect::Remote(v) = e {
                        link.send(v);
                    }
                }
            }
        }
        f(st)
    }

    #[test]
    fn two_tui_clients_share_one_queue() {
        let (ep, h) = start_test_service("two-tui");
        let (mut a, arx, alink) = tui_client(&ep);
        let (mut b, brx, blink) = tui_client(&ep);
        // client A picks a list; both mirror the same queue and track
        for e in a.play_tracks(vec![song("a0000000000"), song("a1111111111")], 1, false) {
            if let crate::app::Effect::Remote(v) = e {
                alink.send(v);
            }
        }
        assert!(pump(&mut a, &arx, &alink, |s| s.now.want == "a1111111111" && s.queue.items.len() == 2));
        assert!(pump(&mut b, &brx, &blink, |s| s.now.want == "a1111111111" && s.queue.items.len() == 2 && s.queue.idx == Some(1)));
        // client B pauses: A sees it
        assert!(pump(&mut a, &arx, &alink, |s| s.now.playing));
        for e in b.toggle() {
            if let crate::app::Effect::Remote(v) = e {
                blink.send(v);
            }
        }
        assert!(pump(&mut a, &arx, &alink, |s| !s.now.playing), "one player, seen by both");
        let cl = ipc::Client::connect(&ep).unwrap().call("clients", json!({})).unwrap();
        assert_eq!(cl["count"], 2);
        ipc::Client::connect(&ep).unwrap().call("shutdown", json!({})).unwrap();
        h.join().unwrap().unwrap();
    }

    #[test]
    fn hibernate_config_over_ipc() {
        let (ep, h) = start_test_service("hib");
        let (hello, _events) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
        assert!(ytune_service::client::has_cap(&hello, "hibernate"));
        let mut c = ipc::Client::connect(&ep).unwrap();
        assert_eq!(c.call("config", json!({})).unwrap()["idle_minutes"], ytune_service::policy::DEFAULT_IDLE_MINUTES);
        assert!(c.call("config", json!({ "idle_minutes": -1 })).is_err());
        assert_eq!(c.call("config", json!({ "idle_minutes": 25 })).unwrap()["idle_minutes"], 25);
        c.call("shutdown", json!({})).unwrap();
        h.join().unwrap().unwrap();
    }
}
