// Scrobbling (Last.fm, ListenBrainz): feeds the ytune_core worker and keeps the settings rows in sync.
use super::*;
use ytune_core::scrobble::{self as sc, AuthEvent, ErrCode, Scrobbler, Service, Track};

/// Starts the worker; its events come back on the UI thread.
pub(super) fn start(on: bool) -> Scrobbler {
    Scrobbler::start(on, |ev| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.scrobble_event(ev)));
    })
}

/// "3:21" / "1:02:03" -> seconds (0 when unknown).
fn parse_dur(s: &str) -> f64 {
    let mut t = 0.0;
    for p in s.trim().split(':') {
        match p.trim().parse::<f64>() {
            Ok(n) => t = t * 60.0 + n,
            Err(_) => return 0.0,
        }
    }
    t
}

/// Scrobble metadata of a queue item: primary artist only, album when known.
pub(super) fn track_of(vid: &str, x: &Value) -> Track {
    let artist = x["artists"][0]["name"].as_str().map(String::from).unwrap_or_else(|| {
        let a = song_sub(x);
        let a = a.split(" • ").next().unwrap_or("");
        a.split(", ").next().unwrap_or("").split(" & ").next().unwrap_or("").trim().to_string()
    });
    let album = x["album"]["name"].as_str().or(x["album"].as_str()).unwrap_or("").to_string();
    Track {
        video_id: vid.to_string(),
        title: x["title"].as_str().unwrap_or("").to_string(),
        artist,
        album,
        duration: parse_dur(x["duration"].as_str().unwrap_or("")),
    }
}

fn err_text(e: ErrCode) -> String {
    match e {
        ErrCode::Unavailable => tr("Last.fm indisponível nesta versão"),
        ErrCode::Network => tr("Sem conexão com o serviço; tentaremos de novo"),
        ErrCode::Auth => tr("Login recusado; conecte de novo"),
        ErrCode::Timeout => tr("A autorização no Last.fm expirou"),
        ErrCode::Other => tr("Algo deu errado no envio"),
    }
}

impl App {
    pub(super) fn scrobble_config(&self) {
        let on = self.settings.borrow()["scrobble"].as_bool().unwrap_or(false);
        self.ui.set_scrobble_on(on);
        self.ui.set_lastfm_available(sc::lastfm_available());
        self.scrobbler.borrow().set_enabled(on);
        self.scrobble_ui_sync();
    }

    pub fn set_scrobble(&self, on: bool) {
        self.set_setting("scrobble", json!(on));
        self.scrobble_config();
        log("scrobble-config", json!({ "on": on }));
    }

    pub fn lastfm_connect(&self) {
        if !sc::lastfm_available() {
            self.toast(&err_text(ErrCode::Unavailable));
            return;
        }
        self.ui.set_lastfm_busy(true);
        self.scrobbler.borrow().lastfm_connect();
    }

    pub fn lastfm_disconnect(&self) {
        self.scrobbler.borrow().lastfm_disconnect();
    }

    pub fn lb_connect(&self, token: String) {
        let token = token.trim().to_string();
        if token.is_empty() {
            return;
        }
        self.ui.set_lb_busy(true);
        self.scrobbler.borrow().lb_connect(token);
    }

    pub fn lb_disconnect(&self) {
        self.scrobbler.borrow().lb_disconnect();
    }

    /// Settings rows from the worker status (user names, waiting, pending, last error).
    pub(super) fn scrobble_ui_sync(&self) {
        let s = self.scrobbler.borrow().status();
        self.ui.set_lastfm_user(s.lastfm_user.clone().unwrap_or_default().into());
        self.ui.set_lastfm_busy(s.lastfm_authorizing);
        self.ui.set_lb_user(s.lb_user.clone().unwrap_or_default().into());
        let mut info = String::new();
        if s.pending > 0 {
            info = trf("{} envios na fila", &[&s.pending.to_string()]);
        }
        if let Some((_, e)) = s.last_error {
            if !info.is_empty() {
                info.push_str(" • ");
            }
            info.push_str(&err_text(e));
        }
        self.ui.set_scrobble_info(info.into());
    }

    pub(super) fn scrobble_event(&self, ev: AuthEvent) {
        match ev {
            AuthEvent::LastfmUrl(url) => {
                let ok = crate::os::open_url(&url);
                log("lastfm-auth-open", json!({ "ok": ok }));
                self.toast(&if ok { tr("Autorize o YTune no Last.fm e volte aqui") } else { tr("Não deu para abrir o navegador") });
            }
            AuthEvent::LastfmConnected(u) => self.toast(&trf("Last.fm conectado: {}", &[&u])),
            AuthEvent::LbConnected(u) => {
                self.ui.set_lb_busy(false);
                self.ui.set_lb_token("".into());
                self.toast(&trf("ListenBrainz conectado: {}", &[&u]));
            }
            AuthEvent::Failed(svc, e) => {
                if svc == Service::ListenBrainz {
                    self.ui.set_lb_busy(false);
                }
                let name = if svc == Service::Lastfm { "Last.fm" } else { "ListenBrainz" };
                self.toast(&format!("{name}: {}", err_text(e)));
            }
            AuthEvent::Disconnected(_) | AuthEvent::Status => {}
        }
        self.scrobble_ui_sync();
    }
}
