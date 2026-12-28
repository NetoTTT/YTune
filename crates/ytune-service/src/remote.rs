// The hidden player of a service, seen by a front end as a local `PlayerBackend` (the desktop app in
// client mode; a mobile front end may reuse it). Commands become `player` service commands, sent in
// order on a worker thread; the service's `player` events come back as the raw bridge events
// (`{ev, p}`: yt-time, yt-state, yt-ad, yt-ready...) on the front end's UI thread through `Post`.
// Nothing here blocks the caller: connecting (and starting the service when none answers) happens
// on the worker. If the service cannot be reached, or is one without the player link, the front end
// gets `process-failed` (its usual recovery) and `failed()` turns true so it can fall back to its
// in-process player.
use crate::{client, ipc, proto};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use ytune_core::player::{Cookies, PlayerBackend};

/// Runs a closure on the front end's UI thread (e.g. `slint::invoke_from_event_loop`).
pub type Post = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;
/// Starts the service detached (e.g. `daemon::spawn_detached`).
pub type Spawn = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// The service could not host the player this run: the front end should use its own.
static FAILED: AtomicBool = AtomicBool::new(false);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn failed() -> bool {
    FAILED.load(Ordering::SeqCst)
}

/// The front end found the service unusable on its own (e.g. a startup probe).
pub fn mark_failed() {
    FAILED.store(true, Ordering::SeqCst);
}

#[doc(hidden)]
pub fn reset_failed() {
    FAILED.store(false, Ordering::SeqCst);
}

/// A `PlayerBackend` call as the `player` command's arguments.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Load(String),
    Cmd(String),
    Eval(String),
    Reload(String),
    SetAd(bool),
    SkipAd,
    Cookies,
    DeleteCookies,
    Close,
    /// any other service command (queue host: `play_tracks`, `queue_set`, `config`...)
    Call(String, Value),
}

pub fn op_args(op: &Op) -> Value {
    match op {
        Op::Load(id) => json!({ "op": "load", "id": id }),
        Op::Cmd(c) => json!({ "op": "cmd", "c": c }),
        Op::Eval(js) => json!({ "op": "eval", "js": js }),
        Op::Reload(id) => json!({ "op": "reload", "id": id }),
        Op::SetAd(on) => json!({ "op": "set_ad", "on": on }),
        Op::SkipAd => json!({ "op": "skip_ad" }),
        Op::Cookies => json!({ "op": "cookies" }),
        Op::DeleteCookies => json!({ "op": "delete_cookies" }),
        Op::Close => json!({ "op": "close" }),
        Op::Call(_, a) => a.clone(),
    }
}

/// What a service event means to the front end.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// a bridge event, as the in-process player would have reported it
    Bridge(Value),
    /// the answer to `cookies()`
    Cookies(Result<Cookies, String>),
    /// the service went away: the front end recovers like after a crashed web view
    Gone,
    /// a service event for a front end that mirrors the queue host (`state`, `now`, `queue`,
    /// `session`, `toast`, `scrobble`, and `hello` once connected)
    Service(Value),
    Ignore,
}

pub fn map_event(v: &Value) -> Incoming {
    match v["ev"].as_str().unwrap_or("") {
        "player" => {
            let b = &v["data"];
            if b["ev"] == "tui-cookies" {
                let p = &b["p"];
                return Incoming::Cookies(if p["ok"] == true {
                    Ok(p["cookies"].as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default())
                } else {
                    Err(p["e"].as_str().unwrap_or("cookies").to_string())
                });
            }
            if b["ev"].is_string() {
                Incoming::Bridge(b.clone())
            } else {
                Incoming::Ignore
            }
        }
        "gone" => Incoming::Gone,
        "state" | "now" | "time" | "queue" | "session" | "toast" | "scrobble" | "hello" | "restarting" | "save_queue_options" | "save_queue" | "config" | "cookies_changed" => Incoming::Service(v.clone()),
        // a refused slow command (client::SLOW): its own answer
        "error" if v["data"]["cmd"].as_str().is_some_and(|c| client::SLOW.contains(&c)) => Incoming::Service(v.clone()),
        _ => Incoming::Ignore,
    }
}

