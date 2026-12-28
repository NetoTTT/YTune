// Other settings.
use super::*;

impl App {
    // ---------------- other settings ----------------

    pub fn set_prefer_video(&self, v: bool) {
        self.st.borrow_mut().prefer_video = v;
        self.ui.set_prefer_video(v);
        self.set_setting("prefer_video", json!(v));
        log("prefer", json!({ "video": v }));
    }

    /// "Pular músicas feitas com IA": the service skips them when the queue / radio reaches one.
    pub fn set_skip_ai(&self, on: bool) {
        self.ui.set_skip_ai(on);
        self.set_setting("skip_ai", json!(on));
        log("skip-ai", json!({ "on": on }));
    }

    /// "Detectar músicas feitas com IA (alpha)": the service checks each track (off = no requests,
    /// no badge, no skip). Off forgets the ids found.
    pub fn set_ai_scan(&self, on: bool) {
        self.ui.set_ai_scan(on);
        self.st.borrow_mut().ai_scan = on;
        if !on {
            self.st.borrow_mut().ai_ids.clear();
            self.ui.set_now_ai(false);
        }
        self.set_setting("ai_scan", json!(on));
        self.refresh_queue_ai();
        log("ai-scan", json!({ "on": on }));
    }

    /// "Enviar músicas locais para as integrações": the service sends (or not) tagged local songs to
    /// Discord, ListenBrainz and the bot history.
    pub fn set_local_share(&self, on: bool) {
        self.ui.set_local_share(on);
        self.set_setting("local_share", json!(on));
        log("local-share", json!({ "on": on }));
    }

    /// "Buscar capas de músicas locais na internet": here (the covers shown) and in the service
    /// (Discord's).
    pub fn set_local_art(&self, on: bool) {
        self.ui.set_local_art(on);
        ytune_service::local::set_online_art(on);
        self.set_setting("local_art", json!(on));
        log("local-art", json!({ "on": on }));
    }

    /// "Mostrar minhas curtidas na sala": the service stops (or starts) sharing them (v5).
    pub fn set_room_likes(&self, on: bool) {
        self.ui.set_room_likes(on);
        self.set_setting("room_likes", json!(on));
        log("room-likes", json!({ "on": on }));
    }

    /// "Buscar letras em outras fontes": LRCLIB when YouTube Music has no lyrics (off = YTM only).
    pub fn set_lyrics_fallback(self: &Rc<Self>, on: bool) {
        self.ui.set_lyrics_fallback(on);
        self.set_setting("lyrics_fallback", json!(on));
        log("lyrics-fallback", json!({ "on": on }));
        // the open tab follows the new choice
        self.lyr.borrow_mut().vid.clear();
        if self.ui.get_np_tab() == 1 {
            self.load_lyrics();
        }
    }

    pub fn set_hotkeys(&self, on: bool) {
        self.ui.set_hotkeys(on);
        self.set_setting("hotkeys", json!(on));
        self.hk_stop();
    }

