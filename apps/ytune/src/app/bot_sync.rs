// Discord bot history (Settings > Integrações): link with the bot's /vincular code, unlink, and
// show, copy or renew the recovery code. Recording and upload live in ytune_core::discord_sync (fed by the
// scrobble worker); this file only drives the settings rows.
use super::*;
use ytune_core::discord_sync::{self, LinkError};

fn link_err(e: LinkError) -> String {
    match e {
        LinkError::BadCode => tr("Código inválido ou expirado. Gere outro com /vincular"),
        LinkError::Conflict => tr("Essa conta do Discord já tem outro histórico"),
        LinkError::Network => tr("Sem conexão com o serviço; tentaremos de novo"),
        LinkError::Other => tr("Algo deu errado no envio"),
    }
}

impl App {
    /// Settings rows from the local link file (no network).
    pub(super) fn bot_ui_sync(&self) {
        let s = discord_sync::status();
        self.ui.set_bot_linked(s.linked);
        self.ui.set_bot_name(s.name.into());
        self.ui.set_bot_recovery(s.recovery.unwrap_or_default().into());
    }

    pub fn bot_link(&self, code: String) {
        let code = code.trim().to_string();
        let recovery = self.ui.get_bot_recover_in().trim().to_string();
        if code.is_empty() || self.ui.get_bot_busy() {
            return;
        }
        self.ui.set_bot_busy(true);
        std::thread::spawn(move || {
            let r = discord_sync::link_recover(&code, &recovery);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    a.ui.set_bot_busy(false);
                    match r {
                        Ok(l) => {
                            a.ui.set_bot_code("".into());
                            a.ui.set_bot_recover_in("".into());
                            // a new account's code is shown right away
                            a.ui.set_bot_recovery_shown(l.recovery_code.is_some());
                            a.toast(&tr("Discord vinculado"));
                            log("bot-link", json!({ "ok": true }));
                        }
                        Err(e) => a.toast(&format!("Discord: {}", link_err(e))),
                    }
                    a.bot_ui_sync();
                })
            });
        });
    }

    /// A new recovery code (the old one stops working), saved and shown.
    pub fn bot_recovery_new(&self) {
        if self.ui.get_bot_busy() {
            return;
        }
        self.ui.set_bot_busy(true);
        std::thread::spawn(move || {
            let r = discord_sync::new_recovery();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    a.ui.set_bot_busy(false);
                    match r {
                        Ok(_) => {
                            a.ui.set_bot_recovery_shown(true);
                            a.toast(&tr("Novo código de recuperação criado. O anterior não vale mais"));
                        }
                        Err(e) => a.toast(&format!("Discord: {}", link_err(e))),
                    }
                    a.bot_ui_sync();
                })
            });
        });
    }

    pub fn bot_recovery_copy(&self) {
        let code = self.ui.get_bot_recovery().to_string();
        self.toast(&if !code.is_empty() && set_clipboard(&code) { tr("Código copiado") } else { tr("Não deu para copiar o código") });
    }

    pub fn bot_unlink(&self) {
        discord_sync::unlink();
        self.ui.set_bot_recovery_shown(false);
        self.bot_ui_sync();
        self.toast(&tr("Discord desvinculado. Para apagar o histórico, use /apagar no bot"));
        log("bot-link", json!({ "ok": false }));
    }
}
