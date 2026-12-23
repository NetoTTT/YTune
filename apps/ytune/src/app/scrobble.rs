// Scrobbling (ListenBrainz): feeds the ytune_core worker and keeps the settings rows in sync.
use super::*;
use ytune_core::scrobble::{AuthEvent, ErrCode, Scrobbler, Service};
pub(super) use ytune_core::item::track_of;

/// Starts the worker; its events come back on the UI thread.
pub(super) fn start(on: bool) -> Scrobbler {
    Scrobbler::start(on, |ev| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.scrobble_event(ev)));
    })
}

fn err_text(e: ErrCode) -> String {
    match e {
        ErrCode::Network => tr("Sem conexão com o serviço; tentaremos de novo"),
        ErrCode::Auth => tr("Login recusado; conecte de novo"),
        ErrCode::Other => tr("Algo deu errado no envio"),
    }
}

impl App {
    pub(super) fn scrobble_config(&self) {
        let on = self.settings.borrow()["scrobble"].as_bool().unwrap_or(false);
        self.ui.set_scrobble_on(on);
        if let Some(s) = self.scrobbler.borrow().as_ref() {
            s.set_enabled(on);
        }
        self.scrobble_ui_sync();
        self.bot_ui_sync();
    }

    pub fn set_scrobble(&self, on: bool) {
        self.set_setting("scrobble", json!(on));
        self.scrobble_config();
        log("scrobble-config", json!({ "on": on }));
    }

    pub fn lb_connect(&self, token: String) {
        let token = token.trim().to_string();
        if token.is_empty() {
            return;
        }
        self.ui.set_lb_busy(true);
        if self.svc("scrobble", json!({ "op": "lb_connect", "token": token })) {
            return;
        }
        if let Some(s) = self.scrobbler.borrow().as_ref() {
            s.lb_connect(token);
        }
    }

    pub fn lb_open_site(&self) {
        if !crate::os::open_url("https://listenbrainz.org/settings/") {
            self.toast(&tr("Não deu para abrir o navegador"));
        }
    }

    pub fn lb_disconnect(&self) {
        if self.svc("scrobble", json!({ "op": "lb_disconnect" })) {
            return;
        }
        if let Some(s) = self.scrobbler.borrow().as_ref() {
            s.lb_disconnect();
        }
    }

    /// Settings rows from the worker status (user names, waiting, pending, last error).
    pub(super) fn scrobble_ui_sync(&self) {
        // client mode: the rows follow the service's status events (`scrobble_remote`)
        let Some(s) = self.scrobbler.borrow().as_ref().map(|s| s.status()) else { return };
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

    /// Client mode: a scrobble event of the service (ytune-service `integrations` payloads).
    pub(super) fn scrobble_remote(&self, d: &Value) {
        match d["k"].as_str().unwrap_or("") {
            "lb_ok" => self.scrobble_event(AuthEvent::LbConnected(d["name"].as_str().unwrap_or("").to_string())),
            "failed" => self.scrobble_event(AuthEvent::Failed(Service::ListenBrainz, ytune_service::integrations::code_of(d["code"].as_str().unwrap_or("")))),
            "status" => {
                self.ui.set_lb_user(d["lb"].as_str().unwrap_or("").into());
                let n = d["pending"].as_u64().unwrap_or(0);
                self.ui.set_scrobble_info(if n > 0 { trf("{} envios na fila", &[&n.to_string()]) } else { String::new() }.into());
            }
            _ => {}
        }
    }

    pub(super) fn scrobble_event(&self, ev: AuthEvent) {
        match ev {
            AuthEvent::LbConnected(u) => {
                self.ui.set_lb_busy(false);
                self.ui.set_lb_token("".into());
                // connecting is the opt-in: turn the master toggle on if it was off
                if !self.ui.get_scrobble_on() {
                    self.set_scrobble(true);
                }
                self.toast(&trf("ListenBrainz conectado: {}", &[&u]));
            }
            AuthEvent::Failed(_, e) => {
                self.ui.set_lb_busy(false);
                self.toast(&format!("ListenBrainz: {}", err_text(e)));
            }
            AuthEvent::Disconnected(_) | AuthEvent::Status => {}
        }
        self.scrobble_ui_sync();
    }
}
