// "Ouvir junto" in the desktop app (client mode): mirrors the service's `session.together` part
// into the "Ouvir junto" page and the song rows' "Enviar para a sala" button, and turns the page's
// buttons into `together_*` service commands (PROTOCOL.md "Listen together"). The room lives in
// the service; nothing here talks to the relay. The mapping (`TogetherView`) is plain data so it is
// tested without a window; parsing the part is shared (`ytune_core::together::RoomView`).
use super::*;
use crate::TogetherEntry;
use ytune_core::together::{Entry, RoomView};

/// A room queue or suggestion row as the page shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntryRow {
    pub id: String,
    pub vid: String,
    pub title: String,
    /// artist · duration
    pub sub: String,
    /// the sender's name ("Sem nome" when it gave none, "Você" for this member)
    pub from: String,
}

/// What the page shows, from the service's `together` part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TogetherView {
    /// 0 none, 1 host, 2 guest (the page's `role`)
    pub role: i32,
    pub code: String,
    pub connected: bool,
    pub status: String,
    /// display names ("Ana (anfitrião)")
    pub members: Vec<String>,
    /// 0 the host's playlist, 1 only sent songs
    pub mode: i32,
    pub accept_sends: bool,
    pub auto_play: bool,
    /// song rows show "Enviar para a sala"
    pub can_send: bool,
    pub queue: Vec<EntryRow>,
    pub suggestions: Vec<EntryRow>,
}

impl TogetherView {
    pub fn from_part(d: &Value) -> TogetherView {
        let r = RoomView::from_part(d);
        let role = if r.host() {
            1
        } else if r.following() {
            2
        } else {
            0
        };
        let members: Vec<String> = r.members.iter().map(|(_, name, host)| member_label(name, *host)).collect();
        let status = status_line(role, &r.code, r.connected, &r.last_error, &r.status, members.len(), r.requests());
        let rows = |l: &[Entry]| -> Vec<EntryRow> { l.iter().map(|e| entry_row(e, &r.me)).collect() };
        TogetherView {
            role,
            code: r.code.clone(),
            connected: r.connected,
            status,
            members,
            mode: if r.requests() { 1 } else { 0 },
            accept_sends: r.settings.accept_sends,
            auto_play: r.settings.auto_play,
            can_send: r.can_send,
            queue: rows(&r.room_queue),
            suggestions: rows(&r.suggestions),
        }
    }

    /// A guest follows its host: the host owns the transport and the queue.
    pub fn following(&self) -> bool {
        self.role == 2
    }

    /// Whether a page / queue item gets the "Enviar para a sala" button (the rows show it for
    /// songs while `can_send`).
    pub fn shows_send(&self, x: &Value) -> bool {
        self.can_send && ytune_core::together::send_args(x).is_some()
    }
}

/// An entry as a page row.
pub fn entry_row(e: &Entry, me: &str) -> EntryRow {
    let mut sub: Vec<String> = Vec::new();
    if !e.artist.is_empty() {
        sub.push(e.artist.clone());
    }
    let d = ytune_core::together::dur_text(e.dur);
    if !d.is_empty() {
        sub.push(d);
    }
    let from = if !me.is_empty() && e.by == me {
        tr("Você")
    } else if e.from.trim().is_empty() {
        tr("Sem nome")
    } else {
        e.from.clone()
    };
    EntryRow { id: e.id.clone(), vid: e.vid.clone(), title: e.title.clone(), sub: sub.join(" · "), from }
}

/// A member's name as shown (the relay may send none).
pub fn member_label(name: &str, host: bool) -> String {
    let n = if name.trim().is_empty() { tr("Sem nome") } else { name.to_string() };
    if host { trf("{} (anfitrião)", &[n.as_str()]) } else { n }
}

/// The page's status line: connecting, in the room, why the last one ended, or the link's error.
pub fn status_line(role: i32, code: &str, connected: bool, last_error: &str, ended: &str, members: usize, requests: bool) -> String {
    if role == 0 {
        return ended.to_string();
    }
    if !last_error.is_empty() {
        return last_error.to_string();
    }
    if !connected || code.is_empty() {
        return tr("Conectando…");
    }
    if role == 1 {
        trf("Na sala como anfitrião · {} ouvindo", &[members.to_string().as_str()])
    } else if requests {
        tr("Na sala: tocam as músicas enviadas, na ordem")
    } else {
        tr("Na sala: quem escolhe as músicas é o anfitrião")
    }
}

/// A typed room code as the field keeps it: upper case, only the relay's alphabet, at most 6.
pub fn norm_code(typed: &str) -> String {
    typed.to_uppercase().chars().filter(|c| ytune_core::together::valid_code(&c.to_string().repeat(6))).take(6).collect()
}

fn entry_model(rows: &[EntryRow]) -> ModelRc<TogetherEntry> {
    let v: Vec<TogetherEntry> = rows
        .iter()
        .map(|e| TogetherEntry { id: e.id.as_str().into(), vid: e.vid.as_str().into(), title: e.title.as_str().into(), sub: e.sub.as_str().into(), from: e.from.as_str().into() })
        .collect();
    ModelRc::new(VecModel::from(v))
}

