// The service loop, front-end neutral: it owns a `Session` (the app state run headless, which drives
// the hidden player and the integrations), feeds it session messages, IPC requests and a tick, and
// broadcasts what changed to the subscribers. Transport: any `ipc::Transport` (local by default).
use crate::{ipc, proto};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

/// What a front end plugs into the service: the state machine behind the protocol.
/// Answers one request later (a command that waits for network work, e.g. `save_queue`).
pub type Reply = Box<dyn FnOnce(Result<Value, String>) + Send>;

pub trait Session {
    /// Messages its workers (player, network, integrations) send back to the loop.
    type Msg: Send + 'static;
    /// Runs one IPC command: the answer and whether the service should stop.
    fn handle(&mut self, cmd: &str, args: &Value) -> (Result<Value, String>, bool);
    fn message(&mut self, m: Self::Msg);
    /// A command answered later: the session keeps `reply` and calls it when done (the loop goes
    /// on meanwhile). Hands `reply` back for the commands `handle` answers at once.
    fn handle_deferred(&mut self, _cmd: &str, _args: &Value, reply: Reply) -> Option<Reply> {
        Some(reply)
    }
    /// Every `proto::TIME_EVERY`: delayed checks (stale ad, broken track).
    fn tick(&mut self);
    /// The parts clients mirror (see proto::Parts).
    fn parts(&self) -> proto::Parts;
    /// A one-off notice for the clients.
    fn take_toast(&mut self) -> Option<String> {
        None
    }
    /// After each step, before broadcasting (e.g. syncing system media controls).
    fn sync(&mut self) {}
    /// Whether at least one front end is subscribed.
    fn ui_connected(&mut self, _on: bool) {}
    /// The loop ended: pause and close the player.
    fn shutdown(&mut self) {}
    /// Checked after every tick: the session wants the service to stop on its own (e.g. its
    /// binary was replaced by a package upgrade and nothing is playing).
    fn wants_quit(&mut self) -> bool {
        false
    }
    /// Extra events to broadcast after this step, as (name, data) (e.g. raw player events).
    fn take_events(&mut self) -> Vec<(String, Value)> {
        vec![]
    }
    /// The optional features announced in the hello.
    fn caps() -> &'static [&'static str]
    where
        Self: Sized,
    {
        proto::CAPS
    }
}

pub struct ServeOpts {
    pub ep: String,
    pub transport: Box<dyn ipc::Transport>,
}

impl ServeOpts {
    /// The local transport (named pipe / unix socket) at `ep`.
    pub fn local(ep: String) -> ServeOpts {
        ServeOpts { ep, transport: Box::new(ipc::Local) }
    }
}

enum In<M> {
    App(M),
    Req { cmd: String, args: Value, reply: Sender<Result<Value, String>> },
    /// A subscriber and what it said about itself (`pid`, `client`) in the subscribe args.
    Sub(Sender<Out>, Value),
}

/// What the loop hands a subscriber's writer.
enum Out {
    Line(String),
    /// Write a `ping` now and tell whether the connection still takes it.
    Probe(Sender<bool>),
}

/// How long the `clients` answer waits for the subscribers' liveness probes.
const PROBE_WAIT: Duration = Duration::from_millis(500);

/// Drops the subscribers whose connection is gone. A closed peer is only noticed on a write (a
/// synchronous Windows pipe cannot be read while events are written to it), so each writer writes
/// a `ping` and reports back; a writer that does not answer in time is kept (errs on "someone is
/// here").
fn prune_gone(subs: &mut Vec<(Sender<Out>, Value)>) {
    let waits: Vec<Option<mpsc::Receiver<bool>>> = subs
        .iter()
        .map(|(s, _)| {
            let (tx, rx) = mpsc::channel();
            s.send(Out::Probe(tx)).ok().map(|_| rx)
        })
        .collect();
    let until = std::time::Instant::now() + PROBE_WAIT;
    let alive: Vec<bool> = waits
        .into_iter()
        .map(|w| match w {
            None => false,
            Some(rx) => match rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                Ok(ok) => ok,
                Err(mpsc::RecvTimeoutError::Disconnected) => false,
                Err(mpsc::RecvTimeoutError::Timeout) => true,
            },
        })
        .collect();
    let mut it = alive.into_iter();
    subs.retain(|_| it.next().unwrap_or(true));
}

