// Scrobbling (Last.fm, ListenBrainz). The listening-time rules (ytune_core::scrobble::Tracker) run in
// the State that plays: the background service, or the process itself with --standalone; never in a
// client, which only forwards the settings buttons to the service and mirrors its status.
use super::*;
use ytune_core::i18n::{tr, trf};
use ytune_core::scrobble::{ErrCode, Service, Track, TrackerEv};

/// Scrobble work for the effect runner (it owns the ytune_core::scrobble::Scrobbler worker).
#[derive(Debug, Clone, PartialEq)]
pub enum ScrobbleFx {
    /// "now playing" / a finished listen from the tracker
    Ev(TrackerEv),
    Enable(bool),
    LastfmConnect,
    LastfmDisconnect,
    LbConnect(String),
    LbDisconnect,
    /// read the worker's status back (comes as a "tui-scrobble" status event)
    Refresh,
    /// the Last.fm authorisation page
    OpenUrl(String),
}

impl ScrobbleFx {
    /// Client -> service command args (`scrobble`); None for what stays local.
    pub fn to_remote(&self) -> Option<Value> {
        Some(match self {
            ScrobbleFx::LastfmConnect => json!({ "op": "lastfm_connect" }),
            ScrobbleFx::LastfmDisconnect => json!({ "op": "lastfm_disconnect" }),
            ScrobbleFx::LbConnect(t) => json!({ "op": "lb_connect", "token": t }),
            ScrobbleFx::LbDisconnect => json!({ "op": "lb_disconnect" }),
            _ => return None,
        })
    }

    pub fn from_remote(a: &Value) -> Result<ScrobbleFx, String> {
        Ok(match a["op"].as_str().unwrap_or("") {
            "lastfm_connect" => ScrobbleFx::LastfmConnect,
            "lastfm_disconnect" => ScrobbleFx::LastfmDisconnect,
            "lb_connect" => ScrobbleFx::LbConnect(a["token"].as_str().filter(|t| !t.trim().is_empty()).ok_or("missing 'token'")?.trim().to_string()),
            "lb_disconnect" => ScrobbleFx::LbDisconnect,
            o => return Err(format!("unknown scrobble op '{o}'")),
        })
    }
}

/// What the settings page shows (from the worker, or mirrored from the service).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ScrobbleView {
    pub lastfm: Option<String>,
    pub lb: Option<String>,
    /// waiting for the user to authorise YTune on last.fm
    pub authorizing: bool,
    pub pending: usize,
    /// the authorisation page while `authorizing`
    pub url: String,
}

impl ScrobbleView {
    pub fn to_json(&self) -> Value {
        json!({ "lastfm": self.lastfm, "lb": self.lb, "auth": self.authorizing, "pending": self.pending, "url": self.url })
    }

    pub fn from_json(d: &Value) -> ScrobbleView {
        let s = |k: &str| d[k].as_str().filter(|v| !v.is_empty()).map(String::from);
        ScrobbleView { lastfm: s("lastfm"), lb: s("lb"), authorizing: d["auth"] == true, pending: d["pending"].as_u64().unwrap_or(0) as usize, url: s("url").unwrap_or_default() }
    }
}

/// "3:21" / "1:02:03" -> seconds (0 when unknown).
fn parse_dur(s: &str) -> f64 {
    crate::model::parse_t(s).unwrap_or(0.0)
}

/// Scrobble metadata of a queue item: primary artist only, album when known (as the desktop app).
pub fn track_of(vid: &str, x: &Value) -> Track {
    let artist = x["artists"][0]["name"].as_str().map(String::from).unwrap_or_else(|| {
        let a = crate::model::song_sub(x);
        let a = a.split(" • ").next().unwrap_or("");
        a.split(", ").next().unwrap_or("").split(" & ").next().unwrap_or("").trim().to_string()
    });
    let album = x["album"]["name"].as_str().or(x["album"].as_str()).unwrap_or("").to_string();
    Track { video_id: vid.to_string(), title: x["title"].as_str().unwrap_or("").to_string(), artist, album, duration: parse_dur(x["duration"].as_str().unwrap_or("")) }
}

