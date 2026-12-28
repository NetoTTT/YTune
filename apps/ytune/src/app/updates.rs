// Updates (check on click, install on click).
use super::*;

impl App {
    /// --update-url=... (tests) > settings "update_url" > the GitHub release default.
    pub(super) fn update_url(&self) -> String {
        let a = arg("update-url", "");
        if !a.is_empty() {
            return a;
        }
        self.settings.borrow()["update_url"].as_str().filter(|s| !s.is_empty()).unwrap_or(crate::updater::DEFAULT_URL).to_string()
    }

    pub(super) fn upd_agent() -> ureq::Agent {
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).build().into()
    }

    /// Background check (start + every 6 h): silent unless a new version exists.
    pub(super) fn update_auto(&self) {
        // diagnostic builds never update on their own: the normal release would silently drop the
        // diagnostic log (see docs/src/dev/diag.md)
        if ytune_core::diag::is_diag_build() {
            return;
        }
        if self.ui.get_upd_state() >= 3 {
            return;
        }
        AUTO_CHECK.with(|q| q.set(true));
        self.update_check();
    }

    pub fn update_check(&self) {
        if ytune_core::diag::is_diag_build() {
            self.ui.set_upd_state(2);
            self.ui.set_upd_text(tr("Versão de diagnóstico: atualize manualmente").into());
            return;
        }
        self.ui.set_upd_state(1);
        self.ui.set_upd_text(tr("Procurando…").into());
        let url = self.update_url();
        log("update-check", json!({ "url": url, "local": crate::updater::VERSION, "pubkey": !crate::updater::pubkey().is_empty() }));
        std::thread::spawn(move || {
            let r = crate::updater::check(&Self::upd_agent(), &url);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.update_checked(r)));
        });
    }

    pub(super) fn update_checked(&self, r: Result<Option<crate::updater::Update>, String>) {
        let quiet = AUTO_CHECK.with(|q| q.replace(false));
        if quiet && !matches!(r, Ok(Some(_))) {
            // background check with nothing new (or offline): leave Settings as it was
            self.ui.set_upd_state(0);
            self.ui.set_upd_text("".into());
            return;
        }
        match r {
            Ok(Some(u)) => {
                if quiet {
                    self.toast(&trf("YTune Lite {} disponível: Configurações › Sobre", &[&u.version]));
                }
                log("update-found", json!({ "version": u.version, "url": u.url, "signed": !u.signature.is_empty() }));
                if ytune_core::diag::on() {
                    diag::update("found", None);
                }
                let notes = u.notes.lines().next().unwrap_or("").trim().to_string();
                self.ui.set_upd_text(if notes.is_empty() { trf("Versão {} disponível", &[&u.version]) } else { trf("Versão {} disponível: {}", &[&u.version, &notes]) }.into());
                self.ui.set_upd_state(3);
                PENDING_UPDATE.with(|p| *p.borrow_mut() = Some(u));
            }
            Ok(None) => {
                log("update-none", json!({}));
                self.ui.set_upd_text(trf("Você já está na versão mais recente ({})", &[crate::updater::VERSION]).into());
                self.ui.set_upd_state(2);
            }
            Err(e) => {
                log("update-error", json!({ "stage": "check", "e": ytune_core::diag::redact::mask_str(&e).unwrap_or_else(|| e.clone()) }));
                if ytune_core::diag::on() {
                    diag::update("check-error", None);
                }
                self.ui.set_upd_text(trf("Não deu para procurar: {}", &[&e]).into());
                self.ui.set_upd_state(5);
            }
        }
    }

    pub fn update_install(&self) {
        if crate::os::INSTALLS_UPDATES {
            self.update_download();
        } else {
            self.update_open_page();
        }
    }

    /// Linux: no installer; the download page opens in the browser and the update stays offered.
    fn update_open_page(&self) {
        let Some(url) = PENDING_UPDATE.with(|p| p.borrow().as_ref().map(|u| u.url.clone())) else { return };
        let ok = crate::os::open_url(&url);
        log("update-open", json!({ "url": url, "ok": ok }));
        if !ok {
            self.toast(&tr("Não deu para abrir o navegador"));
        }
    }

    /// Windows: downloads the signed installer, checks it and runs it, then quits.
    fn update_download(&self) {
        let Some(u) = PENDING_UPDATE.with(|p| p.borrow_mut().take()) else { return };
        self.ui.set_upd_state(4);
        self.ui.set_upd_text(trf("Baixando a versão {} e conferindo a assinatura…", &[&u.version]).into());
        log("update-install", json!({ "version": u.version }));
        let fresh = crate::updater::just_released(&u.version);
        std::thread::spawn(move || {
            let r = crate::updater::download(&Self::upd_agent(), &u, crate::updater::pubkey());
            if let Ok(p) = &r {
                // no local paths in the log (the user name is in them)
                let p = ytune_core::diag::redact::path(p);
                let _ = slint::invoke_from_event_loop(move || log("update-verified", json!({ "path": p }))); // diag-ok: redact::path
            }
            // The service may run from this very executable (`ytune-lite service`): it saves its
            // playback state and stops before the installer replaces the files; the relaunched app
            // starts it again and it resumes there. A service that will not stop is left to the
            // installer (it closes running copies), so the update still goes ahead.
            if r.is_ok() {
                let st = ytune_service::client::stop_for_update(&ytune_service::ipc::endpoint());
                let st = st.map_err(|e| e.to_string());
                let _ = slint::invoke_from_event_loop(move || log("update-service", json!({ "stopped": st })));
            }
            // Spawning can block (AV scan of a fresh exe): keep it off the UI thread.
            let r = r.and_then(|p| crate::updater::launch(&p).map(|_| p));
            let _ = slint::invoke_from_event_loop(move || with_app(|a| match r {
                Ok(p) => {
                    log("update-launch", json!({ "path": ytune_core::diag::redact::path(&p) }));
                    if ytune_core::diag::on() {
                        diag::update("launch", Some(p.as_path()));
                    }
                    quit_as(true);
                }
                Err(e) => {
                    log("update-error", json!({ "stage": "install", "e": ytune_core::diag::redact::mask_str(&e).unwrap_or_else(|| e.clone()) }));
                    if ytune_core::diag::on() {
                        diag::update("install-error", None);
                    }
                    // a 404 right after a release: the friendly message alone, not "refused"
                    let text = if e == fresh { e } else { trf("Atualização recusada: {}", &[&e]) };
                    a.ui.set_upd_text(text.into());
                    a.ui.set_upd_state(5);
                }
            }));
        });
    }
}