impl App {
    /// The service's `together` part (in a `session` event) into the page.
    pub(super) fn mirror_together(&self, d: &Value) {
        if d.is_null() {
            return;
        }
        let v = TogetherView::from_part(d);
        let ui = &self.ui;
        ui.set_together_role(v.role);
        ui.set_together_code(v.code.as_str().into());
        ui.set_together_status(v.status.as_str().into());
        ui.set_together_connected(v.connected);
        ui.set_following(v.following());
        let members: Vec<SharedString> = v.members.iter().map(|m| m.as_str().into()).collect();
        ui.set_together_members(ModelRc::new(VecModel::from(members)));
        ui.set_together_mode(v.mode);
        ui.set_together_accept_sends(v.accept_sends);
        ui.set_together_auto_play(v.auto_play);
        ui.set_together_can_send(v.can_send);
        ui.set_together_queue(entry_model(&v.queue));
        ui.set_together_sugs(entry_model(&v.suggestions));
        *self.together.borrow_mut() = v;
    }

    pub(super) fn following(&self) -> bool {
        self.together.borrow().following()
    }

    /// A guest tried to change what plays: the host owns it. True (with the reason shown) if so.
    pub(super) fn host_owns(&self) -> bool {
        if !self.following() {
            return false;
        }
        self.toast(&tr("Ouvindo junto: quem escolhe as músicas é o anfitrião"));
        true
    }

    /// A guest clicked a song: it goes to the room (when the room takes sends) instead of playing.
    pub(super) fn pick_for_host(&self, x: &Value) {
        if self.together.borrow().shows_send(x) {
            self.send_to_room(x);
        } else {
            self.host_owns();
        }
    }

    /// "Enviar para a sala": sends that track with `together_send` and says so.
    pub(super) fn send_to_room(&self, x: &Value) {
        if !self.together.borrow().can_send {
            return;
        }
        let Some(args) = ytune_core::together::send_args(x) else { return };
        log("together-send", json!({ "vid": args["vid"] }));
        // the service answers with its own toast (sent, suggested, refused): only one message shows
        self.svc("together_send", args);
    }

    /// The row button: page -1 = queue row `ii`, else a page item.
    pub(super) fn send_item(&self, which: i32, si: usize, ii: usize) {
        let x = match which {
            -1 => self.st.borrow().queue.get(ii).cloned(),
            _ => self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).cloned()),
        };
        if let Some(x) = x {
            self.send_to_room(&x);
        }
    }

    /// Opens the "Ouvir junto" page (tray menu, player bar).
    pub(super) fn open_together(&self) {
        self.ui.set_expanded(false);
        self.ui.invoke_nav(TOGETHER);
    }

    pub(super) fn together_create(&self) {
        let name = self.ui.get_account_name().to_string();
        self.svc("together_create", json!({ "name": name }));
        self.ui.set_together_status(tr("Conectando…").into());
    }

    pub(super) fn together_join(&self, typed: &str) {
        let code = norm_code(typed);
        if !ytune_core::together::valid_code(&code) {
            self.ui.set_together_status(tr("Código de sala inválido").into());
            return;
        }
        let name = self.ui.get_account_name().to_string();
        self.svc("together_join", json!({ "code": code, "name": name }));
        self.ui.set_together_status(tr("Conectando…").into());
    }

    pub(super) fn together_copy(&self) {
        let code = self.together.borrow().code.clone();
        if code.is_empty() {
            return;
        }
        self.toast(&if set_clipboard(&code) { tr("Código copiado") } else { tr("Não deu para copiar o código") });
    }

    pub(super) fn wire_together(self: &Rc<Self>) {
        let ui = &self.ui;
        macro_rules! cb {
            ($on:ident, |$a:ident $(, $x:ident : $t:ty)*| $body:expr) => {{
                let w = Rc::downgrade(self);
                ui.$on(move |$($x: $t),*| { if let Some($a) = w.upgrade() { $body } });
            }};
        }
        cb!(on_together_create, |a| a.together_create());
        cb!(on_together_join, |a, c: SharedString| a.together_join(&c));
        cb!(on_together_leave, |a| {
            a.svc("together_leave", json!({}));
        });
        cb!(on_together_accept, |a, id: SharedString| {
            a.svc("together_accept", json!({ "id": id.as_str() }));
        });
        cb!(on_together_dismiss, |a, id: SharedString| {
            a.svc("together_dismiss", json!({ "id": id.as_str() }));
        });
        cb!(on_together_settings, |a, mode: i32, accept: bool, auto: bool| {
            a.svc("together_settings", settings_args(mode, accept, auto));
        });
        cb!(on_together_queue_op, |a, op: SharedString, id: SharedString, to: i32| {
            a.svc("together_queue_op", queue_op_args(&op, &id, to));
        });
        cb!(on_together_send, |a, p: i32, s: i32, i: i32| a.send_item(p, s as usize, i as usize));
        cb!(on_together_copy, |a| a.together_copy());
        ui.on_together_norm(|c| norm_code(&c).into());
    }
}