    /// Registers the current combinations (or none when the shortcuts are off).
    pub(super) fn hk_apply(&self) {
        // pressed shortcuts arrive on the shortcut thread: hop to the UI thread
        hk::on_press(|name| {
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.hotkey(name)));
        });
        hk::apply(self.ui.get_hotkeys(), *self.hk_keys.borrow());
    }

    pub(super) fn hk_show(&self) {
        let rows: Vec<crate::HkRow> = self.hk_keys.borrow().iter().map(|c| crate::HkRow {
            keys: Rc::new(VecModel::from(c.parts().into_iter().map(SharedString::from).collect::<Vec<_>>())).into(),
        }).collect();
        self.ui.set_hk_rows(Rc::new(VecModel::from(rows)).into());
    }

    /// Alterar: records the next combination for row i (again = cancel). Our keys are released while
    /// recording, so pressing one of them reaches the field instead of playing/skipping.
    pub fn hk_edit(&self, i: i32) {
        if self.ui.get_hk_rec() == i {
            return self.hk_stop();
        }
        hk::apply(false, *self.hk_keys.borrow());
        self.ui.set_hk_err("".into());
        self.ui.set_hk_rec(i);
    }

    pub(super) fn hk_stop(&self) {
        self.ui.set_hk_rec(-1);
        self.ui.set_hk_err("".into());
        self.hk_apply();
    }

    /// A key pressed while recording. Rules: Ctrl or Alt is required (Shift alone would steal typed
    /// capitals), two special keys unless the key is F1-F12 (Ctrl+C, Alt+F4... belong to other programs),
    /// not used by another action here, and free in Windows (another program may hold it).
    pub fn hk_key(&self, text: &str, ctrl: bool, alt: bool, shift: bool) {
        let i = self.ui.get_hk_rec();
        if i < 0 {
            return;
        }
        let i = i as usize;
        if text == "\u{1b}" {
            return self.hk_stop();
        }
        // a modifier on its own: keep waiting for the key
        if matches!(text, "\u{10}" | "\u{11}" | "\u{12}" | "\u{13}" | "\u{17}" | "\u{18}") {
            return;
        }
        let Some(vk) = hk::vk_of(text) else {
            return self.ui.set_hk_err(tr("Essa tecla não pode ser usada; tente uma letra, número, seta ou F1-F12").into());
        };
        let c = hk::Combo { ctrl, alt, shift, vk };
        let fkey = (0x70..=0x7B).contains(&vk);
        let mods = ctrl as u8 + alt as u8 + shift as u8;
        let err = if !ctrl && !alt {
            tr("Use Ctrl ou Alt no atalho")
        } else if mods < 2 && !fkey {
            tr("Use duas teclas especiais (como Ctrl+Alt ou Ctrl+Shift) para não tomar atalhos de outros programas")
        } else if let Some(j) = self.hk_keys.borrow().iter().position(|k| *k == c).filter(|j| *j != i) {
            trf("Já é o atalho de \"{}\"", &[&tr(HK_LABELS[j])])
        } else if hk::taken_by_desktop(c) {
            trf("{} já é um atalho da área de trabalho", &[&c.parts().join("+")])
        } else if !hk::is_free(c, i) {
            if cfg!(windows) {
                trf("{} já é usado por outro programa ou pelo Windows", &[&c.parts().join("+")])
            } else {
                trf("{} já é usado por outro programa", &[&c.parts().join("+")])
            }
        } else {
            String::new()
        };
        log("hotkey-set", json!({ "row": i, "keys": c.parts(), "err": err }));
        if !err.is_empty() {
            return self.ui.set_hk_err(err.into());
        }
        self.hk_keys.borrow_mut()[i] = c;
        self.hk_save();
        self.hk_show();
        self.hk_stop();
    }

    pub fn hk_reset(&self) {
        *self.hk_keys.borrow_mut() = hk::DEFAULTS;
        self.hk_save();
        self.hk_show();
        self.hk_stop();
    }

    pub(super) fn hk_save(&self) {
        let v: Vec<Value> = self.hk_keys.borrow().iter().map(|k| json!([k.ctrl, k.alt, k.shift, k.vk])).collect();
        self.set_setting("hotkey_keys", json!(v));
    }

    /// A global shortcut (see hotkeys.rs) arrived.
    pub fn hotkey(self: &Rc<Self>, name: &str) {
        log("hotkey", json!({ "k": name }));
        match name {
            "toggle" => self.toggle(),
            "next" => self.step(1),
            "prev" => self.prev(),
            "like" => self.like(),
            _ => {}
        }
    }

    pub fn set_autostart(&self, on: bool) {
        let ok = set_autostart(on);
        let now = autostart_on();
        self.ui.set_autostart(now);
        self.set_setting("autostart", json!(now));
        log("autostart", json!({ "want": on, "ok": ok, "now": now }));
        if now != on {
            self.toast(&tr(if cfg!(windows) { "Não deu para mudar o início com o Windows." } else { "Não deu para mudar o início com o sistema." }));
        }
    }

    /// "Continuar tocando ao sair" (client mode): quitting leaves the service playing.
    pub fn set_keep_playing(&self, on: bool) {
        self.ui.set_keep_playing(on);
        self.set_setting(service::KEEP_PLAYING_KEY, json!(on));
    }

    pub fn set_gpu_off(&self, on: bool) {
        self.ui.set_gpu_off(on);
        self.ui.set_gpu_restart(on != pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed));
        self.set_setting("player_gpu_off", json!(on));
        log("gpu", json!({ "off": on, "running_off": pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed) }));
    }

    /// "Log de diagnóstico" (diag build only): writes diagnostic.json; the writer follows it at the
    /// next start.
    pub fn set_diag(&self, on: bool) {
        if !ytune_core::diag::is_diag_build() {
            return;
        }
        match ytune_core::diag::flag::set_enabled(on) {
            Ok(_) => {
                self.ui.set_diag_on(on);
                self.ui.set_diag_text(tr("Vale a partir da próxima abertura do YTune.").into());
            }
            Err(_) => self.toast(&tr("Não deu para salvar a configuração")),
        }
        log("diag-switch", json!({ "on": on }));
    }

    /// "Exportar log de diagnóstico": the zip is built off the UI thread, then the folder opens.
    pub fn diag_export(&self) {
        if !ytune_core::diag::is_diag_build() || self.ui.get_diag_busy() {
            return;
        }
        self.ui.set_diag_busy(true);
        std::thread::spawn(|| {
            let r = ytune_core::diag::export::export("lite", crate::updater::VERSION, &[], None);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    a.ui.set_diag_busy(false);
                    match r {
                        Ok(x) => {
                            let p = x.path.display().to_string();
                            a.ui.set_diag_text(trf("Salvo em {}", &[&p]).into());
                            ytune_core::diag::export::reveal(&x.path);
                        }
                        Err(_) => a.ui.set_diag_text(tr("Não deu para criar o arquivo de diagnóstico").into()),
                    }
                })
            });
        });
    }
}
