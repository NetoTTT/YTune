// Scrobbling to ListenBrainz. The apps own a `Scrobbler`: they report track loads and
// progress ticks; a pure `Tracker` decides "now playing" / "scrobble", and a worker thread
// ("ytune-scrobble") does all network and disk work, with a persistent retry queue.
// Credentials and the queue live in the shared data folder, so both apps share the login.
pub mod creds;
pub mod http;
pub mod listenbrainz;
pub mod queue;
pub mod tracker;

use crate::log::log;
use creds::{Creds, LbCred};
use http::Http;
use listenbrainz::LbError;
use queue::{Pending, Queue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
pub use tracker::{threshold, Tracker, TrackerEv};

const LB_BATCH: usize = 100;
const FLUSH_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    /// Primary artist.
    pub artist: String,
    /// "" = unknown.
    pub album: String,
    /// Seconds; 0 = unknown (filled from progress ticks).
    pub duration: f64,
    /// MusicBrainz recording id from a local song's tags ("" = none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mbid: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listen {
    pub track: Track,
    /// Unix seconds when the track started.
    pub started_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    ListenBrainz,
}

/// Error codes surfaced to the UI (the apps translate them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrCode {
    /// Network / service down.
    Network,
    /// Token or session rejected (login again).
    Auth,
    Other,
}

/// Worker -> app notifications (called on the worker thread; marshal to the UI thread).
#[derive(Clone, Debug, PartialEq)]
pub enum AuthEvent {
    LbConnected(String),
    Failed(Service, ErrCode),
    /// Session dropped (by the user, or rejected by the service).
    Disconnected(Service),
    /// Status changed (pending count, last error...): re-read `Scrobbler::status()`.
    Status,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub enabled: bool,
    pub lb_user: Option<String>,
    pub pending: usize,
    pub last_error: Option<(Service, ErrCode)>,
}

enum Cmd {
    Enable(bool),
    NowPlaying(Track),
    Scrobble(Listen),
    LbConnect(String),
    LbDisconnect,
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// App-side handle. Cheap calls only: everything slow happens on the worker.
pub struct Scrobbler {
    tx: Sender<Cmd>,
    tracker: Tracker,
    status: Arc<Mutex<Status>>,
}

impl Scrobbler {
    /// Spawns the worker. `on_event` runs on the worker thread.
    pub fn start(enabled: bool, on_event: impl Fn(AuthEvent) + Send + 'static) -> Scrobbler {
        let dir = crate::paths::data_dir();
        Self::start_with(enabled, Box::new(http::agent()), dir, Box::new(on_event))
    }

    fn start_with(enabled: bool, h: Box<dyn Http + Send>, dir: PathBuf, ev: Box<dyn Fn(AuthEvent) + Send>) -> Scrobbler {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(Status { enabled, ..Status::default() }));
        let st = status.clone();
        let _ = std::thread::Builder::new().name("ytune-scrobble".into()).spawn(move || {
            let mut e = Engine::new(h, dir, st, ev);
            e.enabled = enabled;
            e.run(rx);
        });
        Scrobbler { tx, tracker: Tracker::new(), status }
    }

