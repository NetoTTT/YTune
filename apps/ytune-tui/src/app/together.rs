// "Ouvir junto" in the TUI: mirrors the service's `session.together` part (parsed by
// `ytune_core::together::RoomView`) into the "Ouvir junto" screen, and turns the `:together` /
// `:send` commands, the screen's keys and the "send to the room" key in track lists into
// `together_*` service commands (PROTOCOL.md "Listen together"). The room itself lives in the
// service; nothing here talks to the relay.
use super::*;
use crate::input::commands::TogetherArg;
use crate::input::keymap::Action;
use ratatui::crossterm::event::KeyCode;
use std::ops::Deref;
use ytune_core::i18n::{tr, trf};
use ytune_core::together::{Entry, RoomView};

/// The service's `together` part, as the TUI shows it, and the screen's cursor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Together {
    pub room: RoomView,
    /// cursor in the screen's list (the room queue in "requests" mode, else the suggestions)
    pub sel: usize,
    /// host: the member the DJ key acts on (index in `members`, guests only)
    pub msel: usize,
}

/// A click area on the "Ouvir junto" screen: a button or a rule line (the screen key it stands
/// for), a member row (host: picks that guest for the DJ button) or the send button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TogetherHit {
    Key(char),
    Member(usize),
    Send,
    /// the room code: copied
    Code,
}

/// The "play now, play next or add to the queue" prompt of the host or a DJ in a room: the
/// clicked song or list, and the command the click meant (`orig`, replayed by "play now").
#[derive(Debug)]
pub struct Pick {
    pub x: Value,
    pub title: String,
    pub orig: (String, Value),
    /// "Tocar em seguida" offered ("host" mode); else the add goes to the room queue
    pub next: bool,
}

impl Pick {
    /// The choices in key order: (key, `how`, label).
    pub fn choices(&self) -> Vec<(char, &'static str, String)> {
        use ytune_core::i18n::tr;
        if self.next {
            vec![('1', "now", tr("Tocar agora")), ('2', "next", tr("Tocar em seguida")), ('3', "queue", tr("Adicionar à fila"))]
        } else {
            vec![('1', "now", tr("Tocar agora")), ('2', "queue", tr("Adicionar à fila da sala"))]
        }
    }
}

impl Deref for Together {
    type Target = RoomView;
    fn deref(&self) -> &RoomView {
        &self.room
    }
}

/// The compact "who liked it" mark after a room row's artist (v5): "♥2", or "" when nobody did.
pub fn like_mark(t: &RoomView, vid: &str, heart: &str) -> String {
    let n = t.likers(vid).len();
    if n == 0 { String::new() } else { format!("{heart}{n}") }
}

impl Together {
    pub fn from_part(d: &Value) -> Together {
        Together { room: RoomView::from_part(d), sel: 0, msel: 0 }
    }

    /// The list the screen's cursor moves in.
    pub fn list(&self) -> &[Entry] {
        if self.requests() { &self.room_queue } else { &self.suggestions }
    }

    /// The guests (index in `members`) the host can make DJ.
    pub fn guests(&self) -> Vec<usize> {
        self.members.iter().enumerate().filter(|(_, (id, _, host))| !*host && *id != self.me).map(|(i, _)| i).collect()
    }

    /// The member the DJ key acts on: the guest at `msel`, else the first guest.
    pub fn picked_member(&self) -> Option<usize> {
        let g = self.guests();
        g.iter().copied().find(|i| *i == self.msel).or_else(|| g.first().copied())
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
            tr("Conectado")
        }
    }

    /// A member's name as shown (the relay may send none).
    pub fn member_label(name: &str, host: bool) -> String {
        let n = if name.trim().is_empty() { tr("Sem nome") } else { name.to_string() };
        if host { trf("{} (anfitrião)", &[n.as_str()]) } else { n }
    }

    /// Who sent an entry, as shown ("Você" for this member).
    pub fn sender(&self, e: &Entry) -> String {
        if !self.me.is_empty() && e.by == self.me {
            tr("Você")
        } else if e.from.trim().is_empty() {
            tr("Sem nome")
        } else {
            e.from.clone()
        }
    }
}

