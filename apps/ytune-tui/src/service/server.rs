// The background service: one loop owning the session (headless State), the player and Discord,
// fed by player events, InnerTube answers and IPC requests; state changes go out to subscribers.
use super::{ipc, proto, session};
use crate::app::{Msg, State};
use crate::effects::Runner;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

pub struct Opts {
    pub ep: String,
    pub cfg: crate::config::Config,
    /// the fake player instead of the web view
    pub fake: bool,
    pub journal: Option<crate::player::fake::Journal>,
    /// InnerTube requests fail at once (tests)
    pub offline: bool,
    /// volume / shuffle / repeat written to tui.toml
    pub persist: bool,
    pub discord: bool,
    /// the Last.fm / ListenBrainz worker (off in tests: no network, no shared data folder)
    pub scrobble: bool,
    /// system media controls (SMTC / MPRIS); off in tests so they never touch the real OS
    pub media: bool,
}

impl Opts {
    pub fn new(ep: String, cfg: crate::config::Config) -> Opts {
        Opts { ep, cfg, fake: crate::player::fake_requested(), journal: None, offline: false, persist: true, discord: true, scrobble: true, media: true }
    }
}

enum In {
    App(Msg),
    Req { cmd: String, args: Value, reply: Sender<Result<Value, String>> },
    Sub(Sender<String>),
}

#[derive(Debug, PartialEq)]
pub enum StartError {
    AlreadyRunning,
    Other(String),
}

/// Runs until `shutdown`. Binds first: a second service reports AlreadyRunning and exits.
pub fn run(opts: Opts) -> Result<(), StartError> {
    let mut listener = ipc::Listener::bind(&opts.ep).map_err(|e| match e {
        ipc::BindError::InUse => StartError::AlreadyRunning,
        ipc::BindError::Other(e) => StartError::Other(e),
    })?;
    ytune_core::log::log("service", json!({ "start": proto::hello() }));
    let (tx, rx) = mpsc::channel::<In>();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (tx, stop) = (tx.clone(), stop.clone());
        std::thread::Builder::new()
            .name("ytune-ipc".into())
            .spawn(move || loop {
                let s = listener.accept();
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                match s {
                    Ok(s) => {
                        let tx = tx.clone();
                        std::thread::spawn(move || serve_conn(s, tx));
                    }
                    Err(e) => {
                        ytune_core::log::log("error", json!({ "where": "ipc-accept", "e": e.to_string() }));
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            })
            .map_err(|e| StartError::Other(e.to_string()))?;
    }
    let (mtx, mrx) = mpsc::channel::<Msg>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for m in mrx {
                if tx.send(In::App(m)).is_err() {
                    return;
                }
            }
        });
    }

    let (mut st, _) = State::new(opts.cfg, None);
    st.headless = true;
    st.discord_worker = opts.discord;
    let discord = opts.discord.then(|| ytune_core::discord::Discord::start(st.cfg.discord_presence, ytune_core::discord::Bar::from_str(&st.cfg.discord_bar)));
    let mut runner = Runner::new(mtx, discord);
    runner.headless = true;
    runner.offline = opts.offline;
    runner.persist = opts.persist;
    runner.fake_player = opts.fake;
    runner.journal = opts.journal;
    runner.media_owner = opts.media;
    runner.media_config(st.cfg.media_controls);
    if opts.scrobble {
        runner.start_scrobbler(st.cfg.scrobble);
    }
    let fx = st.init();
    runner.run(fx, &st.cfg);

    let mut subs: Vec<Sender<String>> = vec![];
    let mut diff = proto::Diff::default();
    let mut last_tick = std::time::Instant::now();
    loop {
        let (fx, quit) = match rx.recv_timeout(proto::TIME_EVERY) {
            Ok(In::App(m)) => {
                if let Msg::Player(v) = &m {
                    log_player(v);
                }
                (st.update(m), false)
            }
            Ok(In::Req { cmd, args, reply }) => {
                let api = runner.api.clone();
                let cookies = move || {
                    let c = api.cookies.lock().unwrap().clone();
                    let cfg = api.cfg.lock().unwrap();
                    json!({ "cookies": c, "ytcfg": { "clientVersion": cfg.client_version, "visitorData": cfg.visitor_data } })
                };
                if cmd != "get_cookies" {
                    ytune_core::log::log("ipc", json!({ "cmd": cmd }));
                }
                let o = session::handle(&mut st, &cmd, &args, &cookies);
                let _ = reply.send(o.result);
                (o.fx, o.quit)
            }
            Ok(In::Sub(s)) => {
                if s.send(proto::event("state", proto::snapshot(&st))).is_ok() {
                    subs.push(s);
                }
                // a UI is here to read the cover: stop fetching it for the badge colour
                (st.set_ui_connected(!subs.is_empty()), false)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (vec![], false),
            Err(mpsc::RecvTimeoutError::Disconnected) => (vec![], true),
        };
        runner.run(fx, &st.cfg);
        // delayed checks (stale ad, broken track) even while player events keep coming
        if last_tick.elapsed() >= proto::TIME_EVERY {
            last_tick = std::time::Instant::now();
            let fx = st.update(Msg::Tick);
            runner.run(fx, &st.cfg);
        }
        let mut out = vec![];
        if let Some((text, _)) = st.toast.take() {
            out.push(proto::event("toast", json!({ "text": text })));
        }
        runner.media_sync(&st);
        out.extend(diff.events(&st));
        if !out.is_empty() {
            subs.retain(|s| out.iter().all(|l| s.send(l.clone()).is_ok()));
            // the last UI left: from now on the service picks the badge colour itself
            let fx = st.set_ui_connected(!subs.is_empty());
            runner.run(fx, &st.cfg);
        }
        if quit {
            break;
        }
    }
    ytune_core::log::log("service", json!({ "stop": true }));
    // subscribers see their stream end; the accept thread wakes up and leaves
    drop(subs);
    stop.store(true, Ordering::SeqCst);
    let _ = ipc::connect(&opts.ep);
    if let Some(p) = runner.player.take() {
        p.send(crate::player::PCmd::Cmd(crate::app::cmd_str("pauseVideo", "")));
        drop(p);
        std::thread::sleep(Duration::from_millis(200));
    }
    ipc::cleanup(&opts.ep);
    Ok(())
}

