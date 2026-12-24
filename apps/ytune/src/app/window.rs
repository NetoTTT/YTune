// Settings file, window and tray.
use super::*;

impl App {
    // ---------------- settings ----------------

    pub(super) fn save_settings(&self) {
        let (name, vol) = {
            let st = self.st.borrow();
            (PRESETS.get(st.theme).map(|p| p.0).unwrap_or("cover"), st.volume)
        };
        {
            let mut s = self.settings.borrow_mut();
            if !s.is_object() {
                *s = json!({});
            }
            s["theme_name"] = json!(name);
            s["volume"] = json!(vol);
        }
        self.write_settings();
    }

    pub(super) fn set_setting(&self, k: &str, v: Value) {
        {
            let mut s = self.settings.borrow_mut();
            if !s.is_object() {
                *s = json!({});
            }
            s[k] = v;
        }
        self.write_settings();
        if service::is_service_key(k) {
            self.push_service_config();
        }
    }

    /// Settings: minutes with nothing playing before the service's player sleeps (index into
    /// `service::IDLE_CHOICES`).
    pub fn set_idle(&self, i: i32) {
        let i = i.clamp(0, service::IDLE_CHOICES.len() as i32 - 1);
        self.ui.set_idle_index(i);
        self.set_setting("idle_minutes", json!(service::IDLE_CHOICES[i as usize]));
    }

    /// Atomic write (temp file + rename), UTF-8.
    pub(super) fn write_settings(&self) {
        let _ = std::fs::create_dir_all(data_dir());
        let p = data_dir().join("settings.json");
        let tmp = p.with_extension("json.tmp");
        let txt = serde_json::to_string_pretty(&*self.settings.borrow()).unwrap_or_default();
        if std::fs::write(&tmp, txt).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }

    // ---------------- window / tray ----------------

    pub fn show_window(&self) {
        let _ = self.ui.show();
        let w = self.ui.window();
        w.set_minimized(false);
        if let Some(h) = crate::player::hwnd_of(w) {
            crate::chrome::install(h);
            crate::chrome::activate(h);
        }
        log("window", json!({ "visible": true }));
    }

    /// A ytune://play?v=ID link (at startup or forwarded by a second copy): bring the window up and
    /// play the video with its radio, the same path a bare id from the test driver takes.
    pub fn open_link(self: &Rc<Self>, id: String) {
        log("deep-link", json!({ "videoId": id }));
        self.close_mini("show");
        self.show_window();
        self.start_radio(json!({ "kind": "song", "videoId": id, "title": id }));
    }

    pub fn tray_cmd(self: &Rc<Self>, c: TrayCmd) {
        log("tray", json!({ "cmd": format!("{c:?}") }));
        match c {
            TrayCmd::Show => {
                self.close_mini("show");
                self.show_window()
            }
            TrayCmd::Mini(anchor) => self.toggle_mini(anchor),
            TrayCmd::Toggle => self.toggle(),
            TrayCmd::Next => self.step(1),
            TrayCmd::Prev => self.prev(),
            TrayCmd::Together => {
                self.close_mini("show");
                self.show_window();
                if !service::client() {
                    // local mode: the room lives in the background service (the page says so too)
                    self.toast(&tr("Ouvir junto precisa do serviço do YTune"));
                }
                self.open_together();
            }
            TrayCmd::Quit => quit(),
        }
    }
}
