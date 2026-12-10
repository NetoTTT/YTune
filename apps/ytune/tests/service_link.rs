// `ytune-lite service` hosts the queue and the player link: started like the app starts it in client mode, with
// the fake player, an isolated endpoint and a throwaway data folder.
use serde_json::json;
use std::time::Duration;
use ytune_service::{client, ipc, proto};

#[test]
fn binary_hosts_the_player_link() {
    let ep = ipc::test_endpoint("lite-service");
    let data = std::env::temp_dir().join(format!("ytune-lite-svc-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ytune-lite"))
        .arg("--service")
        .env("YTUNE_IPC", &ep)
        .env("YTUNE_FAKE_PLAYER", "1")
        .env("LOCALAPPDATA", &data)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_RUNTIME_DIR", &data)
        .spawn()
        .unwrap();
    assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(20)), "service up");
    let hello = ipc::alive(&ep).unwrap();
    assert!(client::check_version(&hello).is_ok());
    assert!(client::has_cap(&hello, proto::CAP_PLAYER));
    assert!(client::has_cap(&hello, proto::CAP_QUEUE), "client mode: the service owns the queue");
    let mut c = ipc::Client::connect(&ep).unwrap();
    c.call("player", json!({ "op": "load", "id": "a0000000000" })).unwrap();
    assert!(ipc::wait_until(|| c.call("status", json!({})).map(|s| s["session"]["player"] == "ready").unwrap_or(false), Duration::from_secs(10)));
    assert!(c.call("player", json!({ "op": "nope" })).is_err());
    // the queue: a list handed over plays, and the service moves on by itself
    let song = |id: &str| json!({ "videoId": id, "title": id, "duration": "0:01" });
    c.call("play_tracks", json!({ "tracks": [song("b0000000000"), song("c0000000000")], "i": 0 })).unwrap();
    assert_eq!(c.call("status", json!({})).unwrap()["now"]["want"], "b0000000000");
    let cfg = c.call("config", json!({ "idle_minutes": 0, "discord": false })).unwrap();
    assert_eq!(cfg["idle_minutes"], 0);
    c.call("play_index", json!({ "i": 1 })).unwrap();
    let st = c.call("status", json!({})).unwrap();
    assert_eq!(st["queue"]["idx"], 1);
    assert_eq!(st["now"]["want"], "c0000000000");
    c.call("shutdown", json!({})).unwrap();
    let t0 = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(10), "service did not stop");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&data);
}

/// Starts `ytune-lite --service` with the fake player on `ep`, data in `data`.
fn start_service(ep: &str, data: &std::path::Path) -> std::process::Child {
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_ytune-lite"))
        .arg("--service")
        .env("YTUNE_IPC", ep)
        .env("YTUNE_FAKE_PLAYER", "1")
        .env("LOCALAPPDATA", data)
        .env("XDG_DATA_HOME", data)
        .env("XDG_RUNTIME_DIR", data)
        .spawn()
        .unwrap();
    assert!(ipc::wait_until(|| ipc::alive(ep).is_some(), Duration::from_secs(20)), "service up");
    child
}