fn log_player(v: &Value) {
    // cookie values never reach the log: only whether there was a session
    if v["ev"] == "tui-cookies" {
        let logged = serde_json::from_value::<ytune_core::player::Cookies>(v["p"]["cookies"].clone()).map(|c| ytune_core::player::is_logged(&c)).unwrap_or(false);
        ytune_core::log::log("p:tui-cookies", json!({ "ok": v["p"]["ok"], "logged": logged }));
    } else if v["ev"] != "yt-time" {
        ytune_core::log::log(&format!("p:{}", v["ev"].as_str().unwrap_or("?")), v["p"].clone());
    }
}

fn serve_conn(s: ipc::Stream, tx: Sender<In>) {
    let Ok(mut w) = s.try_clone() else { return };
    let mut r = BufReader::new(s);
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let req: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(w, "{}", proto::err(&Value::Null, &format!("bad request: {e}")));
                continue;
            }
        };
        let id = req["id"].clone();
        let cmd = req["cmd"].as_str().unwrap_or("").to_string();
        if cmd == "subscribe" {
            let (etx, erx) = mpsc::channel::<String>();
            if writeln!(w, "{}", proto::ok(&id, proto::hello())).is_err() || tx.send(In::Sub(etx)).is_err() {
                return;
            }
            for ev in erx {
                if writeln!(w, "{ev}").and_then(|_| w.flush()).is_err() {
                    return;
                }
            }
            return;
        }
        if cmd == "hello" {
            let _ = writeln!(w, "{}", proto::ok(&id, proto::hello()));
            continue;
        }
        let (rtx, rrx) = mpsc::channel();
        if tx.send(In::Req { cmd, args: req["args"].clone(), reply: rtx }).is_err() {
            let _ = writeln!(w, "{}", proto::err(&id, "service is stopping"));
            return;
        }
        let out = match rrx.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(d)) => proto::ok(&id, d),
            Ok(Err(e)) => proto::err(&id, &e),
            Err(_) => proto::err(&id, "service did not answer"),
        };
        if writeln!(w, "{out}").and_then(|_| w.flush()).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn song(id: &str) -> Value {
        json!({ "kind": "song", "videoId": id, "title": format!("Song {id}"), "artist": "Artist", "duration": "3:00" })
    }

    pub fn start_test_service(tag: &str) -> (String, std::thread::JoinHandle<Result<(), StartError>>, crate::player::fake::Journal) {
        let ep = ipc::test_endpoint(tag);
        let journal: crate::player::fake::Journal = Default::default();
        let mut o = Opts::new(ep.clone(), crate::config::Config::default());
        o.fake = true;
        o.journal = Some(journal.clone());
        o.offline = true;
        o.persist = false;
        o.discord = false;
        o.scrobble = false;
        o.media = false;
        let h = std::thread::spawn(move || run(o));
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)), "service up");
        (ep, h, journal)
    }

    /// Reads events until `f` matches one (or times out).
    fn wait_event(r: &mut BufReader<ipc::Stream>, secs: u64, mut f: impl FnMut(&Value) -> bool) -> Option<Value> {
        let t0 = Instant::now();
        let mut line = String::new();
        while t0.elapsed() < Duration::from_secs(secs) {
            line.clear();
            if r.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let v: Value = serde_json::from_str(&line).ok()?;
            if std::env::var("YTUNE_TEST_TRACE").is_ok() {
                eprintln!("ev {v}");
            }
            if f(&v) {
                return Some(v);
            }
        }
        None
    }

    #[test]
    fn service_end_to_end_with_fake_player() {
        let (ep, h, journal) = start_test_service("e2e");
        // second instance refused
        assert_eq!(run(Opts::new(ep.clone(), crate::config::Config::default())).err(), Some(StartError::AlreadyRunning));
        let (hello, mut events) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
        assert_eq!(hello["proto"], proto::PROTO_VERSION);
        let snap = wait_event(&mut events, 5, |v| v["ev"] == "state").expect("snapshot on subscribe");
        assert_eq!(snap["data"]["now"]["want"], "");
        // the fake player becomes ready (maybe already in the snapshot)
        if snap["data"]["session"]["player"] != "ready" {
            wait_event(&mut events, 5, |v| v["ev"] == "session" && v["data"]["player"] == "ready").expect("player ready");
        }

        let mut c = ipc::Client::connect(&ep).unwrap();
        let r = c.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("AD111111111"), song("a2222222222")] })).unwrap();
        assert_eq!(r["now"]["want"], "a0000000000");
        wait_event(&mut events, 5, |v| v["ev"] == "time" && v["data"]["playing"] == true && v["data"]["t"].as_f64().unwrap_or(0.0) > 0.0).expect("time ticks");
        c.call("seek", json!({ "t": 60 })).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "time" && v["data"]["t"].as_f64().unwrap_or(0.0) >= 60.0).expect("seek reported");

        // next: an ad plays first; Skip is refused until YouTube offers it
        c.call("next", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "now" && v["data"]["want"] == "AD111111111" && v["data"]["ad"] == true).expect("ad shown");
        c.call("skip_ad", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "toast").expect("not offered yet");
        wait_event(&mut events, 6, |v| v["ev"] == "now" && v["data"]["can_skip"] == true).expect("skip offered");
        c.call("skip_ad", json!({})).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "now" && v["data"]["ad"] == false).expect("ad gone");
        assert_eq!(journal.lock().unwrap().iter().filter(|c| *c == "SkipAd").count(), 1, "Skip pressed once, only after the offer");

        let st = c.call("status", json!({})).unwrap();
        assert_eq!(st["queue"]["idx"], 1);
        c.call("vol", json!({ "v": 25 })).unwrap();
        wait_event(&mut events, 5, |v| v["ev"] == "now" && v["data"]["volume"] == 25).expect("volume event");
        assert!(c.call("get_cookies", json!({})).unwrap()["cookies"].is_object());

        c.call("shutdown", json!({})).unwrap();
        assert!(wait_event(&mut events, 5, |_| false).is_none(), "event stream ends");
        h.join().unwrap().unwrap();
        assert!(ipc::alive(&ep).is_none());
        assert!(journal.lock().unwrap().iter().any(|c| c == "Shutdown"), "player closed");
    }
}
