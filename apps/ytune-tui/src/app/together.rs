// "Ouvir junto" in the TUI: mirrors the service's `session.together` part and turns the
// `:together` / `:suggest` commands and the overlay keys into `together_*` service commands
// (PROTOCOL.md "Listen together"). The room itself lives in the service; nothing here talks to the relay.
use super::*;
use crate::input::commands::TogetherArg;
use ratatui::crossterm::event::KeyCode;
use ytune_core::i18n::{tr, trf};

/// The service's `together` part, as the TUI shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Together {
    /// "none" | "host" | "guest"
    pub role: String,
    pub code: String,
    /// (name, is host)
    pub members: Vec<(String, bool)>,
    pub connected: bool,
    pub last_error: String,
    /// (from, vid, title): the host's incoming suggestions
    pub suggestions: Vec<(String, String, String)>,
    /// why the last room ended (empty while in one)
    pub status: String,
}

impl Together {
    pub fn from_part(d: &Value) -> Together {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let list = |k: &str| d[k].as_array().cloned().unwrap_or_default();
        Together {
            role: d["role"].as_str().filter(|r| !r.is_empty()).unwrap_or("none").to_string(),
            code: s(&d["code"]),
            members: list("members").iter().map(|m| (s(&m["name"]), m["host"] == true)).collect(),
            connected: d["connected"] == true,
            last_error: s(&d["last_error"]),
            suggestions: list("suggestions").iter().map(|x| (s(&x["from"]), s(&x["vid"]), s(&x["title"]))).collect(),
            status: s(&d["status"]),
        }
    }

    pub fn in_room(&self) -> bool {
        self.role == "host" || self.role == "guest"
    }

    pub fn host(&self) -> bool {
        self.role == "host"
    }

    /// A guest follows its host: the host owns the transport.
    pub fn following(&self) -> bool {
        self.role == "guest"
    }

    /// One status line: connecting, in the room, why it ended, or the link's error.
    pub fn status_line(&self) -> String {
        if !self.in_room() {
            return if self.status.is_empty() { tr("Fora de uma sala") } else { self.status.clone() };
        }
        if !self.last_error.is_empty() {
            return self.last_error.clone();
        }
        if !self.connected || self.code.is_empty() {
            return tr("Conectando…");
        }
        if self.host() {
            trf("Na sala como anfitrião · {} ouvindo", &[self.members.len().to_string().as_str()])
        } else {
            tr("Na sala: quem escolhe as músicas é o anfitrião")
        }
    }

    /// A member's name as shown (the relay may send none).
    pub fn member_label(name: &str, host: bool) -> String {
        let n = if name.trim().is_empty() { tr("Sem nome") } else { name.to_string() };
        if host { trf("{} (anfitrião)", &[n.as_str()]) } else { n }
    }
}

impl State {
    pub(super) fn mirror_together(&mut self, d: &Value) {
        if d.is_null() {
            return;
        }
        let t = Together::from_part(d);
        if let Overlay::Together(sel) = &mut self.overlay {
            *sel = (*sel).min(t.suggestions.len().saturating_sub(1));
        }
        self.together = t;
    }

    /// Listening together needs the background service (it holds the room).
    fn together_ok(&mut self) -> bool {
        if !self.remote {
            self.toast(tr("Ouvir junto precisa do serviço do YTune (ytune on)"));
            return false;
        }
        true
    }

    pub fn together(&mut self, a: TogetherArg) -> Vec<Effect> {
        if !self.together_ok() {
            return vec![];
        }
        match a {
            TogetherArg::Show => {
                self.overlay = Overlay::Together(0);
                vec![]
            }
            TogetherArg::Create => {
                self.overlay = Overlay::Together(0);
                self.rc("together_create", json!({ "name": self.account }))
            }
            TogetherArg::Join(code) => {
                let code = code.trim().to_uppercase();
                if !ytune_core::together::valid_code(&code) {
                    self.toast(tr("Código de sala inválido"));
                    return vec![];
                }
                self.overlay = Overlay::Together(0);
                self.rc("together_join", json!({ "code": code, "name": self.account }))
            }
            TogetherArg::Leave => {
                if !self.together.in_room() {
                    self.toast(tr("Fora de uma sala"));
                    return vec![];
                }
                self.rc("together_leave", json!({}))
            }
        }
    }

    /// `:suggest [id]`: a guest suggests the selected song (or that id) to the host.
    pub fn suggest(&mut self, id: Option<String>) -> Vec<Effect> {
        if !self.together_ok() {
            return vec![];
        }
        if !self.together.following() {
            self.toast(tr("Só convidados sugerem músicas"));
            return vec![];
        }
        let (vid, title) = match id {
            Some(id) => (id, String::new()),
            None => match self.selection().filter(|x| x["kind"] == "song" && x["videoId"].is_string()) {
                Some(x) => (x["videoId"].as_str().unwrap_or("").to_string(), x["title"].as_str().unwrap_or("").to_string()),
                None => {
                    self.toast(tr("Selecione uma música"));
                    return vec![];
                }
            },
        };
        self.rc("together_suggest", json!({ "vid": vid, "title": title }))
    }