#[derive(Debug, PartialEq)]
pub enum StartError {
    AlreadyRunning,
    Other(String),
}

/// Runs until the session asks to stop. Binds first: a second service reports AlreadyRunning.
/// `make` builds the session with the sender its workers report through.
pub fn run<S: Session>(opts: ServeOpts, make: impl FnOnce(Sender<S::Msg>) -> S) -> Result<(), StartError> {
    let mut listener = opts.transport.bind(&opts.ep).map_err(|e| match e {
        ipc::BindError::InUse => StartError::AlreadyRunning,
        ipc::BindError::Other(e) => StartError::Other(e),
    })?;
    let caps = S::caps();
    ytune_core::log::log("service", json!({ "start": proto::hello_caps(caps) }));
    let (tx, rx) = mpsc::channel::<In<S::Msg>>();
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
                        std::thread::spawn(move || serve_conn(s, tx, caps));
                    }
                    Err(e) => {
                        ytune_core::log::log("error", json!({ "where": "ipc-accept", "e": e.to_string() }));
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            })
            .map_err(|e| StartError::Other(e.to_string()))?;
    }
    let (mtx, mrx) = mpsc::channel::<S::Msg>();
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

    let mut st = make(mtx);
    let mut subs: Vec<(Sender<Out>, Value)> = vec![];
    let mut diff = proto::Diff::default();
    let mut last_tick = std::time::Instant::now();
    loop {
        let quit = match rx.recv_timeout(proto::TIME_EVERY) {
            Ok(In::App(m)) => {
                st.message(m);
                false
            }
            Ok(In::Req { cmd, args, reply }) => {
                if cmd != "get_cookies" {
                    ytune_core::log::log("ipc", json!({ "cmd": cmd }));
                }
                #[cfg(feature = "diag")]
                let t0 = std::time::Instant::now();
                // built in, for every session: who is subscribed (front ends decide on quit with it)
                // (a front end that just quit must not count: its subscription is probed first)
                if cmd == "clients" {
                    prune_gone(&mut subs);
                    st.ui_connected(!subs.is_empty());
                    let _ = reply.send(Ok(clients_info(&subs)));
                    false
                } else if cmd == "ext_state" {
                    // what the player of this process runs with (extensions alpha): the app offers a
                    // restart while it differs from the saved settings; null before the player started
                    #[cfg(any(windows, target_os = "linux"))]
                    let eff = crate::player::ext::effective();
                    #[cfg(not(any(windows, target_os = "linux")))]
                    let eff: Option<String> = None;
                    let _ = reply.send(Ok(json!({ "effective": eff })));
                    false
                } else if let Some(reply) = st.handle_deferred(&cmd, &args, Box::new(move |r| {
                    let _ = reply.send(r);
                })) {
                    let (result, quit) = st.handle(&cmd, &args);
                    #[cfg(feature = "diag")]
                    ipc_diag(&cmd, &args, Some(result.as_ref().map(|_| ()).map_err(|e| e.as_str())), t0.elapsed().as_millis() as u64);
                    reply(result);
                    quit
                } else {
                    #[cfg(feature = "diag")]
                    ipc_diag(&cmd, &args, None, t0.elapsed().as_millis() as u64);
                    false
                }
            }
            Ok(In::Sub(s, info)) => {
                ytune_core::diag::ev!("svc-sub", { "what": "subscribe", "client": info["client"].as_str().map(|c| c.chars().take(24).collect::<String>()), "client_pid": info["pid"], "count": subs.len() + 1 });
                if s.send(Out::Line(proto::event("state", st.parts().snapshot()))).is_ok() {
                    subs.push((s, info));
                }
                // a UI is here to read the cover: stop fetching it for the badge colour
                st.ui_connected(!subs.is_empty());
                false
            }
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => true,
        };
        // delayed checks (stale ad, broken track) even while player events keep coming
        if last_tick.elapsed() >= proto::TIME_EVERY {
            last_tick = std::time::Instant::now();
            st.tick();
        }
        let quit = quit || st.wants_quit();
        let mut out = vec![];
        if let Some(text) = st.take_toast() {
            out.push(proto::event("toast", json!({ "text": text })));
        }
        for (name, data) in st.take_events() {
            out.push(proto::event(&name, data));
        }
        st.sync();
        // building the parts copies the queue, which can be a whole music folder
        if !subs.is_empty() {
            out.extend(diff.events(&st.parts()));
        }
        if !out.is_empty() {
            #[cfg(feature = "diag")]
            let before = subs.len();
            subs.retain(|(s, _)| out.iter().all(|l| s.send(Out::Line(l.clone())).is_ok()));
            #[cfg(feature = "diag")]
            if subs.len() != before {
                ytune_core::diag::ev!("svc-sub", { "what": "unsubscribe", "gone": before - subs.len(), "count": subs.len() });
            }
            // the last UI left: from now on the service picks the badge colour itself
            st.ui_connected(!subs.is_empty());
        }
        if quit {
            break;
        }
    }
    ytune_core::log::log("service", json!({ "stop": true }));
    // subscribers see their stream end; the accept thread wakes up and leaves
    drop(subs);
    stop.store(true, Ordering::SeqCst);
    let _ = opts.transport.connect(&opts.ep);
    st.shutdown();
    opts.transport.cleanup(&opts.ep);
    // Discord bot history: best-effort upload before the daemon ends (no-op unless linked)
    ytune_core::discord_sync::flush_on_close();
    Ok(())
}