/// The bridge event the front end gets when the service is lost. `restarting`: the service said
/// it hands its state over to the next one (wait for it instead of recovering on its own).
pub fn gone_event(why: &str, restarting: bool) -> Value {
    json!({ "ev": "process-failed", "p": { "service": why, "restarting": restarting } })
}

struct Inner {
    on_msg: Rc<dyn Fn(Value)>,
    on_service: RefCell<Option<Rc<dyn Fn(Value)>>>,
    /// the service announced a restart with hand-over
    restarting: std::cell::Cell<bool>,
    waiters: RefCell<Vec<Box<dyn FnOnce(Result<Cookies, String>)>>>,
}

thread_local! {
    static LIVE: RefCell<HashMap<u64, Weak<Inner>>> = RefCell::new(HashMap::new());
}

/// On the UI thread: hands one service event to the player it belongs to.
fn dispatch(id: u64, v: Value) {
    let Some(inner) = LIVE.with(|l| l.borrow().get(&id).and_then(|w| w.upgrade())) else { return };
    match map_event(&v) {
        Incoming::Bridge(b) => (inner.on_msg)(b),
        Incoming::Cookies(r) => {
            let ws: Vec<_> = inner.waiters.borrow_mut().drain(..).collect();
            for w in ws {
                w(r.clone());
            }
        }
        Incoming::Gone => {
            LIVE.with(|l| l.borrow_mut().remove(&id));
            let why = v["p"]["why"].as_str().unwrap_or("gone").to_string();
            (inner.on_msg)(gone_event(&why, inner.restarting.get()));
        }
        Incoming::Service(v) => {
            if v["ev"] == "restarting" {
                inner.restarting.set(true);
            }
            let f = inner.on_service.borrow().clone();
            if let Some(f) = f {
                f(v);
            }
        }
        Incoming::Ignore => {}
    }
}

/// Connects to the service at `ep`, starting it with `spawn` when none answers (or replacing an
/// older one that does not host the player). Blocking: call it off the UI thread.
pub fn ensure_service(ep: &str, spawn: &dyn Fn() -> Result<(), String>) -> Result<Value, String> {
    client::ensure_service(ep, spawn, &[proto::CAP_PLAYER, proto::CAP_TOGETHER_V5, proto::CAP_SAVE_QUEUE])
}

pub struct RemotePlayer {
    id: u64,
    tx: Sender<Op>,
    alive: Arc<AtomicBool>,
    inner: Rc<Inner>,
}

impl RemotePlayer {
    /// Starts on `first` (a video id, maybe with `&t=Ns`), like the in-process player.
    pub fn start(ep: String, spawn: Spawn, post: Post, first: &str, on_msg: Rc<dyn Fn(Value)>) -> Rc<RemotePlayer> {
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        let inner = Rc::new(Inner { on_msg, on_service: RefCell::new(None), restarting: Default::default(), waiters: RefCell::new(vec![]) });
        LIVE.with(|l| l.borrow_mut().insert(id, Rc::downgrade(&inner)));
        let (tx, rx) = mpsc::channel::<Op>();
        let alive = Arc::new(AtomicBool::new(true));
        // an empty `first` only links up (a front end mirroring the queue host)
        if !first.is_empty() {
            let _ = tx.send(Op::Load(first.to_string()));
        }
        let alive2 = alive.clone();
        std::thread::Builder::new()
            .name("ytune-remote-player".into())
            .spawn(move || worker(ep, spawn, post, id, rx, alive2))
            .expect("remote player thread");
        Rc::new(RemotePlayer { id, tx, alive, inner })
    }

    fn send(&self, op: Op) {
        let _ = self.tx.send(op);
    }

