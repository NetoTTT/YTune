// A front end as a client of the service: one ordered command connection and one event stream, both
// handed to the front end's sink (`ev` JSON values; returning false stops the thread).
use crate::ipc;
use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

/// Where events go; false when the front end is gone.
pub type Sink = Box<dyn Fn(Value) -> bool + Send>;

/// Commands go out in order on a worker thread; answers that matter come back as events.
pub struct Link {
    tx: Sender<Value>,
}

/// Commands answered after network work (see `Link::start`).
pub const SLOW: [&str; 2] = ["save_queue_options", "save_queue"];

impl Link {
    pub fn start(ep: String, app: Sink) -> Link {
        let (tx, rx) = mpsc::channel::<Value>();
        let app = std::sync::Arc::new(std::sync::Mutex::new(app));
        std::thread::Builder::new()
            .name("ytune-link".into())
            .spawn(move || {
                let mut conn: Option<ipc::Client> = None;
                for v in rx {
                    let cmd = v["cmd"].as_str().unwrap_or("").to_string();
                    // answered only once YouTube answers: on their own connection, so the commands
                    // after them do not wait; the answer comes back as an event named after the command
                    if SLOW.contains(&cmd.as_str()) {
                        let (ep, app) = (ep.clone(), app.clone());
                        std::thread::spawn(move || {
                            let r = ipc::Client::connect(&ep).and_then(|mut c| c.call_raw(&cmd, v["args"].clone()));
                            let send = app.lock().unwrap();
                            let _ = (*send)(match r {
                                Ok(Ok(d)) => json!({ "ev": cmd, "data": d }),
                                Ok(Err(e)) => json!({ "ev": "error", "data": { "text": e, "cmd": cmd, "args": v["args"] } }),
                                Err(_) => json!({ "ev": "error", "data": { "text": ytune_core::i18n::tr("O serviço do YTune não respondeu"), "cmd": cmd } }),
                            });
                        });
                        continue;
                    }
                    let mut r = None;
                    // one reconnect: the service may have been restarted
                    for _ in 0..2 {
                        if conn.is_none() {
                            conn = ipc::Client::connect(&ep).ok();
                        }
                        let Some(c) = conn.as_mut() else { break };
                        match c.call_raw(&cmd, v["args"].clone()) {
                            Ok(x) => {
                                r = Some(x);
                                break;
                            }
                            Err(_) => conn = None,
                        }
                    }
                    let ev = match r {
                        Some(Ok(d)) if cmd == "get_cookies" => json!({ "ev": "cookies", "data": d }),
                        // the settings as the service has them (the music folders every front end shares)
                        Some(Ok(d)) if cmd == "config" => json!({ "ev": "config", "data": d }),
                        Some(Ok(_)) => continue,
                        // the refused command comes along (e.g. `room_pick_needed`: the front end asks the host)
                        Some(Err(e)) => json!({ "ev": "error", "data": { "text": e, "cmd": cmd, "args": v["args"] } }),
                        // the event stream reports the service going away (and coming back)
                        None => json!({ "ev": "error", "data": { "text": ytune_core::i18n::tr("O serviço do YTune não respondeu") } }),
                    };
                    if !(*app.lock().unwrap())(ev) {
                        return;
                    }
                }
            })
            .expect("link thread");
        Link { tx }
    }

    pub fn send(&self, v: Value) {
        let _ = self.tx.send(v);
    }
}