    /// Keys of the "Ouvir junto" overlay.
    pub(super) fn together_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let Overlay::Together(sel) = self.overlay else { return vec![] };
        let n = self.together.suggestions.len();
        let host = self.together.host();
        let in_room = self.together.in_room();
        let picked = self.together.suggestions.get(sel).map(|s| s.1.clone());
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.overlay = Overlay::Together(sel.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.overlay = Overlay::Together((sel + 1).min(n.saturating_sub(1))),
            KeyCode::Enter | KeyCode::Char('a') if host => {
                if let Some(vid) = picked {
                    return self.rc("together_accept", json!({ "vid": vid }));
                }
            }
            KeyCode::Char('d') | KeyCode::Char('x') | KeyCode::Delete if host => {
                if let Some(vid) = picked {
                    return self.rc("together_dismiss", json!({ "vid": vid }));
                }
            }
            KeyCode::Char('c') if !in_room => return self.together(TogetherArg::Create),
            KeyCode::Char('e') if !in_room => {
                // "entrar": the command line, ready for the code
                let mut inp = TextInput::default();
                inp.set("together join ");
                self.overlay = Overlay::Palette(inp, 0);
            }
            KeyCode::Char('s') if self.together.following() => {
                self.overlay = Overlay::None;
                return self.suggest(None);
            }
            KeyCode::Char('l') if in_room => return self.together(TogetherArg::Leave),
            _ => self.overlay = Overlay::None,
        }
        vec![]
    }

    /// The overlay's key hints: (key, what it does).
    pub fn together_hints(&self) -> Vec<(&'static str, String)> {
        let t = &self.together;
        let mut v = vec![];
        if !t.in_room() {
            v.push(("c", tr("criar sala")));
            v.push(("e", tr("entrar com código")));
        }
        if t.host() && !t.suggestions.is_empty() {
            v.push(("Enter", tr("tocar a seguir")));
            v.push(("d", tr("descartar")));
        }
        if t.following() {
            v.push(("s", tr("sugerir a seleção")));
        }
        if t.in_room() {
            v.push(("l", tr("sair da sala")));
        }
        v.push(("Esc", tr("fechar")));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote() -> State {
        let (mut st, _) = State::new(Config::default(), None);
        st.remote = true;
        st
    }

    fn cmd(fx: &[Effect]) -> Option<Value> {
        fx.iter().find_map(|e| if let Effect::Remote(v) = e { Some(v.clone()) } else { None })
    }

    #[test]
    fn mirrors_the_part_and_says_where_it_stands() {
        let t = Together::from_part(&json!({ "role": "none", "code": "", "members": [], "connected": false, "last_error": "", "suggestions": [], "status": "" }));
        assert!(!t.in_room());
        assert_eq!(t.status_line(), tr("Fora de uma sala"));
        let t = Together::from_part(&json!({ "role": "host", "code": "", "members": [], "connected": false }));
        assert_eq!(t.status_line(), tr("Conectando…"));
        let t = Together::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true,
            "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "", "host": false }] }));
        assert!(t.following());
        assert_eq!(t.members, vec![("Ana".to_string(), true), (String::new(), false)]);
        assert_eq!(Together::member_label("", false), tr("Sem nome"));
        let t = Together::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": false, "last_error": "lost" }));
        assert_eq!(t.status_line(), "lost");
        let t = Together::from_part(&json!({ "role": "none", "status": "ended" }));
        assert_eq!(t.status_line(), "ended");
    }

    #[test]
    fn commands_go_to_the_service() {
        let mut st = remote();
        assert_eq!(cmd(&st.together(TogetherArg::Create)).unwrap()["cmd"], "together_create");
        assert!(matches!(st.overlay, Overlay::Together(_)));
        let j = cmd(&st.together(TogetherArg::Join("ab23xy".into()))).unwrap();
        assert_eq!((j["cmd"].as_str(), j["args"]["code"].as_str()), (Some("together_join"), Some("AB23XY")));
        assert!(st.together(TogetherArg::Join("AB01XY".into())).is_empty(), "bad alphabet");
        assert!(st.together(TogetherArg::Leave).is_empty(), "not in a room");
        // guest: suggest the selection or an id; a host cannot
        st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": { "role": "guest", "code": "AB23XY", "connected": true } } })));
        assert!(st.together.following());
        let s = cmd(&st.suggest(Some("ccccccccccc".into()))).unwrap();
        assert_eq!(s["args"]["vid"], "ccccccccccc");
        assert_eq!(cmd(&st.together(TogetherArg::Leave)).unwrap()["cmd"], "together_leave");
        // host: accepts / dismisses from the overlay
        st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": { "role": "host", "code": "AB23XY", "connected": true,
            "suggestions": [{ "from": "Bia", "vid": "s0000000000", "title": "Sug" }, { "from": "Bia", "vid": "s0000000001", "title": "Two" }] } } })));
        assert!(st.suggest(None).is_empty());
        st.overlay = Overlay::Together(0);
        st.together_key(KeyCode::Down);
        assert_eq!(cmd(&st.together_key(KeyCode::Enter)).unwrap()["args"]["vid"], "s0000000001");
        assert_eq!(cmd(&st.together_key(KeyCode::Char('d'))).unwrap()["cmd"], "together_dismiss");
    }

    #[test]
    fn local_mode_explains_it_needs_the_service() {
        let (mut st, _) = State::new(Config::default(), None);
        assert!(st.together(TogetherArg::Create).is_empty());
        assert!(st.toast.is_some());
    }
}