impl State {
    pub(super) fn mirror_together(&mut self, d: &Value) {
        if d.is_null() {
            return;
        }
        let mut t = Together::from_part(d);
        t.sel = self.together.sel.min(t.list().len().saturating_sub(1));
        t.msel = self.together.msel;
        self.together = t;
    }

    /// The "Ouvir junto" screen has the keys (its own keys win over the keymap there).
    pub(super) fn on_together_screen(&self) -> bool {
        self.focus == Focus::Main && self.screen == Screen::Together && self.pages.is_empty() && self.view == View::Browse
    }

    /// Listening together needs the background service (it holds the room).
    fn together_ok(&mut self) -> bool {
        if !self.remote {
            self.toast(tr("Ouvir junto precisa do serviço do YTune (ytune on)"));
            return false;
        }
        true
    }

    /// Opens the "Ouvir junto" screen.
    fn show_together(&mut self) -> Vec<Effect> {
        let mut fx = self.go_screen(Screen::Together);
        fx.extend(self.set_focus(Focus::Main));
        fx
    }

    pub fn together(&mut self, a: TogetherArg) -> Vec<Effect> {
        if !self.together_ok() {
            return vec![];
        }
        match a {
            TogetherArg::Show => self.show_together(),
            TogetherArg::Create => {
                let mut fx = self.show_together();
                fx.extend(self.rc("together_create", json!({ "name": self.account })));
                fx
            }
            TogetherArg::Join(code) => {
                let code = code.trim().to_uppercase();
                if !ytune_core::together::valid_code(&code) {
                    self.toast(tr("Código de sala inválido"));
                    return vec![];
                }
                let mut fx = self.show_together();
                fx.extend(self.rc("together_join", json!({ "code": code, "name": self.account })));
                fx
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

    /// `:send [id]` and the track lists' key: sends the selected song (or that id) to the room.
    pub fn send_to_room(&mut self, id: Option<String>) -> Vec<Effect> {
        if !self.together_ok() {
            return vec![];
        }
        if !self.together.can_send {
            self.toast(if self.together.in_room() { tr("A sala não está aceitando envios agora") } else { tr("Fora de uma sala") });
            return vec![];
        }
        // on the "Ouvir junto" screen (no track list there): the playing song
        let picked = self.selection().or_else(|| if self.screen == Screen::Together && self.pages.is_empty() { self.queue.current().cloned() } else { None });
        if id.is_none() && picked.as_ref().is_some_and(ytune_core::item::is_local) {
            return self.youtube_only();
        }
        let args = match id {
            Some(id) => json!({ "vid": id }),
            None => match picked.and_then(|x| ytune_core::together::send_args(&x)) {
                Some(a) => a,
                None => {
                    self.toast(tr("Selecione uma música"));
                    return vec![];
                }
            },
        };
        let title = args["title"].as_str().unwrap_or("").to_string();
        self.toast(if title.is_empty() { tr("Enviada para a sala") } else { trf("\"{}\" enviada para a sala", &[title.as_str()]) });
        self.rc("together_send", args)
    }

    /// The host or a DJ clicked a song or a list in a room: ask play now, play next or add to the
    /// queue (`cmd` / `args`: what the click meant, replayed by "play now").
    pub(super) fn ask_pick(&mut self, x: Value, cmd: &str, args: Value) -> Vec<Effect> {
        let title = crate::model::clean_text(x["title"].as_str().unwrap_or(""));
        let next = self.together.pick_offers_next();
        self.overlay = Overlay::Pick(Pick { x, title, orig: (cmd.to_string(), args), next });
        vec![]
    }

    /// The prompt's answer (`how`: now / next / queue) as the service command.
    pub(super) fn pick_answer(&mut self, p: &Pick, how: &str) -> Vec<Effect> {
        let orig = Some((p.orig.0.as_str(), &p.orig.1)).filter(|_| how == "now");
        self.rc("together_host_pick", ytune_core::together::pick_args(&p.x, how, orig))
    }

    /// Host: grants or revokes the DJ role of the selected guest.
    fn toggle_dj(&mut self) -> Vec<Effect> {
        let Some(i) = self.together.picked_member() else {
            self.toast(tr("Nenhum convidado na sala"));
            return vec![];
        };
        let id = self.together.members[i].0.clone();
        let on = !self.together.is_dj(&id);
        self.rc("together_dj", ytune_core::together::dj_args(&id, on))
    }

    /// The host changes one room rule; the others keep their value.
    fn together_settings(&mut self, k: &str, v: Value) -> Vec<Effect> {
        if !self.together.host() {
            self.toast(tr("Só o anfitrião muda as regras da sala."));
            return vec![];
        }
        self.rc("together_settings", json!({ k: v }))
    }

    /// Keys on the "Ouvir junto" screen: raw keys first (create, join, leave, the host's rules),
    /// None leaves the key to the keymap.
    pub(super) fn together_raw_key(&mut self, code: KeyCode) -> Option<Vec<Effect>> {
        let t = &self.together;
        let (in_room, host, edits) = (t.in_room(), t.host(), t.edits_room_queue());
        Some(match code {
            KeyCode::Char('c') if !in_room => self.together(TogetherArg::Create),
            KeyCode::Char('e') if !in_room => {
                // "entrar": the command line, ready for the code
                let mut inp = TextInput::default();
                inp.set("together join ");
                self.overlay = Overlay::Palette(inp, 0);
                vec![]
            }
            KeyCode::Char('x') if in_room => self.together(TogetherArg::Leave),
            KeyCode::Char('M') if in_room => {
                let m = if self.together.requests() { "host" } else { "requests" };
                self.together_settings("mode", json!(m))
            }
            KeyCode::Char('A') if in_room => {
                let v = !self.together.settings.accept_sends;
                self.together_settings("accept_sends", json!(v))
            }
            KeyCode::Char('P') if in_room && !self.together.requests() => {
                let v = !self.together.settings.auto_play;
                self.together_settings("auto_play", json!(v))
            }
            KeyCode::Char('u') if host => {
                let g = self.together.guests();
                if let Some(cur) = self.together.picked_member() {
                    let at = g.iter().position(|i| *i == cur).unwrap_or(0);
                    self.together.msel = g[(at + 1) % g.len()];
                }
                vec![]
            }
            KeyCode::Char('D') if host => self.toggle_dj(),
            KeyCode::Char('C') if edits && self.together.requests() && !self.together.room_queue.is_empty() => {
                self.rc("together_queue_op", json!({ "op": "clear", "id": "" }))
            }
            KeyCode::Char('a') if host && !self.together.requests() => return self.together_action(&Action::Open),
            _ => return None,
        })
    }

    /// Keymap actions on the "Ouvir junto" screen (moves, accept, remove, reorder); None leaves
    /// the action to the usual handling (Tab, screens, playback keys, …).
    pub(super) fn together_action(&mut self, a: &Action) -> Option<Vec<Effect>> {
        let n = self.together.list().len();
        let sel = self.together.sel.min(n.saturating_sub(1));
        let id = self.together.list().get(sel).map(|e| e.id.clone());
        let host = self.together.host();
        let edits = self.together.edits_room_queue();
        let requests = self.together.requests();
        let step = |d: isize| (sel as isize + d).clamp(0, n.saturating_sub(1) as isize) as usize;
        match a {
            Action::Up | Action::HalfUp | Action::PageUp => self.together.sel = step(-1),
            Action::Down | Action::HalfDown | Action::PageDown => self.together.sel = step(1),
            Action::Top => self.together.sel = 0,
            Action::Bottom => self.together.sel = n.saturating_sub(1),
            Action::Open if host && !requests => return Some(id.map(|id| self.rc("together_accept", json!({ "id": id }))).unwrap_or_default()),
            // the host or a DJ plays a room queue entry now (v4)
            Action::Open if edits && requests => {
                let Some(e) = self.together.list().get(sel).cloned() else { return Some(vec![]) };
                return Some(self.rc("together_jump", ytune_core::together::jump_args(&e.vid, &e.id)));
            }
            Action::Remove if host || (edits && requests) => {
                let Some(id) = id else { return Some(vec![]) };
                return Some(if requests {
                    self.rc("together_queue_op", json!({ "op": "remove", "id": id }))
                } else {
                    self.rc("together_dismiss", json!({ "id": id }))
                });
            }
            Action::MoveUp | Action::MoveDown if edits && requests => {
                let Some(id) = id else { return Some(vec![]) };
                let to = step(if *a == Action::MoveUp { -1 } else { 1 });
                if to == sel {
                    return Some(vec![]);
                }
                self.together.sel = to;
                return Some(self.rc("together_queue_op", json!({ "op": "move", "id": id, "to": to })));
            }
            Action::Open | Action::Remove | Action::MoveUp | Action::MoveDown => return Some(vec![]),
            _ => return None,
        }
        Some(vec![])
    }

    /// A click on the screen's buttons, rule lines or member rows.
    pub(super) fn together_click(&mut self, h: TogetherHit) -> Vec<Effect> {
        self.focus = Focus::Main;
        match h {
            TogetherHit::Key(c) => self.together_raw_key(KeyCode::Char(c)).unwrap_or_default(),
            TogetherHit::Member(i) => {
                if self.together.host() && self.together.guests().contains(&i) {
                    self.together.msel = i;
                }
                vec![]
            }
            TogetherHit::Send => self.send_to_room(None),
            TogetherHit::Code => {
                let code = self.together.code.clone();
                if code.is_empty() {
                    return vec![];
                }
                self.toast(ytune_core::i18n::trf("Código copiado: {}", &[code.as_str()]));
                vec![Effect::Clipboard(code)]
            }
        }
    }

    /// The screen's key hints: (key, what it does).
    pub fn together_hints(&self) -> Vec<(&'static str, String)> {
        let t = &self.together;
        let mut v = vec![];
        if !t.in_room() {
            v.push(("c", tr("criar sala")));
            v.push(("e", tr("entrar com código")));
            return v;
        }
        if t.host() && !t.guests().is_empty() {
            v.push(("u", tr("escolher membro")));
            v.push(("D", tr("DJ (dar / tirar)")));
        }
        if t.host() {
            v.push(("M", tr("modo")));
            v.push(("A", tr("aceitar envios")));
            if !t.requests() {
                v.push(("P", tr("tocar sugestões automaticamente")));
                if !t.suggestions.is_empty() {
                    v.push(("Enter", tr("tocar a seguir")));
                    v.push(("d", tr("descartar")));
                }
            }
        }
        if t.edits_room_queue() && t.requests() && !t.room_queue.is_empty() {
            v.push(("Enter", tr("tocar agora")));
            v.push(("d", tr("remover")));
            v.push(("J/K", tr("mover")));
            v.push(("C", tr("limpar fila")));
        }
        if t.dj() && t.can_control {
            v.push(("Espaço/n/p", tr("controlar a música")));
        }
        if t.can_send {
            v.push(("t", if t.dj() && t.can_control { tr("adicionar à fila da sala (nas listas)") } else { tr("enviar a música selecionada (nas listas)") }));
        }
        v.push(("x", tr("sair da sala")));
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

    fn session(st: &mut State, t: Value) {
        st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": t } })));
    }

    #[test]
    fn mirrors_the_part_and_says_where_it_stands() {
        let t = Together::from_part(&json!({ "role": "none", "code": "", "members": [], "connected": false, "last_error": "", "suggestions": [], "status": "" }));
        assert!(!t.in_room());
        assert_eq!(t.status_line(), tr("Fora de uma sala"));
        let t = Together::from_part(&json!({ "role": "host", "code": "", "members": [], "connected": false }));
        assert_eq!(t.status_line(), tr("Conectando…"));
        let t = Together::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2",
            "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "", "host": false }],
            "settings": { "mode": "requests" }, "room_queue": [{ "id": "q1", "vid": "a0000000000", "by": "2", "from": "Bia" }] }));
        assert!(t.following() && t.requests());
        assert_eq!(t.members[0], ("1".to_string(), "Ana".to_string(), true));
        assert_eq!(t.sender(&t.room_queue[0]), tr("Você"));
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
        assert_eq!(st.screen, Screen::Together);
        let j = cmd(&st.together(TogetherArg::Join("ab23xy".into()))).unwrap();
        assert_eq!((j["cmd"].as_str(), j["args"]["code"].as_str()), (Some("together_join"), Some("AB23XY")));
        assert!(st.together(TogetherArg::Join("AB01XY".into())).is_empty(), "bad alphabet");
        assert!(st.together(TogetherArg::Leave).is_empty(), "not in a room");
        assert!(st.send_to_room(Some("ccccccccccc".into())).is_empty(), "not in a room: nothing to send to");
        // guest of a room that takes sends: sends an id or the selection
        session(&mut st, json!({ "role": "guest", "code": "AB23XY", "connected": true, "can_send": true }));
        let s = cmd(&st.send_to_room(Some("ccccccccccc".into()))).unwrap();
        assert_eq!((s["cmd"].as_str(), s["args"]["vid"].as_str()), (Some("together_send"), Some("ccccccccccc")));
        assert!(cmd(&st.together_raw_key(KeyCode::Char('M')).unwrap()).is_none(), "only the host changes the rules");
        session(&mut st, json!({ "role": "guest", "code": "AB23XY", "connected": true, "can_send": false }));
        assert!(st.send_to_room(Some("ccccccccccc".into())).is_empty(), "room not accepting sends");
        assert_eq!(cmd(&st.together(TogetherArg::Leave)).unwrap()["cmd"], "together_leave");
        // host, playlist mode: accepts / dismisses suggestions, changes the rules
        session(&mut st, json!({ "role": "host", "code": "AB23XY", "connected": true, "can_send": true,
            "suggestions": [{ "id": "g1", "from": "Bia", "vid": "s0000000000", "title": "Sug" }, { "id": "g2", "from": "Bia", "vid": "s0000000001", "title": "Two" }] }));
        st.together_action(&Action::Down);
        assert_eq!(cmd(&st.together_action(&Action::Open).unwrap()).unwrap()["args"]["id"], "g2");
        assert_eq!(cmd(&st.together_action(&Action::Remove).unwrap()).unwrap()["cmd"], "together_dismiss");
        let m = cmd(&st.together_raw_key(KeyCode::Char('M')).unwrap()).unwrap();
        assert_eq!((m["cmd"].as_str(), m["args"]["mode"].as_str()), (Some("together_settings"), Some("requests")));
        assert_eq!(cmd(&st.together_raw_key(KeyCode::Char('A')).unwrap()).unwrap()["args"]["accept_sends"], false);
        assert_eq!(cmd(&st.together_raw_key(KeyCode::Char('P')).unwrap()).unwrap()["args"]["auto_play"], true);
        // host, requests mode: edits the room queue
        session(&mut st, json!({ "role": "host", "code": "AB23XY", "connected": true, "can_send": true,
            "settings": { "mode": "requests", "accept_sends": true, "auto_play": false },
            "room_queue": [{ "id": "q1", "vid": "a0000000000" }, { "id": "q2", "vid": "b0000000000" }] }));
        st.together_action(&Action::Top);
        let mv = cmd(&st.together_action(&Action::MoveDown).unwrap()).unwrap();
        assert_eq!(mv["args"], json!({ "op": "move", "id": "q1", "to": 1 }));
        assert_eq!(cmd(&st.together_action(&Action::Remove).unwrap()).unwrap()["args"]["op"], "remove");
        assert_eq!(cmd(&st.together_raw_key(KeyCode::Char('C')).unwrap()).unwrap()["args"]["op"], "clear");
    }

    #[test]
    fn local_mode_explains_it_needs_the_service() {
        let (mut st, _) = State::new(Config::default(), None);
        assert!(st.together(TogetherArg::Create).is_empty());
        assert!(st.toast.is_some());
        assert!(!st.screens().contains(&Screen::Together), "no Ouvir junto in the nav without the service");
    }
}