/// Argument names whose (scalar) values are safe to log in `svc-ipc`: never ids typed by the
/// user, queries, titles, urls, codes or cookies.
#[cfg(feature = "diag")]
const IPC_SAFE_ARGS: &[&str] = &["op", "action", "i", "idx", "on", "save", "volume", "shuffle", "repeat", "page", "tab", "how", "mode", "pid", "client"];

/// `svc-ipc`: one front-end command. Polling commands are sampled (once a minute per command,
/// with how many were skipped); the rest are written each time. `res`: None for deferred replies.
#[cfg(feature = "diag")]
fn ipc_diag(cmd: &str, args: &Value, res: Option<Result<(), &str>>, ms: u64) {
    use ytune_core::diag::Sampler;
    if !ytune_core::diag::on() {
        return;
    }
    static STATUS: Sampler = Sampler::new();
    static QUEUE: Sampler = Sampler::new();
    static CLIENTS: Sampler = Sampler::new();
    static COOKIES: Sampler = Sampler::new();
    static OTHER_POLL: Sampler = Sampler::new();
    let poll = match cmd {
        "status" => Some(&STATUS),
        "queue" => Some(&QUEUE),
        "clients" => Some(&CLIENTS),
        "get_cookies" => Some(&COOKIES),
        "hello" | "ext_state" | "ping" => Some(&OTHER_POLL),
        _ => None,
    };
    let failed = matches!(res, Some(Err(_)));
    let skipped = match poll {
        // errors are always written
        Some(s) if !failed && !s.ready(60_000) => return,
        Some(s) => s.take_skipped(),
        None => 0,
    };
    let mut safe = serde_json::Map::new();
    let mut names = Vec::new();
    if let Some(m) = args.as_object() {
        for (k, v) in m {
            names.push(k.clone());
            if IPC_SAFE_ARGS.contains(&k.as_str()) && (v.is_boolean() || v.is_number() || (v.is_string() && v.as_str().is_some_and(|s| s.len() <= 24))) {
                safe.insert(k.clone(), v.clone());
            }
        }
    }
    ytune_core::log::log(
        "svc-ipc",
        json!({ "cmd": cmd, "ok": res.map(|r| r.is_ok()), "err": res.and_then(|r| r.err()).map(|e| e.chars().take(60).collect::<String>()),
                "ms": ms, "arg_names": names, "safe_args": safe, "skipped": skipped }),
    );
}

/// The `clients` answer: `{count, clients: [{pid, client}]}` (gone subscribers already pruned).
fn clients_info(subs: &[(Sender<Out>, Value)]) -> Value {
    let list: Vec<Value> = subs.iter().map(|(_, i)| i.clone()).collect();
    json!({ "count": list.len(), "clients": list })
}