/// `together_settings` arguments from the page's controls.
pub fn settings_args(mode: i32, accept_sends: bool, auto_play: bool) -> Value {
    json!({ "mode": if mode == 1 { "requests" } else { "host" }, "accept_sends": accept_sends, "auto_play": auto_play })
}

/// `together_queue_op` arguments (`to` only for `move`).
pub fn queue_op_args(op: &str, id: &str, to: i32) -> Value {
    let mut a = json!({ "op": op, "id": id });
    if op == "move" {
        a["to"] = to.max(0).into();
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_each_role() {
        let none = TogetherView::from_part(&json!({ "role": "none", "code": "", "members": [], "connected": false, "last_error": "", "suggestions": [], "status": "" }));
        assert_eq!((none.role, none.status.as_str(), none.following(), none.can_send), (0, "", false, false));
        let ended = TogetherView::from_part(&json!({ "role": "none", "status": "O anfitrião encerrou a sessão de ouvir junto" }));
        assert_eq!(ended.status, "O anfitrião encerrou a sessão de ouvir junto", "why it ended stays");
        let host = TogetherView::from_part(&json!({ "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true,
            "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "", "host": false }],
            "settings": { "mode": "host", "accept_sends": true, "auto_play": true },
            "suggestions": [{ "id": "g1", "from": "Bia", "by": "2", "vid": "s0000000000", "title": "Sug", "artist": "X", "dur": 125 }] }));
        assert_eq!((host.role, host.mode, host.accept_sends, host.auto_play, host.can_send), (1, 0, true, true, true));
        assert_eq!(host.members, vec![member_label("Ana", true), tr("Sem nome")]);
        assert_eq!(host.suggestions, vec![EntryRow { id: "g1".into(), vid: "s0000000000".into(), title: "Sug".into(), sub: "X · 2:05".into(), from: "Bia".into() }]);
        assert_eq!(host.status, trf("Na sala como anfitrião · {} ouvindo", &["2"]));
        let guest = TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": false,
            "settings": { "mode": "requests", "accept_sends": false, "auto_play": false },
            "room_queue": [{ "id": "q1", "vid": "a0000000000", "title": "Mine", "from": "Bia", "by": "2" }, { "id": "q2", "vid": "b0000000000", "from": "", "by": "1" }],
            "suggestions": [] }));
        assert!(guest.following());
        assert_eq!((guest.mode, guest.can_send), (1, false));
        assert_eq!(guest.queue.iter().map(|e| (e.title.as_str(), e.from.clone())).collect::<Vec<_>>(),
            vec![("Mine", tr("Você")), ("b0000000000", tr("Sem nome"))], "everyone sees the room queue and who sent what");
        assert_eq!(guest.status, tr("Na sala: tocam as músicas enviadas, na ordem"));
    }

    #[test]
    fn send_button_shows_for_songs_only_while_the_room_takes_sends() {
        let song = json!({ "kind": "song", "videoId": "a0000000000", "title": "T", "duration": "3:00" });
        let album = json!({ "kind": "album", "browseId": "MPREb_x", "title": "A" });
        let part = |role: &str, can: bool| TogetherView::from_part(&json!({ "role": role, "code": "AB23XY", "connected": true, "can_send": can }));
        assert!(part("host", true).shows_send(&song));
        assert!(part("guest", true).shows_send(&song));
        assert!(!part("guest", false).shows_send(&song), "room not accepting sends");
        assert!(!part("none", true).shows_send(&song), "not in a room");
        assert!(!part("host", true).shows_send(&album), "songs only");
    }

    #[test]
    fn page_controls_become_commands() {
        assert_eq!(settings_args(1, false, true), json!({ "mode": "requests", "accept_sends": false, "auto_play": true }));
        assert_eq!(settings_args(0, true, false)["mode"], "host");
        assert_eq!(queue_op_args("move", "q1", 2), json!({ "op": "move", "id": "q1", "to": 2 }));
        assert_eq!(queue_op_args("remove", "q1", 0), json!({ "op": "remove", "id": "q1" }));
        assert_eq!(queue_op_args("clear", "", 0), json!({ "op": "clear", "id": "" }));
    }

    #[test]
    fn status_says_connecting_then_errors() {
        assert_eq!(status_line(1, "", false, "", "", 0, false), tr("Conectando…"));
        assert_eq!(status_line(2, "AB23XY", false, "", "", 0, false), tr("Conectando…"));
        assert_eq!(status_line(2, "AB23XY", false, "Conexão perdida", "", 0, false), "Conexão perdida");
        assert_eq!(status_line(2, "AB23XY", true, "", "", 2, false), tr("Na sala: quem escolhe as músicas é o anfitrião"));
    }

    #[test]
    fn typed_codes_are_normalized() {
        assert_eq!(norm_code("ab23xy"), "AB23XY");
        assert_eq!(norm_code("ab-23 xy99"), "AB23XY", "separators dropped, at most 6");
        assert_eq!(norm_code("o0i1"), "", "letters and digits the relay never uses");
        assert!(ytune_core::together::valid_code(&norm_code("zz9zz9")));
    }
}