    /// Sends any service command, in order with the player commands (answers are not awaited;
    /// errors are logged).
    pub fn call(&self, cmd: &str, args: Value) {
        self.send(Op::Call(cmd.to_string(), args));
    }

    /// Where the non-player service events go (on the UI thread), e.g. the queue mirror.
    pub fn on_service(&self, f: Rc<dyn Fn(Value)>) {
        *self.inner.on_service.borrow_mut() = Some(f);
    }
}

fn worker(ep: String, spawn: Spawn, post: Post, id: u64, rx: mpsc::Receiver<Op>, alive: Arc<AtomicBool>) {
    let fail = |e: String| {
        ytune_core::log::log("error", json!({ "where": "remote-player", "e": e }));
        FAILED.store(true, Ordering::SeqCst);
        post(Box::new(move || dispatch(id, json!({ "ev": "gone", "p": { "why": e } }))));
    };
    let hello = match ensure_service(&ep, &*spawn) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    post(Box::new(move || dispatch(id, json!({ "ev": "hello", "data": hello }))));
    // events: posted to the UI thread until this player is dropped
    let (p2, a2) = (post.clone(), alive.clone());
    let sink: client::Sink = Box::new(move |v| {
        if !a2.load(Ordering::SeqCst) {
            return false;
        }
        p2(Box::new(move || dispatch(id, v)));
        true
    });
    if let Err(e) = client::subscribe(&ep, sink) {
        return fail(e);
    }
    let mut conn: Option<ipc::Client> = None;
    for op in rx {
        // answered after network work: on their own connection, the answer comes back as a
        // service event named after the command (or `error` with `cmd`), see client::SLOW
        if let Op::Call(cmd, args) = &op {
            if client::SLOW.contains(&cmd.as_str()) {
                let (ep, post, cmd, args) = (ep.clone(), post.clone(), cmd.clone(), args.clone());
                std::thread::spawn(move || {
                    let r = ipc::Client::connect(&ep).and_then(|mut c| c.call_raw(&cmd, args));
                    let ev = match r {
                        Ok(Ok(d)) => json!({ "ev": cmd, "data": d }),
                        Ok(Err(e)) => json!({ "ev": "error", "data": { "text": e, "cmd": cmd } }),
                        Err(e) => json!({ "ev": "error", "data": { "text": e, "cmd": cmd } }),
                    };
                    post(Box::new(move || dispatch(id, ev)));
                });
                continue;
            }
        }
        let close = op == Op::Close;
        let mut sent = false;
        // one reconnect: the connection may have dropped
        for _ in 0..2 {
            if conn.is_none() {
                conn = ipc::Client::connect(&ep).ok();
            }
            let Some(c) = conn.as_mut() else { break };
            let cmd = match &op {
                Op::Call(c, _) => c.as_str(),
                _ => "player",
            };
            match c.call_raw(cmd, op_args(&op)) {
                Ok(r) => {
                    // the settings as the service has them (the music folders every front end shares)
                    if let (Ok(d), "config") = (&r, cmd) {
                        let ev = json!({ "ev": "config", "data": d });
                        ytune_core::diag::ev!("svc-config-answer", { "local_dirs": d["local_dirs"].as_array().map(|a| a.len()), "set": d["local_dirs_set"].as_bool() });
                        post(Box::new(move || dispatch(id, ev)));
                    }
                    if let Err(e) = r {
                        ytune_core::log::log("error", json!({ "where": "remote-player", "cmd": cmd, "op": op_args(&op)["op"], "e": e }));
                        // a refused listen-together command says why (bad code, not connected...)
                        if cmd.starts_with("together_") {
                            let t = json!({ "ev": "toast", "data": { "text": e } });
                            post(Box::new(move || dispatch(id, t)));
                        }
                    }
                    sent = true;
                    break;
                }
                Err(_) => conn = None,
            }
        }
        if close {
            return;
        }
        if !sent && alive.load(Ordering::SeqCst) {
            return fail("service unreachable".into());
        }
    }
}

