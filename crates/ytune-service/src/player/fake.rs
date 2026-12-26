// Fake player for tests and service debugging (YTUNE_FAKE_PLAYER=1): no web view, no network. It answers
// like the bridge does: tui-ready, yt-state, yt-time (every 250 ms), yt-ad, tui-skip, tui-cookies.
// Ids starting with "AD" play a 4 s ad first; YouTube's Skip is "offered" after 2 s.
use super::{Emit, PCmd, PlayerHandle};
use serde_json::json;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Every command the fake received, as Debug text (tests inspect it).
pub type Journal = Arc<Mutex<Vec<String>>>;

struct Fake {
    id: String,
    t: f64,
    d: f64,
    playing: bool,
    /// seconds of ad left (0 = no ad) and seconds into it
    ad: (f64, f64),
    vol: f64,
    logged: bool,
}

pub fn op_of(c: &str) -> &str {
    c.split("op:'").nth(1).and_then(|s| s.split('\'').next()).unwrap_or("")
}

pub fn num_after(c: &str, key: &str) -> Option<f64> {
    let s = c.split(key).nth(1)?;
    let n: String = s.chars().skip_while(|c| *c == '[' || *c == ' ').take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    n.parse().ok()
}

pub fn start(emit: Emit, journal: Option<Journal>) -> PlayerHandle {
    let (tx, rx) = mpsc::channel::<PCmd>();
    let logged = std::env::var("YTUNE_FAKE_LOGGED").is_ok();
    std::thread::Builder::new()
        .name("ytune-fake-player".into())
        .spawn(move || {
            let mut f = Fake { id: String::new(), t: 0.0, d: 180.0, playing: false, ad: (0.0, 0.0), vol: 64.0, logged };
            emit(json!({ "ev": "tui-ready", "p": { "url": "fake://player" } }));
            loop {
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(c) => {
                        if let Some(j) = &journal {
                            j.lock().unwrap().push(format!("{c:?}"));
                        }
                        if !f.handle(c, &emit) {
                            return;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => f.tick(&emit, 0.25),
                    Err(_) => return,
                }
            }
        })
        .expect("fake player thread");
    PlayerHandle::new(Box::new(move |c| tx.send(c).is_ok()))
}

impl Fake {
    fn load(&mut self, id: &str, emit: &Emit) {
        // like a watch URL: `id&t=42s` starts 42 s in
        let (id, start) = match id.split_once("&t=") {
            Some((id, t)) => (id, t.trim_end_matches('s').parse::<f64>().unwrap_or(0.0)),
            None => (id, 0.0),
        };
        self.id = id.to_string();
        self.t = start.clamp(0.0, self.d);
        self.playing = true;
        self.ad = if id.starts_with("AD") { (4.0, 0.0) } else { (0.0, 0.0) };
        if self.ad.0 > 0.0 {
            emit(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": false, "cd": 2, "left": 4 } }));
        }
        emit(json!({ "ev": "yt-state", "p": { "s": 1, "id": id } }));
    }

    fn handle(&mut self, c: PCmd, emit: &Emit) -> bool {
        match c {
            PCmd::Load(id) | PCmd::Reload(id) | PCmd::Recreate(id) => self.load(&id, emit),
            PCmd::Cmd(c) => match op_of(&c) {
                "load" => {
                    let id = c.split("id:\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_string();
                    self.load(&id, emit);
                }
                "pauseVideo" => {
                    self.playing = false;
                    emit(json!({ "ev": "yt-state", "p": { "s": 2, "id": self.id } }));
                }
                "playVideo" => {
                    self.playing = true;
                    emit(json!({ "ev": "yt-state", "p": { "s": 1, "id": self.id } }));
                }
                "seek" => {
                    if let Some(t) = num_after(&c, "t:") {
                        self.t = t.clamp(0.0, self.d);
                    }
                    self.tick(emit, 0.0);
                }
                "setVolume" => self.vol = num_after(&c, "args:").unwrap_or(self.vol),
                _ => {}
            },
            PCmd::SkipAd => {
                let offered = self.ad.0 > 0.0 && self.ad.1 >= 2.0;
                if offered {
                    self.ad = (0.0, 0.0);
                    emit(json!({ "ev": "yt-ad", "p": { "ad": false } }));
                }
                emit(json!({ "ev": "tui-skip", "p": { "found": offered } }));
            }
            PCmd::Cookies => {
                let c = if self.logged { json!({ "SAPISID": "fake" }) } else { json!({}) };
                emit(json!({ "ev": "tui-cookies", "p": { "ok": true, "cookies": c } }));
            }
            PCmd::Login => {
                self.logged = true;
                emit(json!({ "ev": "tui-login", "p": { "state": "open" } }));
                emit(json!({ "ev": "tui-login", "p": { "state": "closed" } }));
            }
            PCmd::DeleteCookies(done) => {
                self.logged = false;
                let _ = done.send(Ok(()));
            }
            PCmd::ExtSynced(_) => {}
            PCmd::Shutdown => return false,
            PCmd::Eval(_) | PCmd::SetAd(_) | PCmd::CloseLogin | PCmd::LoginPage(_) => {}
        }
        true
    }

    fn tick(&mut self, emit: &Emit, dt: f64) {
        if self.id.is_empty() {
            return;
        }
        if self.ad.0 > 0.0 {
            if self.playing {
                self.ad.1 += dt;
            }
            let skip = self.ad.1 >= 2.0;
            if self.ad.1 >= self.ad.0 {
                self.ad = (0.0, 0.0);
                emit(json!({ "ev": "yt-ad", "p": { "ad": false } }));
            } else {
                emit(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": skip, "cd": (2.0 - self.ad.1).max(0.0).ceil(), "left": (self.ad.0 - self.ad.1).ceil() } }));
                emit(json!({ "ev": "yt-time", "p": { "t": 0.0, "d": self.d, "s": if self.playing { 1 } else { 2 }, "ad": true, "at": self.ad.1, "ad_d": self.ad.0, "id": self.id, "v": self.vol } }));
                return;
            }
        }
        if self.playing {
            self.t = (self.t + dt).min(self.d);
        }
        let ended = self.t >= self.d;
        let s = if ended { 0 } else if self.playing { 1 } else { 2 };
        emit(json!({ "ev": "yt-time", "p": { "t": self.t, "d": self.d, "s": s, "ad": false, "id": self.id, "v": self.vol, "m": false } }));
        if ended && self.playing {
            self.playing = false;
            emit(json!({ "ev": "yt-state", "p": { "s": 0, "id": self.id } }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bridge_commands() {
        assert_eq!(op_of("{op:'seek',t:42}"), "seek");
        assert_eq!(num_after("{op:'seek',t:42}", "t:"), Some(42.0));
        assert_eq!(num_after("{op:'setVolume',args:[64]}", "args:"), Some(64.0));
    }

    #[test]
    fn ad_skip_only_after_offer() {
        let (tx, rx) = mpsc::channel();
        let emit: Emit = Arc::new(move |v| {
            let _ = tx.send(v);
        });
        let mut f = Fake { id: String::new(), t: 0.0, d: 10.0, playing: false, ad: (0.0, 0.0), vol: 0.0, logged: false };
        f.load("ADxxxxxxxxx", &emit);
        f.handle(PCmd::SkipAd, &emit);
        let evs: Vec<serde_json::Value> = rx.try_iter().collect();
        assert!(evs.iter().any(|v| v["ev"] == "tui-skip" && v["p"]["found"] == false));
        f.tick(&emit, 2.0);
        f.handle(PCmd::SkipAd, &emit);
        let evs: Vec<serde_json::Value> = rx.try_iter().collect();
        assert!(evs.iter().any(|v| v["ev"] == "tui-skip" && v["p"]["found"] == true));
        assert_eq!(f.ad.0, 0.0);
    }
}