fn serve_conn<M>(s: Box<dyn ipc::Conn>, tx: Sender<In<M>>, caps: &'static [&'static str]) {
    let ping = proto::event("ping", json!({}));
    let Ok(mut w) = s.split_off() else { return };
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
            let (etx, erx) = mpsc::channel::<Out>();
            let info = json!({ "pid": req["args"]["pid"], "client": req["args"]["client"] });
            if writeln!(w, "{}", proto::ok(&id, proto::hello_caps(caps))).is_err() || tx.send(In::Sub(etx, info)).is_err() {
                return;
            }
            for o in erx {
                let (line, probe) = match o {
                    Out::Line(l) => (l, None),
                    Out::Probe(r) => (ping.clone(), Some(r)),
                };
                let ok = writeln!(w, "{line}").and_then(|_| w.flush()).is_ok();
                if let Some(r) = probe {
                    let _ = r.send(ok);
                }
                if !ok {
                    return;
                }
            }
            return;
        }
        if cmd == "hello" {
            let _ = writeln!(w, "{}", proto::ok(&id, proto::hello_caps(caps)));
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

    /// A minimal session: a counter, so the loop is tested with no player and no app state.
    struct Counter {
        n: i64,
        toast: Option<String>,
    }

    impl Session for Counter {
        type Msg = i64;
        fn handle(&mut self, cmd: &str, args: &Value) -> (Result<Value, String>, bool) {
            match cmd {
                "add" => {
                    self.n += args["by"].as_i64().unwrap_or(1);
                    (Ok(json!(self.n)), false)
                }
                "toast" => {
                    self.toast = Some("hi".into());
                    (Ok(Value::Null), false)
                }
                "shutdown" => (Ok(Value::Null), true),
                o => (Err(format!("unknown command '{o}'")), false),
            }
        }
        fn message(&mut self, m: i64) {
            self.n += m;
        }
        fn tick(&mut self) {}
        fn parts(&self) -> proto::Parts {
            proto::Parts { now: json!({ "n": self.n }), time: json!({ "t": 0.0, "dur": 0.0, "playing": false }), queue: json!({}).into(), session: json!({}) }
        }
        fn take_toast(&mut self) -> Option<String> {
            self.toast.take()
        }
    }

    #[test]
    fn loop_serves_any_session() {
        let ep = ipc::test_endpoint("srv");
        let ep2 = ep.clone();
        let (mtx_tx, mtx_rx) = mpsc::channel();
        let h = std::thread::spawn(move || {
            crate::run(ServeOpts::local(ep2), "9.9.9", |mtx| {
                mtx_tx.send(mtx).unwrap();
                Counter { n: 0, toast: None }
            })
        });
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)));
        assert_eq!(crate::run(ServeOpts::local(ep.clone()), "9.9.9", |_| Counter { n: 0, toast: None }).err(), Some(StartError::AlreadyRunning));
        let (hello, mut events) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
        assert_eq!(hello["proto"], proto::PROTO_VERSION);
        assert_eq!(hello["version"], "9.9.9");
        // the next event matching `f` (the first broadcast also repeats every part)
        let mut next = |f: &dyn Fn(&Value) -> bool| loop {
            let mut l = String::new();
            assert!(events.read_line(&mut l).unwrap() > 0, "stream ended");
            let v = serde_json::from_str::<Value>(&l).unwrap();
            if f(&v) {
                return v;
            }
        };
        assert_eq!(next(&|_| true)["ev"], "state");
        let mut c = ipc::Client::connect(&ep).unwrap();
        // built in: who is subscribed (this process, once)
        let cl = c.call("clients", json!({})).unwrap();
        assert_eq!(cl["count"], 1);
        assert_eq!(cl["clients"][0]["pid"], std::process::id());
        // a front end that just went away is not counted, even with no broadcast in between
        for _ in 0..3 {
            let (_, gone) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
            assert!(ipc::wait_until(|| c.call("clients", json!({})).unwrap()["count"] == 2, Duration::from_secs(2)));
            drop(gone);
            assert_eq!(c.call("clients", json!({})).unwrap()["count"], 1, "a closed subscription is pruned at once");
        }
        assert_eq!(c.call("add", json!({ "by": 2 })).unwrap(), 2);
        assert_eq!(c.call("nope", json!({})).unwrap_err(), "unknown command 'nope'");
        next(&|v| v["ev"] == "now" && v["data"]["n"] == 2);
        // a worker message goes through the loop too
        mtx_rx.recv().unwrap().send(5).unwrap();
        next(&|v| v["ev"] == "now" && v["data"]["n"] == 7);
        c.call("toast", json!({})).unwrap();
        next(&|v| v["ev"] == "toast");
        c.call("shutdown", json!({})).unwrap();
        h.join().unwrap().unwrap();
        assert!(ipc::alive(&ep).is_none());
    }
}