impl Drop for RemotePlayer {
    fn drop(&mut self) {
        LIVE.with(|l| l.borrow_mut().remove(&self.id));
        self.send(Op::Close);
        self.alive.store(false, Ordering::SeqCst);
    }
}

impl PlayerBackend for RemotePlayer {
    fn load(&self, id: &str) {
        self.send(Op::Load(id.to_string()));
    }
    fn cmd(&self, c: &str) {
        self.send(Op::Cmd(c.to_string()));
    }
    fn eval(&self, js: &str) {
        self.send(Op::Eval(js.to_string()));
    }
    fn reload(&self, id: &str) {
        self.send(Op::Reload(id.to_string()));
    }
    fn set_ad(&self, ad: bool) {
        self.send(Op::SetAd(ad));
    }
    fn skip_ad(&self) {
        self.send(Op::SkipAd);
    }
    fn cookies(&self, done: Box<dyn FnOnce(Result<Cookies, String>)>) {
        self.inner.waiters.borrow_mut().push(done);
        self.send(Op::Cookies);
    }
    /// Queued in order like every command (the service deletes them before any later reload).
    fn delete_cookies(&self) -> Result<(), String> {
        self.send(Op::DeleteCookies);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue_session::{QueueOpts, QueueSession};
    use crate::server::ServeOpts;
    use std::time::Duration;

    #[test]
    fn maps_commands_and_events() {
        assert_eq!(op_args(&Op::Load("abc".into())), json!({ "op": "load", "id": "abc" }));
        assert_eq!(op_args(&Op::Cmd("{op:'pauseVideo'}".into())), json!({ "op": "cmd", "c": "{op:'pauseVideo'}" }));
        assert_eq!(op_args(&Op::SetAd(true)), json!({ "op": "set_ad", "on": true }));
        assert_eq!(op_args(&Op::SkipAd)["op"], "skip_ad");
        // every op the desktop sends is one the player session understands
        for op in [Op::Load("a".into()), Op::Cmd("c".into()), Op::Eval("1".into()), Op::Reload("a".into()), Op::SetAd(false), Op::SkipAd, Op::Cookies] {
            assert!(crate::queue_session::player_cmd(&op_args(&op)).is_ok(), "{op:?}");
        }
        let t = json!({ "ev": "yt-time", "p": { "t": 3.0, "d": 100.0, "s": 1, "id": "abc" } });
        assert_eq!(map_event(&json!({ "ev": "player", "data": t })), Incoming::Bridge(t.clone()));
        let st = json!({ "ev": "yt-state", "p": { "s": 2, "id": "abc" } });
        assert_eq!(map_event(&json!({ "ev": "player", "data": st })), Incoming::Bridge(st.clone()));
        let c = map_event(&json!({ "ev": "player", "data": { "ev": "tui-cookies", "p": { "ok": true, "cookies": { "SAPISID": "x" } } } }));
        assert_eq!(c, Incoming::Cookies(Ok([("SAPISID".to_string(), "x".to_string())].into_iter().collect())));
        assert!(matches!(map_event(&json!({ "ev": "player", "data": { "ev": "tui-cookies", "p": { "ok": false, "e": "no" } } })), Incoming::Cookies(Err(_))));
        assert_eq!(map_event(&json!({ "ev": "gone" })), Incoming::Gone);
        assert_eq!(map_event(&json!({ "ev": "time", "data": {} })), Incoming::Service(json!({ "ev": "time", "data": {} })));
        assert_eq!(map_event(&json!({ "ev": "other" })), Incoming::Ignore);
        assert!(matches!(map_event(&json!({ "ev": "config", "data": { "local_dirs": [] } })), Incoming::Service(_)), "the shared music folders");
        // slow commands answer as events of their own name, their refusals as `error` with `cmd`
        assert!(matches!(map_event(&json!({ "ev": "save_queue", "data": {} })), Incoming::Service(_)));
        assert!(matches!(map_event(&json!({ "ev": "error", "data": { "cmd": "save_queue_options" } })), Incoming::Service(_)));
        assert_eq!(map_event(&json!({ "ev": "error", "data": { "cmd": "next" } })), Incoming::Ignore);
        assert_eq!(op_args(&Op::Call("queue_set".into(), json!({ "tracks": [] }))), json!({ "tracks": [] }));
        assert_eq!(gone_event("x", false)["ev"], "process-failed");
        assert_eq!(gone_event("x", true)["p"]["restarting"], true);
        assert!(matches!(map_event(&json!({ "ev": "restarting", "data": {} })), Incoming::Service(_)));
    }

    /// The UI thread of the test: runs what the workers post.
    fn pump(rx: &mpsc::Receiver<Box<dyn FnOnce() + Send>>, until: &dyn Fn() -> bool) -> bool {
        let t0 = std::time::Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            if let Ok(f) = rx.recv_timeout(Duration::from_millis(50)) {
                f();
            }
            if until() {
                return true;
            }
        }
        false
    }