/// Subscribes and forwards every event; `gone` when the service stops.
pub fn subscribe(ep: &str, app: Sink) -> Result<Value, String> {
    let (hello, mut r) = ipc::Client::connect(ep)?.subscribe()?;
    check_version(&hello)?;
    std::thread::Builder::new()
        .name("ytune-events".into())
        .spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match r.read_line(&mut line) {
                    Ok(n) if n > 0 => {
                        if let Ok(v) = serde_json::from_str::<Value>(&line) {
                            if !app(v) {
                                return;
                            }
                        }
                    }
                    _ => {
                        app(json!({ "ev": "gone" }));
                        return;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(hello)
}

/// How often a front end whose service went away looks for it again.
pub const RECONNECT_EVERY: Duration = Duration::from_millis(500);

/// After a `restarting` notice, how long the next service may take before the front end starts
/// one itself (it then resumes the hand-over the old one saved). Short: after `ytune off --save` or
/// an update nobody else starts one, and starting is race-free (only one process binds the
/// endpoint, the others exit with `AlreadyRunning` and link up with the winner).
pub const RESTART_WAIT: Duration = Duration::from_millis(2500);

/// Like `subscribe`, but the stream outlives the service: when it goes away the sink gets `gone`
/// (`data.restarting`: it announced a hand-over), then the front end is linked again as soon as a
/// service answers (a new `hello` event, then its `state`), with no command or track needed. While
/// waiting the sink gets `reconnecting` every few seconds (returning false ends the thread). After a
/// restart notice, if no service is back within `RESTART_WAIT`, `spawn` starts one.
pub fn subscribe_auto(ep: &str, caps: &'static [&'static str], spawn: Option<Box<dyn Fn() -> Result<(), String> + Send>>, app: Sink) -> Result<Value, String> {
    let (hello, r) = ipc::Client::connect(ep)?.subscribe()?;
    check_version(&hello)?;
    let ep = ep.to_string();
    std::thread::Builder::new()
        .name("ytune-events".into())
        .spawn(move || {
            let mut r = r;
            loop {
                let restarting = match pump_events(&mut r, &app) {
                    Some(x) => x,
                    None => return,
                };
                if !app(json!({ "ev": "gone", "data": { "restarting": restarting } })) {
                    return;
                }
                let since = std::time::Instant::now();
                let mut last_note = since;
                let mut spawned = false;
                r = loop {
                    std::thread::sleep(RECONNECT_EVERY);
                    if let Some(h) = ipc::alive(&ep).filter(|h| check_hello(h, caps).is_ok()) {
                        if let Ok((_, r)) = ipc::Client::connect(&ep).and_then(|c| c.subscribe()) {
                            if !app(json!({ "ev": "hello", "data": h })) {
                                return;
                            }
                            break r;
                        }
                    }
                    if restarting && !spawned && since.elapsed() >= RESTART_WAIT {
                        spawned = true;
                        if let Some(s) = &spawn {
                            let _ = ensure_service(&ep, &**s, caps);
                        }
                    }
                    if last_note.elapsed() >= Duration::from_secs(2) {
                        last_note = std::time::Instant::now();
                        if !app(json!({ "ev": "reconnecting" })) {
                            return;
                        }
                    }
                };
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(hello)
}

/// Forwards one subscription's events until it ends: Some(whether a `restarting` notice came),
/// None when the front end is gone.
fn pump_events(r: &mut impl BufRead, app: &Sink) -> Option<bool> {
    let mut restarting = false;
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(n) if n > 0 => {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    restarting |= v["ev"] == "restarting";
                    if !app(v) {
                        return None;
                    }
                }
            }
            _ => return Some(restarting),
        }
    }
}

/// The oldest service protocol this client still talks to: newer services only add (commands,
/// caps, fields), so anything at or above it works; optional features are checked with `has_cap`.
pub const MIN_PROTO: u32 = 2;

/// Whether the service's hello lists the optional feature `cap` (services before 3 list none).
pub fn has_cap(hello: &Value, cap: &str) -> bool {
    hello["caps"].as_array().is_some_and(|a| a.iter().any(|c| c == cap))
}

pub fn check_version(hello: &Value) -> Result<(), String> {
    match hello["proto"].as_u64() {
        Some(v) if v >= MIN_PROTO as u64 => Ok(()),
        v => Err(ytune_core::i18n::trf("Versão do serviço incompatível ({}): rode ytune off e tente de novo", &[&v.map(|v| v.to_string()).unwrap_or("?".into())])),
    }
}

/// The hello's version and the caps this front end cannot do without.
pub fn check_hello(hello: &Value, caps: &[&str]) -> Result<(), String> {
    check_version(hello)?;
    match caps.iter().find(|c| !has_cap(hello, c)) {
        Some(c) => Err(format!("the running service lacks '{c}'")),
        None => Ok(()),
    }
}

/// Links up with the service at `ep`: starts it with `spawn` when none answers. A running service
/// too old for this front end (version or `caps` missing, e.g. one left by a previous release) is
/// stopped and started again, so there is always exactly one service (and one player). Blocking.
pub fn ensure_service(ep: &str, spawn: &dyn Fn() -> Result<(), String>, caps: &[&str]) -> Result<Value, String> {
    let start = || -> Result<Value, String> {
        let r = spawn();
        ytune_core::diag::ev!("svc-spawn", { "reason": "none-running", "ok": r.is_ok(), "err": r.as_ref().err(), "client_version": crate::proto::hello_caps(&[])["version"], "flavor": ytune_core::diag::FLAVOR, "ytune_ipc": std::env::var_os("YTUNE_IPC").is_some() });
        r?;
        if !ipc::wait_until(|| ipc::alive(ep).is_some(), Duration::from_secs(15)) {
            return Err("service did not start".into());
        }
        ipc::alive(ep).ok_or_else(|| "service did not start".to_string())
    };
    let hello = match ipc::alive(ep) {
        Some(h) => h,
        None => start()?,
    };
    let ok = check_hello(&hello, caps);
    ytune_core::diag::ev!("svc-spawn", { "reason": "link", "service_version": hello["version"], "service_proto": hello["proto"], "service_pid": hello["pid"], "client_version": crate::proto::hello_caps(&[])["version"], "compatible": ok.is_ok() });
    if ok.is_ok() {
        return Ok(hello);
    }
    ytune_core::log::log("service", json!({ "replace": hello }));
    // its playback goes on in the new one (a service that does not know `save` just stops); the
    // new one starts only once the old process is gone: its player still holds the web profile
    stop_and_wait(ep, &hello)?;
    let hello = start()?;
    check_hello(&hello, caps)?;
    Ok(hello)
}

/// Before an installer replaces the binaries: asks the service at `ep` (it may run from the very
/// executable being replaced) to save its playback state and stop, then waits until it is gone.
/// The next start (the relaunched app) resumes from the saved state. Ok(true): a service was
/// stopped; Ok(false): none was running. Blocking (up to ~10 s).
pub fn stop_for_update(ep: &str) -> Result<bool, String> {
    let Some(hello) = ipc::alive(ep) else { return Ok(false) };
    ytune_core::log::log("service", json!({ "stop_for_update": true }));
    stop_and_wait(ep, &hello)?;
    Ok(true)
}

/// Asks the service that answered `hello` to save and stop, then waits until its process is gone
/// (the endpoint closes first; the player teardown still holds the executable and the web profile).
fn stop_and_wait(ep: &str, hello: &Value) -> Result<(), String> {
    let pid = hello["pid"].as_u64().map(|p| p as u32).filter(|&p| p != std::process::id());
    if let Ok(mut c) = ipc::Client::connect(ep) {
        let _ = c.call("shutdown", json!({ "save": true }));
    }
    if !ipc::wait_until(|| ipc::alive(ep).is_none(), Duration::from_secs(10)) {
        return Err("the running service did not stop".into());
    }
    // the endpoint closes before the process exits (player teardown): the installer must find the
    // executable free, so wait for the process itself
    match pid {
        Some(p) => {
            if !ipc::wait_until(|| !process_running(p), Duration::from_secs(15)) {
                return Err("the running service did not exit".into());
            }
        }
        None => std::thread::sleep(Duration::from_millis(1500)),
    }
    Ok(())
}

/// Is process `pid` still running?
fn process_running(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .creation_flags(0x0800_0000)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
}

/// How many subscribers of other processes the service at `ep` has (built-in `clients` command).
pub fn other_clients(ep: &str) -> Result<usize, String> {
    let v = ipc::Client::connect(ep)?.call("clients", json!({}))?;
    Ok(count_others(&v, std::process::id()))
}

/// The `clients` answer minus the subscriptions of process `me` (a subscriber that sent no pid
/// counts as another client).
pub fn count_others(v: &Value, me: u32) -> usize {
    v["clients"].as_array().map(|a| a.iter().filter(|c| c["pid"].as_u64() != Some(me as u64)).count()).unwrap_or(0)
}

/// The quit decision of a front end in client mode, carried out: asks who else is connected and
/// stops the service when nobody is (see `policy::quit_action`). Blocking (local IPC, short).
pub fn quit_service(ep: &str, keep_playing: bool) -> crate::policy::QuitAction {
    use crate::policy::{quit_action, QuitAction};
    let others = if keep_playing { None } else { other_clients(ep).ok() };
    let a = quit_action(keep_playing, others);
    if a == QuitAction::StopService {
        if let Ok(mut c) = ipc::Client::connect(ep) {
            let _ = c.call("shutdown", json!({}));
        }
    }
    a
}

/// A service that died and was started again comes back empty: the commands that hand it the
/// front end's queue again and resume the track where it was (`tracks`, playing index, shuffle
/// mode, seconds).
pub fn resume_plan(tracks: &[Value], idx: Option<usize>, shuffle: bool, t: f64) -> Vec<(&'static str, Value)> {
    let mut out: Vec<(&'static str, Value)> = vec![];
    if tracks.is_empty() {
        return out;
    }
    out.push(("queue_set", json!({ "tracks": tracks, "idx": idx, "shuffle": shuffle, "new": true })));
    if let Some(i) = idx.filter(|i| *i < tracks.len()) {
        out.push(("play_index", json!({ "i": i })));
        if t >= 2.0 {
            out.push(("seek", json!({ "t": t.floor() })));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto;

    #[test]
    fn restart_wait_is_short() {
        // after `ytune off --save` the desktop must start the next service within ~3 s
        assert!(RESTART_WAIT + RECONNECT_EVERY <= Duration::from_secs(3));
    }

    #[test]
    fn accepts_minimum_and_newer() {
        assert!(check_version(&json!({ "proto": MIN_PROTO })).is_ok());
        assert!(check_version(&json!({ "proto": proto::PROTO_VERSION })).is_ok());
        assert!(check_version(&json!({ "proto": proto::PROTO_VERSION + 5 })).is_ok(), "newer services only add");
        assert!(check_version(&json!({ "proto": 1 })).is_err());
        assert!(check_version(&json!({})).is_err());
        assert!(has_cap(&proto::hello(), "config"));
        assert!(has_cap(&proto::hello(), "hibernate"));
        assert!(!has_cap(&json!({ "proto": 2 }), "config"));
        // one session for every binary: every client finds what it needs
        assert!(check_hello(&proto::hello(), &[proto::CAP_PLAYER, proto::CAP_QUEUE, proto::CAP_LISTS]).is_ok());
        assert!(check_hello(&json!({ "proto": 3, "caps": ["config"] }), &[proto::CAP_LISTS]).is_err(), "an older service lacks it");
    }

    #[test]
    fn counts_other_processes() {
        let v = json!({ "count": 3, "clients": [{ "pid": 7 }, { "pid": 7 }, { "pid": 9, "client": "tui" }] });
        assert_eq!(count_others(&v, 7), 1, "own subscriptions do not count");
        assert_eq!(count_others(&v, 9), 2);
        assert_eq!(count_others(&json!({ "clients": [{ "pid": null }] }), 7), 1, "no pid: someone else");
        assert_eq!(count_others(&json!({}), 7), 0);
    }

    #[test]
    fn resume_plan_hands_the_queue_back() {
        let tr = vec![json!({ "videoId": "a" }), json!({ "videoId": "b" })];
        let p = resume_plan(&tr, Some(1), false, 42.7);
        assert_eq!(p.iter().map(|(c, _)| *c).collect::<Vec<_>>(), ["queue_set", "play_index", "seek"]);
        assert_eq!(p[1].1["i"], 1);
        assert_eq!(p[2].1["t"], 42.0);
        assert_eq!(resume_plan(&tr, Some(0), false, 1.0).len(), 2, "near the start: no seek");
        assert_eq!(resume_plan(&tr, None, true, 30.0).len(), 1, "nothing playing: only the list");
        assert!(resume_plan(&[], Some(0), false, 30.0).is_empty());
    }

    /// A fake-player service on `ep` that hands over through `file`.
    fn start_service(ep: &str, file: &std::path::Path) -> std::thread::JoinHandle<()> {
        use crate::queue_session::{QueueOpts, QueueSession};
        let (ep, file) = (ep.to_string(), file.to_path_buf());
        let h = std::thread::spawn(move || {
            crate::run(crate::ServeOpts::local(ep), "9.9.9", |tx| {
                let mut s = QueueSession::new(tx, QueueOpts { fake: true, bare: true, offline: true, handover: Some(file), account_file: None });
                s.restore_saved();
                s
            })
            .unwrap()
        });
        h
    }

    #[test]
    fn restart_hands_over_and_clients_come_back() {
        let ep = ipc::test_endpoint("handover");
        let dir = std::env::temp_dir().join(format!("ytune-handover-svc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(crate::queue_session::HANDOVER_FILE);
        let _ = std::fs::remove_file(&file);
        let a = start_service(&ep, &file);
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)));
        let (etx, erx) = mpsc::channel::<Value>();
        let etx = std::sync::Mutex::new(etx);
        subscribe_auto(&ep, &[proto::CAP_QUEUE], None, Box::new(move |v| etx.lock().unwrap().send(v).is_ok())).unwrap();
        let next = |f: &dyn Fn(&Value) -> bool| -> Value {
            let t0 = std::time::Instant::now();
            while t0.elapsed() < Duration::from_secs(15) {
                if let Ok(v) = erx.recv_timeout(Duration::from_millis(100)) {
                    if f(&v) {
                        return v;
                    }
                }
            }
            panic!("event not seen");
        };
        let song = |id: &str| json!({ "videoId": id, "title": id, "duration": "3:00" });
        let mut c = ipc::Client::connect(&ep).unwrap();
        c.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 1 })).unwrap();
        c.call("vol", json!({ "v": 30 })).unwrap();
        assert!(ipc::wait_until(|| c.call("status", json!({})).unwrap()["time"]["playing"] == true, Duration::from_secs(5)));
        c.call("seek", json!({ "t": 60 })).unwrap();
        assert!(ipc::wait_until(|| c.call("status", json!({})).unwrap()["time"]["t"].as_f64().unwrap_or(0.0) >= 60.0, Duration::from_secs(5)));
        // an updater restarts it: state saved, clients told, the old service (and its player) ends
        c.call("restart", json!({})).unwrap();
        drop(c);
        next(&|v| v["ev"] == "restarting");
        assert_eq!(next(&|v| v["ev"] == "gone")["data"]["restarting"], true);
        a.join().unwrap();
        assert!(file.exists(), "state written");
        let b = start_service(&ep, &file);
        // the client is back on its own, on the same track, without any command
        next(&|v| v["ev"] == "hello");
        let st = next(&|v| v["ev"] == "state");
        assert_eq!(st["data"]["now"]["want"], "b0000000000");
        assert_eq!(st["data"]["queue"]["idx"], 1);
        assert_eq!(st["data"]["now"]["volume"], 30);
        assert_eq!(st["data"]["session"]["restored"], true);
        assert!(!file.exists(), "read once");
        next(&|v| v["ev"] == "time" && v["data"]["playing"] == true && v["data"]["t"].as_f64().unwrap_or(0.0) >= 60.0);
        // paused, then replaced as an older service would be: comes back paused at the same point
        let mut c = ipc::Client::connect(&ep).unwrap();
        c.call("pause", json!({})).unwrap();
        assert!(ipc::wait_until(|| c.call("status", json!({})).unwrap()["time"]["playing"] == false, Duration::from_secs(5)));
        c.call("shutdown", json!({ "save": true })).unwrap();
        drop(c);
        assert_eq!(next(&|v| v["ev"] == "gone")["data"]["restarting"], true);
        b.join().unwrap();
        let d = start_service(&ep, &file);
        let st = next(&|v| v["ev"] == "state");
        assert_eq!(st["data"]["now"]["want"], "b0000000000");
        assert_eq!(st["data"]["time"]["playing"], false);
        assert!(st["data"]["time"]["t"].as_f64().unwrap() >= 60.0);
        assert_eq!(st["data"]["session"]["player"], "hibernating", "no player until play");
        // a plain shutdown saves nothing
        ipc::Client::connect(&ep).unwrap().call("shutdown", json!({})).unwrap();
        assert_eq!(next(&|v| v["ev"] == "gone")["data"]["restarting"], false);
        d.join().unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_stops_the_service_and_the_next_one_resumes() {
        let ep = ipc::test_endpoint("update");
        let dir = std::env::temp_dir().join(format!("ytune-update-svc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(crate::queue_session::HANDOVER_FILE);
        let _ = std::fs::remove_file(&file);
        assert_eq!(stop_for_update(&ep), Ok(false), "nothing running: nothing to stop");
        let a = start_service(&ep, &file);
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)));
        let song = |id: &str| json!({ "videoId": id, "title": id, "duration": "3:00" });
        let mut c = ipc::Client::connect(&ep).unwrap();
        c.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 1 })).unwrap();
        assert!(ipc::wait_until(|| c.call("status", json!({})).unwrap()["time"]["playing"] == true, Duration::from_secs(5)));
        drop(c);
        // the updater, before running the installer
        assert_eq!(stop_for_update(&ep), Ok(true));
        assert!(ipc::alive(&ep).is_none(), "gone before the installer starts");
        a.join().unwrap();
        assert!(file.exists(), "state saved for the relaunched app");
        // the relaunched app starts the service, which goes on from there
        let b = start_service(&ep, &file);
        assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(5)));
        let st = ipc::Client::connect(&ep).unwrap().call("status", json!({})).unwrap();
        assert_eq!(st["now"]["want"], "b0000000000");
        assert_eq!(st["session"]["restored"], true);
        ipc::Client::connect(&ep).unwrap().call("shutdown", json!({})).unwrap();
        b.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