pub fn err_text(e: ErrCode) -> String {
    match e {
        ErrCode::Unavailable => tr("Last.fm indisponível nesta versão"),
        ErrCode::Network => tr("Sem conexão com o serviço; tentaremos de novo"),
        ErrCode::Auth => tr("Login recusado; conecte de novo"),
        ErrCode::Timeout => tr("A autorização no Last.fm expirou"),
        ErrCode::Other => tr("Algo deu errado no envio"),
    }
}

pub fn svc_name(s: Service) -> &'static str {
    match s {
        Service::Lastfm => "Last.fm",
        Service::ListenBrainz => "ListenBrainz",
    }
}

pub fn svc_key(s: Service) -> &'static str {
    match s {
        Service::Lastfm => "lastfm",
        Service::ListenBrainz => "lb",
    }
}

pub fn code_key(e: ErrCode) -> &'static str {
    match e {
        ErrCode::Unavailable => "unavailable",
        ErrCode::Network => "network",
        ErrCode::Auth => "auth",
        ErrCode::Timeout => "timeout",
        ErrCode::Other => "other",
    }
}

fn code_of(s: &str) -> ErrCode {
    match s {
        "unavailable" => ErrCode::Unavailable,
        "network" => ErrCode::Network,
        "auth" => ErrCode::Auth,
        "timeout" => ErrCode::Timeout,
        _ => ErrCode::Other,
    }
}

fn svc_of(s: &str) -> Service {
    if s == "lb" { Service::ListenBrainz } else { Service::Lastfm }
}

impl State {
    /// This process plays and scrobbling is on.
    fn scrobbling(&self) -> bool {
        self.cfg.scrobble && !self.remote
    }

    fn scrobble_clock(&self) -> Instant {
        self.scrobble_now.unwrap_or_else(Instant::now)
    }

    /// A queue item was loaded (the same one again counts as a replay).
    pub fn scrobble_start(&mut self) {
        if !self.scrobbling() {
            self.tracker.stop();
            return;
        }
        match self.queue.current() {
            Some(x) if !self.now.want.is_empty() => {
                let t = track_of(&self.now.want, x);
                self.tracker.start(t, ytune_core::discord::now_secs());
            }
            _ => self.tracker.stop(),
        }
    }

    /// Every time report of the current track: real listening time decides now playing / scrobble.
    pub fn scrobble_tick(&mut self, t: f64, d: f64, playing: bool, ad: bool) -> Vec<Effect> {
        if !self.scrobbling() {
            return vec![];
        }
        let now = self.scrobble_clock();
        self.tracker.tick(t, d, playing, ad, now).into_iter().map(|e| Effect::Scrobble(ScrobbleFx::Ev(e))).collect()
    }

    /// A settings button / command: run by this process's worker, or by the service's in client mode.
    pub fn scrobble_op(&mut self, op: ScrobbleFx) -> Vec<Effect> {
        if self.remote {
            return match op.to_remote() {
                Some(a) => self.rc("scrobble", a),
                None => vec![],
            };
        }
        vec![Effect::Scrobble(op)]
    }

    /// Master switch (Configurações or a reloaded tui.toml).
    pub fn scrobble_enable(&mut self, on: bool) -> Vec<Effect> {
        self.cfg.scrobble = on;
        if self.remote {
            return vec![];
        }
        // from now on: the playing track counts from here
        self.scrobble_start();
        vec![Effect::Scrobble(ScrobbleFx::Enable(on))]
    }

    pub fn lastfm_button(&mut self) -> Vec<Effect> {
        if self.scrobble.lastfm.is_some() {
            return self.scrobble_op(ScrobbleFx::LastfmDisconnect);
        }
        if !ytune_core::scrobble::lastfm_available() {
            self.toast(err_text(ErrCode::Unavailable));
            return vec![];
        }
        self.toast(tr("Abrindo o Last.fm no navegador…"));
        self.scrobble_op(ScrobbleFx::LastfmConnect)
    }

