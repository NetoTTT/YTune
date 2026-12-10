// "Ouvir junto" in the desktop app (client mode): mirrors the service's `session.together` part
// into the panel and turns the panel's buttons into `together_*` service commands (PROTOCOL.md
// "Listen together"). The room lives in the service; nothing here talks to the relay. The mapping
// (`TogetherView`) is plain data so it is tested without a window.
use super::*;
use crate::TogetherSug;

/// What the panel shows, from the service's `together` part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TogetherView {
    /// 0 none, 1 host, 2 guest (the panel's `role`)
    pub role: i32,
    pub code: String,
    pub connected: bool,
    pub status: String,
    /// display names ("Ana (anfitrião)")
    pub members: Vec<String>,
    /// (from, vid, title)
    pub suggestions: Vec<(String, String, String)>,
}

impl TogetherView {
    pub fn from_part(d: &Value) -> TogetherView {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let list = |k: &str| d[k].as_array().cloned().unwrap_or_default();
        let role = match d["role"].as_str().unwrap_or("") {
            "host" => 1,
            "guest" => 2,
            _ => 0,
        };
        let code = s(&d["code"]);
        let connected = d["connected"] == true;
        let members: Vec<String> = list("members").iter().map(|m| member_label(m["name"].as_str().unwrap_or(""), m["host"] == true)).collect();
        let status = status_line(role, &code, connected, &s(&d["last_error"]), &s(&d["status"]), members.len());
        let suggestions = if role == 1 { list("suggestions").iter().map(|x| (s(&x["from"]), s(&x["vid"]), s(&x["title"]))).collect() } else { vec![] };
        TogetherView { role, code, connected, status, members, suggestions }
    }

    /// A guest follows its host: the host owns the transport and the queue.
    pub fn following(&self) -> bool {
        self.role == 2
    }
}

/// A member's name as shown (the relay may send none).
pub fn member_label(name: &str, host: bool) -> String {
    let n = if name.trim().is_empty() { tr("Sem nome") } else { name.to_string() };
    if host { trf("{} (anfitrião)", &[n.as_str()]) } else { n }
}

/// The panel's status line: connecting, in the room, why the last one ended, or the link's error.
pub fn status_line(role: i32, code: &str, connected: bool, last_error: &str, ended: &str, members: usize) -> String {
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
    } else {
        tr("Na sala: quem escolhe as músicas é o anfitrião")
    }
}

/// A typed room code as the field keeps it: upper case, only the relay's alphabet, at most 6.
pub fn norm_code(typed: &str) -> String {
    typed.to_uppercase().chars().filter(|c| ytune_core::together::valid_code(&c.to_string().repeat(6))).take(6).collect()
}

impl App {
    /// The service's `together` part (in a `session` event) into the panel.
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
        let sugs: Vec<TogetherSug> = v
            .suggestions
            .iter()
            .map(|(from, vid, title)| TogetherSug {
                from: if from.is_empty() { tr("Sem nome").into() } else { from.as_str().into() },
                vid: vid.as_str().into(),
                title: if title.is_empty() { vid.as_str().into() } else { title.as_str().into() },
            })
            .collect();
        ui.set_together_sugs(ModelRc::new(VecModel::from(sugs)));
        if v.role != 2 {
            self.set_pick(None);
        }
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

    /// The song a guest picked (clicked) to suggest, shown in the panel until sent.
    fn set_pick(&self, x: Option<&Value>) {
        let (vid, title) = x.map(|x| (x["videoId"].as_str().unwrap_or("").to_string(), x["title"].as_str().unwrap_or("").to_string())).unwrap_or_default();
        self.ui.set_together_pick(title.as_str().into());
        *self.together_pick.borrow_mut() = (!vid.is_empty()).then_some((vid, title));
    }

    /// A guest clicked a song: offered as a suggestion in the panel instead of playing.
    pub(super) fn pick_for_host(&self, x: &Value) {
        self.set_pick(Some(x));
        self.ui.set_together_open(true);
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

    pub(super) fn together_suggest(&self) {
        let Some((vid, title)) = self.together_pick.borrow().clone() else { return };
        if self.svc("together_suggest", json!({ "vid": vid, "title": title })) {
            self.set_pick(None);
        }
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
        cb!(on_together_suggest, |a| a.together_suggest());
        cb!(on_together_accept, |a, v: SharedString| {
            a.svc("together_accept", json!({ "vid": v.as_str() }));
        });
        cb!(on_together_dismiss, |a, v: SharedString| {
            a.svc("together_dismiss", json!({ "vid": v.as_str() }));
        });
        cb!(on_together_copy, |a| a.together_copy());
        ui.on_together_norm(|c| norm_code(&c).into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_each_role() {
        let none = TogetherView::from_part(&json!({ "role": "none", "code": "", "members": [], "connected": false, "last_error": "", "suggestions": [], "status": "" }));
        assert_eq!((none.role, none.status.as_str(), none.following()), (0, "", false));
        let ended = TogetherView::from_part(&json!({ "role": "none", "status": "O anfitrião encerrou a sessão de ouvir junto" }));
        assert_eq!(ended.status, "O anfitrião encerrou a sessão de ouvir junto", "why it ended stays");
        let host = TogetherView::from_part(&json!({ "role": "host", "code": "AB23XY", "connected": true,
            "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "", "host": false }],
            "suggestions": [{ "from": "Bia", "vid": "s0000000000", "title": "Sug" }] }));
        assert_eq!(host.role, 1);
        assert_eq!(host.members, vec![member_label("Ana", true), tr("Sem nome")]);
        assert_eq!(host.suggestions, vec![("Bia".into(), "s0000000000".into(), "Sug".into())]);
        assert_eq!(host.status, trf("Na sala como anfitrião · {} ouvindo", &["2"]));
        let guest = TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "suggestions": [{ "vid": "x" }] }));
        assert!(guest.following());
        assert!(guest.suggestions.is_empty(), "only the host sees suggestions");
    }

    #[test]
    fn status_says_connecting_then_errors() {
        assert_eq!(status_line(1, "", false, "", "", 0), tr("Conectando…"));
        assert_eq!(status_line(2, "AB23XY", false, "", "", 0), tr("Conectando…"));
        assert_eq!(status_line(2, "AB23XY", false, "Conexão perdida", "", 0), "Conexão perdida");
        assert_eq!(status_line(2, "AB23XY", true, "", "", 2), tr("Na sala: quem escolhe as músicas é o anfitrião"));
    }

    #[test]
    fn typed_codes_are_normalized() {
        assert_eq!(norm_code("ab23xy"), "AB23XY");
        assert_eq!(norm_code("ab-23 xy99"), "AB23XY", "separators dropped, at most 6");
        assert_eq!(norm_code("o0i1"), "", "letters and digits the relay never uses");
        assert!(ytune_core::together::valid_code(&norm_code("zz9zz9")));
    }
}
