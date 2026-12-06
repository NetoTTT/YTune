// Scrobbling to Last.fm and ListenBrainz. The apps own a `Scrobbler`: they report track loads and
// progress ticks; a pure `Tracker` decides "now playing" / "scrobble", and a worker thread
// ("ytune-scrobble") does all network and disk work, with a persistent retry queue.
// Credentials and the queue live in the shared data folder, so both apps share the login.
pub mod creds;
pub mod http;
pub mod lastfm;
pub mod listenbrainz;
pub mod queue;
pub mod tracker;

use crate::log::log;
use creds::{Creds, LastfmCred, LbCred};
use http::Http;
use lastfm::LfmError;
use listenbrainz::LbError;
use queue::{Pending, Queue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
pub use tracker::{threshold, Tracker, TrackerEv};

/// The app's own Last.fm API account, baked in at compile time. Empty = Last.fm unavailable.
pub const LASTFM_KEY: &str = match option_env!("YTUNE_LASTFM_KEY") {
    Some(k) => k,
    None => "",
};
pub const LASTFM_SECRET: &str = match option_env!("YTUNE_LASTFM_SECRET") {
    Some(s) => s,
    None => "",
};
pub fn lastfm_available() -> bool {
    !LASTFM_KEY.is_empty() && !LASTFM_SECRET.is_empty()
}

const LFM_BATCH: usize = 50;
const LB_BATCH: usize = 100;
const FLUSH_EVERY: Duration = Duration::from_secs(60);
const AUTH_POLL: Duration = Duration::from_secs(3);
const AUTH_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    /// Primary artist.
    pub artist: String,
    /// "" = unknown.
    pub album: String,
    /// Seconds; 0 = unknown (filled from progress ticks).
    pub duration: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listen {
    pub track: Track,
    /// Unix seconds when the track started.
    pub started_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Lastfm,
    ListenBrainz,
}

/// Error codes surfaced to the UI (the apps translate them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrCode {
    /// Last.fm not compiled in (no API key).
    Unavailable,
    /// Network / service down.
    Network,
    /// Token or session rejected (login again).
    Auth,
    /// Last.fm browser authorisation not completed within 5 minutes.
    Timeout,
    Other,
}

/// Worker -> app notifications (called on the worker thread; marshal to the UI thread).
#[derive(Clone, Debug, PartialEq)]
pub enum AuthEvent {
    /// Open this URL in the browser so the user can authorise YTune.
    LastfmUrl(String),
    LastfmConnected(String),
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
    pub lastfm_user: Option<String>,
    pub lb_user: Option<String>,
    /// Waiting for the user to authorise in the browser.
    pub lastfm_authorizing: bool,
    pub pending: usize,
    pub last_error: Option<(Service, ErrCode)>,
}