fn wait_exit(child: &mut std::process::Child) {
    let t0 = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(10), "service did not stop");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn quit_stops_the_service_only_when_nobody_else_uses_it() {
    use ytune_service::policy::QuitAction;
    let ep = ipc::test_endpoint("lite-quit");
    let data = std::env::temp_dir().join(format!("ytune-lite-quit-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let mut child = start_service(&ep, &data);
    // a subscriber of this process (the desktop's own link) is not "another client"
    let (_hello, _events) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
    let cl = ipc::Client::connect(&ep).unwrap().call("clients", json!({})).unwrap();
    assert_eq!(cl["count"], 1);
    assert_eq!(client::other_clients(&ep).unwrap(), 0);
    // seen from another process (e.g. the TUI next to the desktop) it is one
    assert_eq!(client::count_others(&cl, std::process::id() + 1), 1);
    // "keep playing after quitting": the service stays
    assert_eq!(client::quit_service(&ep, true), QuitAction::Leave);
    assert!(ipc::alive(&ep).is_some());
    // nobody else: quitting stops it
    assert_eq!(client::quit_service(&ep, false), QuitAction::StopService);
    wait_exit(&mut child);
    assert!(ipc::alive(&ep).is_none());
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn a_dead_service_is_restarted_and_resumes() {
    let ep = ipc::test_endpoint("lite-resume");
    let data = std::env::temp_dir().join(format!("ytune-lite-resume-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let song = |id: &str| json!({ "videoId": id, "title": id, "duration": "3:00" });
    let tracks = vec![song("a0000000000"), song("b0000000000")];
    let mut child = start_service(&ep, &data);
    let mut c = ipc::Client::connect(&ep).unwrap();
    c.call("play_tracks", json!({ "tracks": tracks, "i": 1 })).unwrap();
    c.call("seek", json!({ "t": 42 })).unwrap();
    // the front end's mirror: what it would hold when the service dies
    let st = c.call("status", json!({})).unwrap();
    let (idx, t) = (st["queue"]["idx"].as_u64().map(|i| i as usize), st["time"]["t"].as_f64().unwrap());
    assert_eq!(idx, Some(1));
    // the service dies (not a clean shutdown)
    child.kill().unwrap();
    wait_exit(&mut child);
    assert!(ipc::wait_until(|| ipc::alive(&ep).is_none(), Duration::from_secs(5)));
    // the front end starts it again and hands the queue back where it was
    let mut child = start_service(&ep, &data);
    let mut c = ipc::Client::connect(&ep).unwrap();
    assert_eq!(c.call("status", json!({})).unwrap()["now"]["want"], "", "a fresh service is empty");
    for (cmd, args) in client::resume_plan(&tracks, idx, false, t) {
        c.call(cmd, args).unwrap();
    }
    let st = c.call("status", json!({})).unwrap();
    assert_eq!(st["now"]["want"], "b0000000000");
    assert_eq!(st["queue"]["idx"], 1);
    assert_eq!(st["queue"]["items"].as_array().unwrap().len(), 2);
    assert!(st["time"]["t"].as_f64().unwrap() >= 40.0, "resumed near the old position");
    c.call("shutdown", json!({})).unwrap();
    wait_exit(&mut child);
    let _ = std::fs::remove_dir_all(&data);
}

/// The TUI binary next to this one (built by `cargo build -p ytune-tui` into the same target).
fn tui_binary() -> Option<std::path::PathBuf> {
    let lite = std::path::PathBuf::from(env!("CARGO_BIN_EXE_ytune-lite"));
    let p = lite.with_file_name(format!("ytune-tui{}", std::env::consts::EXE_SUFFIX));
    if p.exists() {
        Some(p)
    } else {
        eprintln!("skipped: {} not built (cargo build -p ytune-tui)", p.display());
        None
    }
}

fn isolated(cmd: &mut std::process::Command, ep: &str, data: &std::path::Path) {
    cmd.env("YTUNE_IPC", ep).env("YTUNE_FAKE_PLAYER", "1").env("LOCALAPPDATA", data).env("XDG_DATA_HOME", data).env("XDG_RUNTIME_DIR", data);
}

#[test]
fn desktop_uses_the_service_the_tui_started() {
    let Some(tui) = tui_binary() else { return };
    let ep = ipc::test_endpoint("one-svc-tui");
    let data = std::env::temp_dir().join(format!("ytune-one-svc-tui-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    // `ytune service`, as `ytune on` starts it
    let mut c = std::process::Command::new(&tui);
    c.arg("service");
    isolated(&mut c, &ep, &data);
    let mut child = c.spawn().unwrap();
    assert!(ipc::wait_until(|| ipc::alive(&ep).is_some(), Duration::from_secs(20)), "service up");
    let pid = ipc::alive(&ep).unwrap()["pid"].clone();
    // the desktop links up with it: never a spawn, never a second player
    let hello = ytune_service::remote::ensure_service(&ep, &|| panic!("the desktop must not start a second service")).unwrap();
    assert!(client::has_cap(&hello, proto::CAP_PLAYER) && client::has_cap(&hello, proto::CAP_QUEUE));
    // `ytune-lite service` started anyway (e.g. by a racing desktop) gives way at once
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_ytune-lite"));
    c.arg("--service");
    isolated(&mut c, &ep, &data);
    let st = c.status().unwrap();
    assert!(st.success(), "a second service exits quietly");
    assert_eq!(ipc::alive(&ep).unwrap()["pid"], pid, "still the one the TUI started");
    // two clients at once (desktop link + TUI) see the same queue and state
    let (_h1, mut ev1) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
    let (_h2, mut ev2) = ipc::Client::connect(&ep).unwrap().subscribe().unwrap();
    let song = |id: &str| json!({ "videoId": id, "title": id, "duration": "3:00" });
    let mut cmd = ipc::Client::connect(&ep).unwrap();
    cmd.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 1 })).unwrap();
    for ev in [&mut ev1, &mut ev2] {
        let mut line = String::new();
        let t0 = std::time::Instant::now();
        let mut seen = false;
        while !seen && t0.elapsed() < Duration::from_secs(10) {
            line.clear();
            use std::io::BufRead;
            if ev.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let v: serde_json::Value = serde_json::from_str(&line).unwrap();
            seen = v["ev"] == "now" && v["data"]["want"] == "b0000000000" && v["data"]["idx"] == 1;
        }
        assert!(seen, "every client mirrors the same track");
    }
    assert_eq!(cmd.call("clients", json!({})).unwrap()["count"], 2);
    cmd.call("shutdown", json!({})).unwrap();
    wait_exit(&mut child);
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn tui_uses_the_service_the_desktop_started() {
    let Some(tui) = tui_binary() else { return };
    let ep = ipc::test_endpoint("one-svc-lite");
    let data = std::env::temp_dir().join(format!("ytune-one-svc-lite-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let mut child = start_service(&ep, &data);
    let pid = ipc::alive(&ep).unwrap()["pid"].clone();
    // the TUI's needs are met by the desktop's service
    let hello = client::ensure_service(&ep, &|| panic!("the TUI must not start a second service"), &[proto::CAP_QUEUE, proto::CAP_LISTS]).unwrap();
    assert_eq!(hello["pid"], pid);
    let tui_cmd = |args: &[&str]| {
        let mut c = std::process::Command::new(&tui);
        c.args(args);
        isolated(&mut c, &ep, &data);
        c.output().unwrap()
    };
    // `ytune on`: already running, no second service
    let out = tui_cmd(&["on"]);
    assert!(out.status.success());
    assert_eq!(ipc::alive(&ep).unwrap()["pid"], pid);
    // the TUI's quick commands drive the desktop's service: lists built by the service
    let song = json!({ "videoId": "r0000000000", "title": "Radio seed", "duration": "3:00" });
    ipc::Client::connect(&ep).unwrap().call("radio", json!({ "song": song })).unwrap();
    let out = tui_cmd(&["status", "--json"]);
    assert!(out.status.success());
    let st: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(st["now"]["want"], "r0000000000");
    assert_eq!(st["now"]["title"], "Radio seed");
    assert!(tui_cmd(&["pause"]).status.success());
    // `ytune off` stops the shared service
    assert!(tui_cmd(&["off"]).status.success());
    wait_exit(&mut child);
    let _ = std::fs::remove_dir_all(&data);
}

/// An update restarts the service: the next one goes on with the same queue, track, second and
/// play state, and a linked front end is back on it by itself; replacing an older service (caps
/// missing) goes through the same hand-over.
#[test]
fn restart_hands_the_playback_over() {
    let ep = ipc::test_endpoint("lite-handover");
    let data = std::env::temp_dir().join(format!("ytune-lite-handover-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let mut a = start_service(&ep, &data);
    let (etx, erx) = std::sync::mpsc::channel::<serde_json::Value>();
    let etx = std::sync::Mutex::new(etx);
    client::subscribe_auto(&ep, &[proto::CAP_QUEUE], None, Box::new(move |v| etx.lock().unwrap().send(v).is_ok())).unwrap();
    let next = |f: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        let t0 = std::time::Instant::now();
        while t0.elapsed() < Duration::from_secs(20) {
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
    c.call("play_tracks", json!({ "tracks": [song("a0000000000"), song("b0000000000"), song("c0000000000")], "i": 1 })).unwrap();
    c.call("shuffle", json!({ "on": false })).unwrap();
    assert!(ipc::wait_until(|| c.call("status", json!({})).unwrap()["time"]["playing"] == true, Duration::from_secs(10)));
    c.call("seek", json!({ "t": 50 })).unwrap();
    assert!(ipc::wait_until(|| c.call("status", json!({})).unwrap()["time"]["t"].as_f64().unwrap_or(0.0) >= 50.0, Duration::from_secs(10)));
    c.call("restart", json!({})).unwrap();
    drop(c);
    assert_eq!(next(&|v| v["ev"] == "gone")["data"]["restarting"], true);
    // the old process (and its player) is gone before the next one starts: never two players
    wait_exit(&mut a);
    let mut b = start_service(&ep, &data);
    next(&|v| v["ev"] == "hello");
    let st = next(&|v| v["ev"] == "state");
    assert_eq!(st["data"]["now"]["want"], "b0000000000");
    assert_eq!(st["data"]["queue"]["idx"], 1);
    assert_eq!(st["data"]["queue"]["items"].as_array().unwrap().len(), 3);
    next(&|v| v["ev"] == "time" && v["data"]["playing"] == true && v["data"]["t"].as_f64().unwrap_or(0.0) >= 50.0);
    // a front end that needs a cap this service lacks replaces it, through the same hand-over
    let (ep2, data2) = (ep.clone(), data.clone());
    /// kills the service it holds if the test panics, so no orphan keeps cargo's output pipe open
    #[derive(Default)]
    struct Reap(std::sync::Mutex<Option<std::process::Child>>);
    impl Drop for Reap {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.lock().map(|mut g| g.take()).unwrap_or(None) {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    let spawned = Reap::default();
    let spawn = || -> Result<(), String> {
        *spawned.0.lock().unwrap() = Some(std::process::Command::new(env!("CARGO_BIN_EXE_ytune-lite"))
            .arg("--service")
            .env("YTUNE_IPC", &ep2)
            .env("YTUNE_FAKE_PLAYER", "1")
            .env("LOCALAPPDATA", &data2)
            .env("XDG_DATA_HOME", &data2)
            .env("XDG_RUNTIME_DIR", &data2)
            .spawn()
            .map_err(|e| e.to_string())?);
        Ok(())
    };
    assert!(client::ensure_service(&ep, &spawn, &["not-a-cap"]).is_err(), "the new one lacks it too");
    wait_exit(&mut b);
    // the replacement may still be binding the endpoint: wait for it instead of failing at once
    let mut conn = None;
    assert!(ipc::wait_until(|| { conn = ipc::Client::connect(&ep).ok(); conn.is_some() }, Duration::from_secs(10)), "the replacement service never came up");
    let st = conn.unwrap().call("status", json!({})).unwrap();
    assert_eq!(st["now"]["want"], "b0000000000");
    assert_eq!(st["session"]["restored"], true);
    ipc::Client::connect(&ep).unwrap().call("shutdown", json!({})).unwrap();
    let mut d = spawned.0.lock().unwrap().take().unwrap();
    wait_exit(&mut d);
    let _ = std::fs::remove_dir_all(&data);
}