    pub fn listenbrainz_button(&mut self) -> Vec<Effect> {
        if self.scrobble.lb.is_some() {
            return self.scrobble_op(ScrobbleFx::LbDisconnect);
        }
        // no text fields on the page: the command line takes the token
        let mut inp = crate::input::TextInput::default();
        inp.set("listenbrainz ");
        self.overlay = Overlay::Palette(inp, 0);
        self.toast(tr("Cole o token do ListenBrainz (listenbrainz.org/settings) e tecle Enter"));
        vec![]
    }

    pub fn lb_token(&mut self, token: String) -> Vec<Effect> {
        self.toast(tr("Verificando o token do ListenBrainz…"));
        self.scrobble_op(ScrobbleFx::LbConnect(token))
    }

    /// `tui-scrobble` from the worker: login results, errors, status.
    pub fn on_scrobble(&mut self, p: &Value) -> Vec<Effect> {
        let mut fx = vec![];
        let name = p["name"].as_str().unwrap_or("").to_string();
        match p["k"].as_str().unwrap_or("") {
            "status" => {
                self.scrobble = ScrobbleView { url: if p["auth"] == true { self.scrobble.url.clone() } else { String::new() }, ..ScrobbleView::from_json(p) };
                return fx;
            }
            "url" => {
                let url = p["url"].as_str().unwrap_or("").to_string();
                self.scrobble.url = url.clone();
                self.scrobble.authorizing = true;
                self.toast(trf("Autorize o YTune no Last.fm (link copiado): {}", &[&url]));
                fx.push(Effect::Scrobble(ScrobbleFx::OpenUrl(url.clone())));
                if !self.headless {
                    fx.push(Effect::Setup(setup::SetupOp::Copy(url)));
                }
            }
            "lastfm_ok" => self.toast(trf("Last.fm conectado como {}", &[&name])),
            "lb_ok" => self.toast(trf("ListenBrainz conectado como {}", &[&name])),
            "failed" => {
                let s = svc_of(p["svc"].as_str().unwrap_or(""));
                self.toast(format!("{}: {}", svc_name(s), err_text(code_of(p["code"].as_str().unwrap_or("")))));
            }
            "disconnected" => {
                let s = svc_of(p["svc"].as_str().unwrap_or(""));
                self.toast(trf("{} desconectado", &[svc_name(s)]));
            }
            _ => {}
        }
        fx.push(Effect::Scrobble(ScrobbleFx::Refresh));
        fx
    }

    /// Client mode: the service's scrobble status (part of its session event).
    pub fn mirror_scrobble(&mut self, d: &Value) -> Vec<Effect> {
        if d.is_null() {
            return vec![];
        }
        let v = ScrobbleView::from_json(d);
        let new_url = !v.url.is_empty() && v.url != self.scrobble.url;
        self.scrobble = v;
        if new_url {
            // the service opened the browser; the link is copied here too (SSH / headless setups)
            return vec![Effect::Setup(setup::SetupOp::Copy(self.scrobble.url.clone()))];
        }
        vec![]
    }
}

/// Worker event -> the `tui-scrobble` payload State::on_scrobble reads.
pub fn event_json(ev: &ytune_core::scrobble::AuthEvent) -> Value {
    use ytune_core::scrobble::AuthEvent as A;
    match ev {
        A::LastfmUrl(u) => json!({ "k": "url", "url": u }),
        A::LastfmConnected(n) => json!({ "k": "lastfm_ok", "name": n }),
        A::LbConnected(n) => json!({ "k": "lb_ok", "name": n }),
        A::Failed(s, c) => json!({ "k": "failed", "svc": svc_key(*s), "code": code_key(*c) }),
        A::Disconnected(s) => json!({ "k": "disconnected", "svc": svc_key(*s) }),
        A::Status => json!({ "k": "refresh" }),
    }
}

/// The worker's status as a `tui-scrobble` status payload.
pub fn status_json(s: &ytune_core::scrobble::Status) -> Value {
    json!({ "k": "status", "lastfm": s.lastfm_user, "lb": s.lb_user, "auth": s.lastfm_authorizing, "pending": s.pending })
}