    #[test]
    fn drives_a_fake_player_service() {
        let ep = ipc::test_endpoint("remote");
        let (ptx, prx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let ptx = std::sync::Mutex::new(ptx);
        let post: Post = Arc::new(move |f| {
            let _ = ptx.lock().unwrap().send(f);
        });
        // "starting the service" runs it in a thread, with the fake player
        let handle: Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> = Default::default();
        let (h2, ep2) = (handle.clone(), ep.clone());
        let spawn: Spawn = Arc::new(move || {
            let ep = ep2.clone();
            *h2.lock().unwrap() = Some(std::thread::spawn(move || {
                crate::run(ServeOpts::local(ep), "9.9.9", |tx| QueueSession::new(tx, QueueOpts { fake: true, bare: true, offline: true, handover: None, account_file: None })).unwrap();
            }));
            Ok(())
        });
        let got: Rc<RefCell<Vec<Value>>> = Default::default();
        let g = got.clone();
        let on_msg: Rc<dyn Fn(Value)> = Rc::new(move |v| g.borrow_mut().push(v));
        let p = RemotePlayer::start(ep.clone(), spawn, post, "a0000000000", on_msg);
        let has = |f: &dyn Fn(&Value) -> bool| got.borrow().iter().any(f);
        assert!(pump(&prx, &|| has(&|v| v["ev"] == "yt-state" && v["p"]["s"] == 1 && v["p"]["id"] == "a0000000000")), "started on the first id: {:?}", got.borrow());
        assert!(pump(&prx, &|| has(&|v| v["ev"] == "yt-time" && v["p"]["t"].as_f64().unwrap_or(0.0) > 0.0)), "time reports");
        p.cmd("{op:'pauseVideo'}");
        assert!(pump(&prx, &|| has(&|v| v["ev"] == "yt-state" && v["p"]["s"] == 2)), "pause reached the player");
        p.load("AD000000000");
        assert!(pump(&prx, &|| has(&|v| v["ev"] == "yt-ad" && v["p"]["ad"] == true)), "ads come through");
        // skip only once YouTube offers it (the fake offers it after 2 s)
        assert!(pump(&prx, &|| has(&|v| v["ev"] == "yt-ad" && v["p"]["skip"] == true)));
        p.skip_ad();
        assert!(pump(&prx, &|| has(&|v| v["ev"] == "tui-skip" && v["p"]["found"] == true)));
        let cookies: Rc<RefCell<Option<Result<Cookies, String>>>> = Default::default();
        let c2 = cookies.clone();
        p.cookies(Box::new(move |r| *c2.borrow_mut() = Some(r)));
        assert!(pump(&prx, &|| cookies.borrow().is_some()), "cookies answered");
        assert!(cookies.borrow().as_ref().unwrap().is_ok());
        assert!(p.delete_cookies().is_ok());
        let st = ipc::Client::connect(&ep).unwrap().call("status", json!({})).unwrap();
        assert_eq!(st["session"]["player"], "ready");
        drop(p);
        // the player is shared: one front end leaving does not take it from the others
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(ipc::Client::connect(&ep).unwrap().call("status", json!({})).unwrap()["session"]["player"], "ready");
        ipc::Client::connect(&ep).unwrap().call("shutdown", json!({})).unwrap();
        handle.lock().unwrap().take().unwrap().join().unwrap();
    }

    #[test]
    fn mirrors_a_queue_host() {
        use crate::queue_session::{QueueOpts, QueueSession};
        let ep = ipc::test_endpoint("remote-queue");
        let (ptx, prx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let ptx = std::sync::Mutex::new(ptx);
        let post: Post = Arc::new(move |f| {
            let _ = ptx.lock().unwrap().send(f);
        });
        let ep2 = ep.clone();
        let h = std::thread::spawn(move || crate::run(ServeOpts::local(ep2), "9.9.9", |tx| QueueSession::new(tx, QueueOpts { fake: true, bare: true, offline: true, handover: None, account_file: None })).unwrap());
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)));
        let raw: Rc<RefCell<Vec<Value>>> = Default::default();
        let svc: Rc<RefCell<Vec<Value>>> = Default::default();
        let (r2, s2) = (raw.clone(), svc.clone());
        // linked with no first track: only mirrors
        let p = RemotePlayer::start(ep.clone(), Arc::new(|| Err("already up".into())), post, "", Rc::new(move |v| r2.borrow_mut().push(v)));
        p.on_service(Rc::new(move |v| s2.borrow_mut().push(v)));
        assert!(pump(&prx, &|| svc.borrow().iter().any(|v| v["ev"] == "hello" && client::has_cap(&v["data"], proto::CAP_QUEUE))));
        let song = |id: &str| json!({ "videoId": id, "title": id, "duration": "3:00" });
        p.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 1 }));
        assert!(pump(&prx, &|| svc.borrow().iter().any(|v| v["ev"] == "queue" && v["data"]["idx"] == 1 && v["data"]["items"].as_array().is_some_and(|a| a.len() == 2))), "queue mirrored");
        assert!(pump(&prx, &|| svc.borrow().iter().any(|v| v["ev"] == "now" && v["data"]["want"] == "b0000000000" && v["data"]["idx"] == 1)), "now mirrored");
        assert!(pump(&prx, &|| raw.borrow().iter().any(|v| v["ev"] == "yt-time")), "raw player events still arrive");
        // the music folders: a config answer and the broadcast after a change reach the front end
        p.call("config", json!({}));
        assert!(pump(&prx, &|| svc.borrow().iter().any(|v| v["ev"] == "config" && v["data"]["local_dirs"] == json!([]))), "config answer forwarded");
        p.call("config", json!({ "local_dirs_add": "/music/a" }));
        assert!(pump(&prx, &|| svc.borrow().iter().filter(|v| v["ev"] == "config" && v["data"]["local_dirs"] == json!(["/music/a"])).count() >= 2), "answer and broadcast: {:?}", svc.borrow().iter().filter(|v| v["ev"] == "config").collect::<Vec<_>>());
        drop(p);
        ipc::Client::connect(&ep).unwrap().call("shutdown", json!({})).unwrap();
        h.join().unwrap();
    }

    #[test]
    fn falls_back_when_no_service() {
        let ep = ipc::test_endpoint("remote-none");
        let (ptx, prx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let ptx = std::sync::Mutex::new(ptx);
        let post: Post = Arc::new(move |f| {
            let _ = ptx.lock().unwrap().send(f);
        });
        let got: Rc<RefCell<Vec<Value>>> = Default::default();
        let g = got.clone();
        let _p = RemotePlayer::start(ep, Arc::new(|| Err("cannot start".into())), post, "a0000000000", Rc::new(move |v| g.borrow_mut().push(v)));
        assert!(pump(&prx, &|| got.borrow().iter().any(|v| v["ev"] == "process-failed")));
        assert!(failed());
        reset_failed();
    }
}
