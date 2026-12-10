// The integrations the playing process runs next to the player: Discord presence, system media
// controls (SMTC / MPRIS) and scrobbling (ListenBrainz). The logic of each lives in ytune-core /
// ytune-media; this module owns the workers and their lifecycle, so any binary hosting the service
// (or playing in-process) gets them by holding one `Integrations`. Worker output comes back through
// the `emit` callback as `IntegrationEv`, which the host feeds into its own loop.
use serde_json::{json, Value};
use std::sync::Arc;
use ytune_core::discord::{Bar, Discord, Presence};
use ytune_core::scrobble::{AuthEvent, ErrCode, Scrobbler, Status, TrackerEv};
use ytune_media::{Media, MediaCmd, MediaInfo};

/// What the workers send back to the host's loop.
#[derive(Debug, Clone)]
pub enum IntegrationEv {
    /// a media key / OS media command
    Media(MediaCmd),
    /// a scrobble worker event or status (see `scrobble_event_json` / `scrobble_status_json`)
    Scrobble(Value),
}

pub type Emit = Arc<dyn Fn(IntegrationEv) + Send + Sync>;

/// Scrobble work for the worker.
#[derive(Debug, Clone, PartialEq)]
pub enum ScrobbleOp {
    /// "now playing" / a finished listen from the tracker
    Ev(TrackerEv),
    Enable(bool),
    LbConnect(String),
    LbDisconnect,
    /// read the worker's status back (comes as a status `IntegrationEv::Scrobble`)
    Refresh,
}

impl ScrobbleOp {
    /// Client -> service `scrobble` command args; None for what stays local.
    pub fn to_remote(&self) -> Option<Value> {
        Some(match self {
            ScrobbleOp::LbConnect(t) => json!({ "op": "lb_connect", "token": t }),
            ScrobbleOp::LbDisconnect => json!({ "op": "lb_disconnect" }),
            _ => return None,
        })
    }

    pub fn from_remote(a: &Value) -> Result<ScrobbleOp, String> {
        Ok(match a["op"].as_str().unwrap_or("") {
            "lb_connect" => ScrobbleOp::LbConnect(a["token"].as_str().filter(|t| !t.trim().is_empty()).ok_or("missing 'token'")?.trim().to_string()),
            "lb_disconnect" => ScrobbleOp::LbDisconnect,
            o => return Err(format!("unknown scrobble op '{o}'")),
        })
    }
}

pub fn code_key(e: ErrCode) -> &'static str {
    match e {
        ErrCode::Network => "network",
        ErrCode::Auth => "auth",
        ErrCode::Other => "other",
    }
}

pub fn code_of(s: &str) -> ErrCode {
    match s {
        "network" => ErrCode::Network,
        "auth" => ErrCode::Auth,
        _ => ErrCode::Other,
    }
}

/// Worker event -> scrobble payload (`k`: lb_ok / failed / disconnected / refresh).
pub fn scrobble_event_json(ev: &AuthEvent) -> Value {
    match ev {
        AuthEvent::LbConnected(n) => json!({ "k": "lb_ok", "name": n }),
        AuthEvent::Failed(_, c) => json!({ "k": "failed", "svc": "lb", "code": code_key(*c) }),
        AuthEvent::Disconnected(_) => json!({ "k": "disconnected", "svc": "lb" }),
        AuthEvent::Status => json!({ "k": "refresh" }),
    }
}

/// The worker's status as a scrobble status payload.
pub fn scrobble_status_json(s: &Status) -> Value {
    json!({ "k": "status", "lb": s.lb_user, "pending": s.pending })
}

pub struct Integrations {
    emit: Emit,
    media_cfg: ytune_media::Config,
    discord: Option<Discord>,
    scrobbler: Option<Scrobbler>,
    media: Option<Media>,
    /// this process owns the system media controls (never a pure client)
    media_owner: bool,
}

impl Integrations {
    /// Nothing runs yet; start each worker with the `start_*` calls.
    pub fn new(emit: Emit, media_cfg: ytune_media::Config) -> Integrations {
        Integrations { emit, media_cfg, discord: None, scrobbler: None, media: None, media_owner: false }
    }