    pub fn set_enabled(&self, on: bool) {
        let _ = self.tx.send(Cmd::Enable(on));
    }
    /// A track was loaded (also the same track again: a replay scrobbles again).
    pub fn track_start(&mut self, t: Track) {
        self.tracker.start(t, now_unix());
    }
    /// Playback stopped / nothing loaded.
    pub fn track_stop(&mut self) {
        self.tracker.stop();
    }
    /// Every progress report: position, duration (0 = unknown), playing, ad showing.
    pub fn tick(&mut self, t: f64, dur: f64, playing: bool, ad: bool) {
        for ev in self.tracker.tick(t, dur, playing, ad, Instant::now()) {
            let _ = self.tx.send(match ev {
                TrackerEv::NowPlaying(t) => Cmd::NowPlaying(t),
                TrackerEv::Scrobble(l) => Cmd::Scrobble(l),
            });
        }
    }
    /// For apps that run their own `Tracker` (testable state): hands one of its events to the worker.
    pub fn send(&self, ev: TrackerEv) {
        let _ = self.tx.send(match ev {
            TrackerEv::NowPlaying(t) => Cmd::NowPlaying(t),
            TrackerEv::Scrobble(l) => Cmd::Scrobble(l),
        });
    }
    /// Validates and stores a ListenBrainz user token: expect `LbConnected` or `Failed`.
    pub fn lb_connect(&self, token: String) {
        let _ = self.tx.send(Cmd::LbConnect(token.trim().to_string()));
    }
    pub fn lb_disconnect(&self) {
        let _ = self.tx.send(Cmd::LbDisconnect);
    }
    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

struct Engine {
    h: Box<dyn Http + Send>,
    creds_path: PathBuf,
    creds: Creds,
    queue: Queue,
    enabled: bool,
    status: Arc<Mutex<Status>>,
    ev: Box<dyn Fn(AuthEvent) + Send>,
}

impl Engine {
    fn new(h: Box<dyn Http + Send>, dir: PathBuf, status: Arc<Mutex<Status>>, ev: Box<dyn Fn(AuthEvent) + Send>) -> Engine {
        let creds_path = dir.join("scrobble.json");
        let creds = Creds::load(&creds_path);
        let queue = Queue::load(dir.join("scrobble-queue.json"));
        let mut e = Engine { h, creds_path, creds, queue, enabled: true, status, ev };
        e.publish();
        e
    }

    fn lb(&self) -> Option<String> {
        self.creds.listenbrainz.as_ref().map(|c| c.token.clone())
    }

    fn publish(&mut self) {
        if let Ok(mut s) = self.status.lock() {
            s.enabled = self.enabled;
            s.lb_user = self.creds.listenbrainz.as_ref().map(|c| c.user.clone());
            s.pending = self.queue.items.len();
        }
    }

    fn error(&mut self, svc: Service, code: ErrCode) {
        if let Ok(mut s) = self.status.lock() {
            s.last_error = Some((svc, code));
        }
    }
    fn clear_error(&mut self) {
        if let Ok(mut s) = self.status.lock() {
            s.last_error = None;
        }
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        let mut next_flush = Instant::now();
        // Discord bot history upload: first try a few minutes in, then hourly
        let mut next_sync = Instant::now() + Duration::from_secs(300);
        loop {
            let now = Instant::now();
            if now >= next_flush {
                self.flush();
                next_flush = now + FLUSH_EVERY;
            }
            if now >= next_sync {
                crate::discord_sync::flush(false);
                next_sync = now + crate::discord_sync::EVERY;
            }
            let wait = next_flush.min(next_sync).saturating_duration_since(now);
            match rx.recv_timeout(wait) {
                Ok(c) => self.handle(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    // the app dropped its scrobbler (closing or handing over): best-effort upload
                    crate::discord_sync::flush_on_close();
                    return;
                }
            }
        }
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Enable(on) => {
                self.enabled = on;
                if on {
                    self.flush();
                }
            }
            Cmd::NowPlaying(t) => self.now_playing(&t),
            Cmd::Scrobble(l) => self.scrobble(l),
            Cmd::LbConnect(tok) => self.lb_connect(tok),
            Cmd::LbDisconnect => self.drop_service(Service::ListenBrainz),
        }
        self.publish();
        (self.ev)(AuthEvent::Status);
    }

    /// Forgets a service's login and its queued work.
    fn drop_service(&mut self, svc: Service) {
        match svc {
            Service::ListenBrainz => self.creds.listenbrainz = None,
        }
        log("scrobble-logout", json!({ "svc": "listenbrainz", "why": "disconnect" }));
        self.creds.save(&self.creds_path);
        if let Some(_l) = self.queue.lock() {
            self.queue.reload();
            for p in &mut self.queue.items {
                match svc {
                    Service::ListenBrainz => p.lb = false,
                }
            }
            self.queue.save();
        }
        self.publish();
        (self.ev)(AuthEvent::Disconnected(svc));
    }