enum Cmd {
    Enable(bool),
    NowPlaying(Track),
    Scrobble(Listen),
    LfmConnect,
    LfmDisconnect,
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
        Self::start_with(enabled, Box::new(http::agent()), dir, lastfm_available(), Box::new(on_event))
    }

    fn start_with(enabled: bool, h: Box<dyn Http + Send>, dir: PathBuf, lfm_ok: bool, ev: Box<dyn Fn(AuthEvent) + Send>) -> Scrobbler {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(Status { enabled, ..Status::default() }));
        let st = status.clone();
        let _ = std::thread::Builder::new().name("ytune-scrobble".into()).spawn(move || {
            let mut e = Engine::new(h, dir, lfm_ok, st, ev);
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
    /// Starts the Last.fm browser flow: expect `LastfmUrl` then `LastfmConnected` or `Failed`.
    pub fn lastfm_connect(&self) {
        let _ = self.tx.send(Cmd::LfmConnect);
    }
    pub fn lastfm_disconnect(&self) {
        let _ = self.tx.send(Cmd::LfmDisconnect);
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
    lfm_ok: bool,
    enabled: bool,
    /// Last.fm token waiting for browser authorisation.
    auth: Option<(String, Instant)>,
    status: Arc<Mutex<Status>>,
    ev: Box<dyn Fn(AuthEvent) + Send>,
}

impl Engine {
    fn new(h: Box<dyn Http + Send>, dir: PathBuf, lfm_ok: bool, status: Arc<Mutex<Status>>, ev: Box<dyn Fn(AuthEvent) + Send>) -> Engine {
        let creds_path = dir.join("scrobble.json");
        let creds = Creds::load(&creds_path);
        let queue = Queue::load(dir.join("scrobble-queue.json"));
        let mut e = Engine { h, creds_path, creds, queue, lfm_ok, enabled: true, auth: None, status, ev };
        e.publish();
        e
    }

    fn sk(&self) -> Option<String> {
        self.creds.lastfm.as_ref().filter(|_| self.lfm_ok).map(|c| c.sk.clone())
    }
    fn lb(&self) -> Option<String> {
        self.creds.listenbrainz.as_ref().map(|c| c.token.clone())
    }

    fn publish(&mut self) {
        if let Ok(mut s) = self.status.lock() {
            s.enabled = self.enabled;
            s.lastfm_user = self.creds.lastfm.as_ref().filter(|_| self.lfm_ok).map(|c| c.name.clone());
            s.lb_user = self.creds.listenbrainz.as_ref().map(|c| c.user.clone());
            s.lastfm_authorizing = self.auth.is_some();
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
        loop {
            let now = Instant::now();
            if now >= next_flush {
                self.flush();
                next_flush = now + FLUSH_EVERY;
            }
            let wait = if self.auth.is_some() { AUTH_POLL } else { next_flush.saturating_duration_since(now) };
            match rx.recv_timeout(wait) {
                Ok(c) => self.handle(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.poll_auth();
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
            Cmd::LfmConnect => self.lfm_connect(),
            Cmd::LfmDisconnect => {
                self.auth = None;
                self.drop_service(Service::Lastfm);
            }
            Cmd::LbConnect(tok) => self.lb_connect(tok),
            Cmd::LbDisconnect => self.drop_service(Service::ListenBrainz),
        }
        self.publish();
        (self.ev)(AuthEvent::Status);
    }

    /// Forgets a service's login and its queued work.
    fn drop_service(&mut self, svc: Service) {
        match svc {
            Service::Lastfm => self.creds.lastfm = None,
            Service::ListenBrainz => self.creds.listenbrainz = None,
        }
        self.creds.save(&self.creds_path);
        if let Some(_l) = self.queue.lock() {
            self.queue.reload();
            for p in &mut self.queue.items {
                match svc {
                    Service::Lastfm => p.lastfm = false,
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
        if let Some(sk) = self.sk() {
            if let Err(e) = lastfm::now_playing(&*self.h, &sk, t) {
                log("scrobble-nowplaying-fail", json!({ "svc": "lastfm", "err": e.text() }));
                self.lfm_fail(&e);
            }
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
    fn lfm_fail(&mut self, e: &LfmError) -> bool {
        if matches!(e, LfmError::Api(9, _)) {
            self.error(Service::Lastfm, ErrCode::Auth);
            self.drop_service(Service::Lastfm);
            return false;
        }
        self.error(Service::Lastfm, if e.retryable() { ErrCode::Network } else { ErrCode::Other });
        e.retryable()
    }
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
        if !self.enabled {
            return;
        }
        let mut p = Pending { listen: l, lastfm: false, lb: false };
        if let Some(sk) = self.sk() {
            match lastfm::scrobble(&*self.h, &sk, std::slice::from_ref(&p.listen)) {
                Ok(()) => log("scrobble-ok", json!({ "svc": "lastfm", "id": p.listen.track.video_id })),
                Err(e) => {
                    log("scrobble-fail", json!({ "svc": "lastfm", "err": e.text() }));
                    p.lastfm = self.lfm_fail(&e);
                }
            }
        }
        if let Some(tok) = self.lb() {
            match listenbrainz::submit(&*self.h, &tok, "single", std::slice::from_ref(&p.listen)) {
                Ok(()) => log("scrobble-ok", json!({ "svc": "listenbrainz", "id": p.listen.track.video_id })),
                Err(e) => {
                    log("scrobble-fail", json!({ "svc": "listenbrainz", "err": e.text() }));
                    p.lb = self.lb_fail(&e);
                }
            }
        }
        if p.lastfm || p.lb {
            let _l = self.queue.lock();
            self.queue.reload();
            self.queue.push(p);
            self.queue.save();
        } else {
            self.flush();
        }
    }

    /// Sends queued listens (Last.fm in batches of 50, ListenBrainz "import" in batches of 100).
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
        if let Some(sk) = self.sk() {
            let idx: Vec<usize> = (0..self.queue.items.len()).filter(|&i| self.queue.items[i].lastfm).collect();
            for chunk in idx.chunks(LFM_BATCH) {
                let ls: Vec<Listen> = chunk.iter().map(|&i| self.queue.items[i].listen.clone()).collect();
                match lastfm::scrobble(&*self.h, &sk, &ls) {
                    Ok(()) => chunk.iter().for_each(|&i| self.queue.items[i].lastfm = false),
                    Err(e) if e.retryable() => {
                        self.lfm_fail(&e);
                        break;
                    }
                    Err(e) => {
                        let auth = matches!(e, LfmError::Api(9, _));
                        log("scrobble-drop", json!({ "svc": "lastfm", "n": ls.len(), "err": e.text() }));
                        chunk.iter().for_each(|&i| self.queue.items[i].lastfm = false);
                        if auth {
                            self.queue.items.iter_mut().for_each(|p| p.lastfm = false);
                            self.creds.lastfm = None;
                            self.creds.save(&self.creds_path);
                            self.error(Service::Lastfm, ErrCode::Auth);
                            (self.ev)(AuthEvent::Disconnected(Service::Lastfm));
                            break;
                        }
                    }
                }
            }
        }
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

    fn lfm_connect(&mut self) {
        if !self.lfm_ok {
            (self.ev)(AuthEvent::Failed(Service::Lastfm, ErrCode::Unavailable));
            return;
        }
        match lastfm::get_token(&*self.h) {
            Ok(tok) => {
                (self.ev)(AuthEvent::LastfmUrl(lastfm::auth_url(&tok)));
                self.auth = Some((tok, Instant::now()));
            }
            Err(e) => {
                let code = if e.retryable() { ErrCode::Network } else { ErrCode::Other };
                self.error(Service::Lastfm, code);
                (self.ev)(AuthEvent::Failed(Service::Lastfm, code));
            }
        }
    }

    fn poll_auth(&mut self) {
        let Some((tok, since)) = self.auth.clone() else { return };
        match lastfm::get_session(&*self.h, &tok) {
            Ok((sk, name)) => {
                self.auth = None;
                self.creds.lastfm = Some(LastfmCred { sk, name: name.clone() });
                self.creds.save(&self.creds_path);
                self.clear_error();
                log("scrobble-login", json!({ "svc": "lastfm" }));
                self.publish();
                (self.ev)(AuthEvent::LastfmConnected(name));
                self.flush();
            }
            Err(LfmError::Api(14, _)) | Err(LfmError::Net(_)) if since.elapsed() < AUTH_TIMEOUT => {}
            Err(e) => {
                self.auth = None;
                let code = if since.elapsed() >= AUTH_TIMEOUT { ErrCode::Timeout } else if e.retryable() { ErrCode::Network } else { ErrCode::Auth };
                self.error(Service::Lastfm, code);
                self.publish();
                (self.ev)(AuthEvent::Failed(Service::Lastfm, code));
            }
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
        fn post_form(&self, _: &str, f: &[(String, String)]) -> http::Resp {
            let m = f.iter().find(|(k, _)| k == "method").map(|(_, v)| v.clone()).unwrap_or_default();
            let n = f.iter().filter(|(k, _)| k.starts_with("timestamp[")).count();
            let body = match m.as_str() {
                "auth.getToken" => r#"{"token":"TOK"}"#,
                "auth.getSession" => r#"{"session":{"key":"SK","name":"bob"}}"#,
                _ => r#"{"ok":1}"#,
            };
            self.reply(format!("lfm:{m}:{n}"), body)
        }
        fn get(&self, url: &str, _: &[(&str, String)]) -> http::Resp {
            self.reply(format!("lb:get:{url}"), r#"{"valid":true,"user_name":"ann"}"#)
        }
        fn post_json(&self, _: &str, _: &[(&str, String)], b: &serde_json::Value) -> http::Resp {
            self.reply(format!("lb:{}:{}", b["listen_type"].as_str().unwrap(), b["payload"].as_array().unwrap().len()), "{}")
        }
    }

    fn listen(i: i64) -> Listen {
        Listen { track: Track { video_id: "v".into(), title: "T".into(), artist: "A".into(), album: String::new(), duration: 100.0 }, started_at: i }
    }

    #[test]
    fn queue_and_retry() {
        let dir = queue::tests_dir("engine");
        let fake = Fake::default();
        let evs = Arc::new(Mutex::new(Vec::new()));
        let ev2 = evs.clone();
        let st = Arc::new(Mutex::new(Status::default()));
        let mut e = Engine::new(Box::new(fake.clone()), dir.clone(), true, st.clone(), Box::new(move |x| ev2.lock().unwrap().push(x)));
        e.handle(Cmd::LbConnect("t".into()));
        e.handle(Cmd::LfmConnect);
        e.poll_auth();
        assert!(evs.lock().unwrap().contains(&AuthEvent::LastfmConnected("bob".into())));
        assert!(evs.lock().unwrap().contains(&AuthEvent::LbConnected("ann".into())));
        let s = st.lock().unwrap().clone();
        assert_eq!((s.lastfm_user.as_deref(), s.lb_user.as_deref()), (Some("bob"), Some("ann")));

        fake.down.store(true, Ordering::SeqCst);
        for i in 0..60 {
            e.handle(Cmd::Scrobble(listen(i)));
        }
        assert_eq!(st.lock().unwrap().pending, 60);
        assert_eq!(st.lock().unwrap().last_error, Some((Service::ListenBrainz, ErrCode::Network)));
        // a second engine (other app) sees the same queue and login
        let e2 = Engine::new(Box::new(fake.clone()), dir.clone(), true, Arc::new(Mutex::new(Status::default())), Box::new(|_| {}));
        assert_eq!(e2.queue.items.len(), 60);
        assert_eq!(e2.creds.lastfm.as_ref().unwrap().sk, "SK");

        fake.down.store(false, Ordering::SeqCst);
        fake.calls.lock().unwrap().clear();
        e.flush();
        let calls = fake.calls.lock().unwrap().clone();
        assert_eq!(calls, vec!["lfm:track.scrobble:50", "lfm:track.scrobble:10", "lb:import:60"]);
        assert_eq!(st.lock().unwrap().pending, 0);

        e.handle(Cmd::LfmDisconnect);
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