    /// The Discord worker always runs once started; `on` turns the presence on / off (it keeps
    /// reconnecting while on, so Discord may start later).
    pub fn start_discord(&mut self, on: bool, bar: &str) {
        self.discord = Some(Discord::start(on, Bar::from_str(bar)));
    }

    pub fn has_discord(&self) -> bool {
        self.discord.is_some()
    }

    pub fn presence(&self, p: Presence) {
        if let Some(d) = &self.discord {
            d.update(p);
        }
    }

    pub fn discord_config(&self, on: bool, bar: &str) {
        if let Some(d) = &self.discord {
            d.config(on, Bar::from_str(bar));
        }
    }

    /// Starts the ListenBrainz worker and reports its status once.
    pub fn start_scrobbler(&mut self, on: bool) {
        let emit = self.emit.clone();
        let s = Scrobbler::start(on, move |ev| emit(IntegrationEv::Scrobble(scrobble_event_json(&ev))));
        (self.emit)(IntegrationEv::Scrobble(scrobble_status_json(&s.status())));
        self.scrobbler = Some(s);
    }

    pub fn has_scrobbler(&self) -> bool {
        self.scrobbler.is_some()
    }

    pub fn scrobble(&mut self, op: ScrobbleOp) {
        let Some(s) = self.scrobbler.as_mut() else { return };
        match op {
            ScrobbleOp::Ev(ev) => s.send(ev),
            ScrobbleOp::Enable(on) => s.set_enabled(on),
            ScrobbleOp::LbConnect(t) => s.lb_connect(t),
            ScrobbleOp::LbDisconnect => s.lb_disconnect(),
            ScrobbleOp::Refresh => (self.emit)(IntegrationEv::Scrobble(scrobble_status_json(&s.status()))),
        }
    }

    /// Only the owner ever starts the system media controls.
    pub fn set_media_owner(&mut self, owner: bool) {
        self.media_owner = owner;
        if !owner {
            self.media = None;
        }
    }

    pub fn has_media(&self) -> bool {
        self.media.is_some()
    }

    /// System media controls on / off.
    pub fn media_config(&mut self, on: bool) {
        if !self.media_owner || on == self.media.is_some() {
            return;
        }
        if !on {
            self.media = None;
            ytune_core::log::log("media", json!({ "on": false }));
            return;
        }
        // OS commands arrive on a platform thread: into the host loop like any input
        let emit = self.emit.clone();
        match Media::start(self.media_cfg, move |c| emit(IntegrationEv::Media(c))) {
            Ok(m) => {
                self.media = Some(m);
                ytune_core::log::log("media", json!({ "on": true }));
            }
            Err(e) => ytune_core::log::log("error", json!({ "where": "media", "e": e })),
        }
    }

    /// Pushes the track / play state to the system media controls when it changed.
    pub fn media_sync(&mut self, info: Option<&MediaInfo>) {
        let Some(m) = self.media.as_mut() else { return };
        match info {
            Some(i) => {
                m.update_if_changed(i);
            }
            None => m.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrobble_op_wire_round_trip() {
        let a = ScrobbleOp::LbConnect("tok".into()).to_remote().unwrap();
        assert_eq!(ScrobbleOp::from_remote(&a).unwrap(), ScrobbleOp::LbConnect("tok".into()));
        assert_eq!(ScrobbleOp::from_remote(&json!({ "op": "lb_connect", "token": " t " })).unwrap(), ScrobbleOp::LbConnect("t".into()));
        assert!(ScrobbleOp::from_remote(&json!({ "op": "lb_connect" })).is_err());
        assert!(ScrobbleOp::Refresh.to_remote().is_none());
        assert_eq!(code_of(code_key(ErrCode::Auth)), ErrCode::Auth);
    }

    #[test]
    fn idle_integrations_do_nothing() {
        let got = Arc::new(std::sync::Mutex::new(vec![]));
        let g = got.clone();
        let mut i = Integrations::new(Arc::new(move |e| g.lock().unwrap().push(format!("{e:?}"))), ytune_media::Config { dbus_name: "t", display_name: "t" });
        // not the owner: media never starts
        i.media_config(true);
        assert!(!i.has_media());
        i.scrobble(ScrobbleOp::Refresh);
        i.discord_config(true, "x");
        assert!(got.lock().unwrap().is_empty());
    }
}