    fn now_playing(&mut self, t: &Track) {
        if !self.enabled {
            return;
        }
        if let Some(tok) = self.lb() {
            let l = Listen { track: t.clone(), started_at: 0 };
            if let Err(e) = listenbrainz::submit(&*self.h, &tok, "playing_now", &[l]) {
                log("scrobble-nowplaying-fail", json!({ "svc": "listenbrainz", "err": e.text() }));
                self.lb_fail(&e);
            }
        }
    }

    /// Permanent auth failures drop the login; returns true when the error is worth retrying.
    fn lb_fail(&mut self, e: &LbError) -> bool {
        if *e == LbError::Auth {
            self.error(Service::ListenBrainz, ErrCode::Auth);
            self.drop_service(Service::ListenBrainz);
            return false;
        }
        self.error(Service::ListenBrainz, if e.retryable() { ErrCode::Network } else { ErrCode::Other });
        e.retryable()
    }

    fn scrobble(&mut self, l: Listen) {
        // the Discord bot history is independent of the scrobbling switch (no-op unless linked)
        let t = &l.track;
        let key = if t.video_id.is_empty() { crate::discord_sync::local_key(&t.artist, &t.title) } else { t.video_id.clone() };
        crate::discord_sync::record_listen(&key, &t.title, &t.artist, t.duration, l.started_at);
        if !self.enabled {
            return;
        }
        let mut p = Pending { listen: l, lb: false };
        if let Some(tok) = self.lb() {
            match listenbrainz::submit(&*self.h, &tok, "single", std::slice::from_ref(&p.listen)) {
                Ok(()) => log("scrobble-ok", json!({ "svc": "listenbrainz", "id": p.listen.track.video_id })),
                Err(e) => {
                    log("scrobble-fail", json!({ "svc": "listenbrainz", "err": e.text() }));
                    p.lb = self.lb_fail(&e);
                }
            }
        }
        if p.lb {
            let _l = self.queue.lock();
            self.queue.reload();
            self.queue.push(p);
            self.queue.save();
        } else {
            self.flush();
        }
    }

    /// Sends queued listens (ListenBrainz "import" in batches of 100).
    fn flush(&mut self) {
        if !self.enabled {
            return;
        }
        let Some(_lock) = self.queue.lock() else { return };
        self.queue.reload();
        if self.queue.items.is_empty() {
            self.publish();
            return;
        }
        let before = self.queue.items.len();
        if let Some(tok) = self.lb() {
            let idx: Vec<usize> = (0..self.queue.items.len()).filter(|&i| self.queue.items[i].lb).collect();
            for chunk in idx.chunks(LB_BATCH) {
                let ls: Vec<Listen> = chunk.iter().map(|&i| self.queue.items[i].listen.clone()).collect();
                match listenbrainz::submit(&*self.h, &tok, "import", &ls) {
                    Ok(()) => chunk.iter().for_each(|&i| self.queue.items[i].lb = false),
                    Err(e) if e.retryable() => {
                        self.lb_fail(&e);
                        break;
                    }
                    Err(e) => {
                        log("scrobble-drop", json!({ "svc": "listenbrainz", "n": ls.len(), "err": e.text() }));
                        chunk.iter().for_each(|&i| self.queue.items[i].lb = false);
                        if e == LbError::Auth {
                            self.queue.items.iter_mut().for_each(|p| p.lb = false);
                            self.creds.listenbrainz = None;
                            log("scrobble-logout", json!({ "svc": "listenbrainz", "why": "token rejected" }));
                            self.creds.save(&self.creds_path);
                            self.error(Service::ListenBrainz, ErrCode::Auth);
                            (self.ev)(AuthEvent::Disconnected(Service::ListenBrainz));
                            break;
                        }
                    }
                }
            }
        }
        self.queue.save();
        if self.queue.items.len() != before {
            log("scrobble-flush", json!({ "sent": before - self.queue.items.len(), "left": self.queue.items.len() }));
            self.publish();
            (self.ev)(AuthEvent::Status);
        }
    }

    fn lb_connect(&mut self, token: String) {
        match listenbrainz::validate(&*self.h, &token) {
            Ok(user) => {
                self.creds.listenbrainz = Some(LbCred { token, user: user.clone() });
                self.creds.save(&self.creds_path);
                self.clear_error();
                log("scrobble-login", json!({ "svc": "listenbrainz" }));
                self.publish();
                (self.ev)(AuthEvent::LbConnected(user));
            }
            Err(e) => {
                let code = if e.retryable() { ErrCode::Network } else { ErrCode::Auth };
                self.error(Service::ListenBrainz, code);
                (self.ev)(AuthEvent::Failed(Service::ListenBrainz, code));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Clone, Default)]
    struct Fake {
        down: Arc<AtomicBool>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Fake {
        fn reply(&self, what: String, ok: &str) -> http::Resp {
            self.calls.lock().unwrap().push(what);
            if self.down.load(Ordering::SeqCst) {
                Err("offline".into())
            } else {
                Ok((200, ok.into()))
            }
        }
    }

    impl Http for Fake {
        fn get(&self, url: &str, _: &[(&str, String)]) -> http::Resp {
            self.reply(format!("lb:get:{url}"), r#"{"valid":true,"user_name":"ann"}"#)
        }
        fn post_json(&self, _: &str, _: &[(&str, String)], b: &serde_json::Value) -> http::Resp {
            self.reply(format!("lb:{}:{}", b["listen_type"].as_str().unwrap(), b["payload"].as_array().unwrap().len()), "{}")
        }
    }

    fn listen(i: i64) -> Listen {
        Listen { track: Track { video_id: "v".into(), title: "T".into(), artist: "A".into(), album: String::new(), duration: 100.0, ..Default::default() }, started_at: i }
    }

    #[test]
    fn queue_and_retry() {
        let dir = queue::tests_dir("engine");
        let fake = Fake::default();
        let evs = Arc::new(Mutex::new(Vec::new()));
        let ev2 = evs.clone();
        let st = Arc::new(Mutex::new(Status::default()));
        let mut e = Engine::new(Box::new(fake.clone()), dir.clone(), st.clone(), Box::new(move |x| ev2.lock().unwrap().push(x)));
        e.handle(Cmd::LbConnect("t".into()));
        assert!(evs.lock().unwrap().contains(&AuthEvent::LbConnected("ann".into())));
        let s = st.lock().unwrap().clone();
        assert_eq!(s.lb_user.as_deref(), Some("ann"));

        fake.down.store(true, Ordering::SeqCst);
        for i in 0..60 {
            e.handle(Cmd::Scrobble(listen(i)));
        }
        assert_eq!(st.lock().unwrap().pending, 60);
        assert_eq!(st.lock().unwrap().last_error, Some((Service::ListenBrainz, ErrCode::Network)));
        // a second engine (other app) sees the same queue and login
        let e2 = Engine::new(Box::new(fake.clone()), dir.clone(), Arc::new(Mutex::new(Status::default())), Box::new(|_| {}));
        assert_eq!(e2.queue.items.len(), 60);
        assert_eq!(e2.creds.listenbrainz.as_ref().unwrap().user, "ann");

        fake.down.store(false, Ordering::SeqCst);
        fake.calls.lock().unwrap().clear();
        e.flush();
        let calls = fake.calls.lock().unwrap().clone();
        assert_eq!(calls, vec!["lb:import:60"]);
        assert_eq!(st.lock().unwrap().pending, 0);

        e.handle(Cmd::Enable(false));
        fake.calls.lock().unwrap().clear();
        e.handle(Cmd::NowPlaying(listen(0).track));
        assert!(fake.calls.lock().unwrap().is_empty());
        e.handle(Cmd::Enable(true));
        e.handle(Cmd::NowPlaying(listen(0).track));
        assert_eq!(fake.calls.lock().unwrap().clone(), vec!["lb:playing_now:1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
