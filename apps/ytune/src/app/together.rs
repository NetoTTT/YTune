// "Ouvir junto" in the desktop app (client mode): mirrors the service's `session.together` part
// into the "Ouvir junto" page and the song rows' "Enviar para a sala" button, and turns the page's
// buttons into `together_*` service commands (PROTOCOL.md "Listen together"). The room lives in
// the service; nothing here talks to the relay. The mapping (`TogetherView`) is plain data so it is
// tested without a window; parsing the part is shared (`ytune_core::together::RoomView`).
use super::*;
use crate::{LikeStack, Liker as LikerFace, TogetherEntry, TogetherMember};
use ytune_core::together::{Entry, Liker, RoomView, RowState};

/// Size of a liker's round photo on a list row (logical px).
pub(super) const LIKER: f32 = 18.0;
/// Photos shown before "+N".
const LIKERS_SHOWN: usize = 3;

/// A room queue or suggestion row as the page shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntryRow {
    pub id: String,
    pub vid: String,
    pub title: String,
    /// the artist (may be empty)
    pub sub: String,
    /// the cover URL (may be empty)
    pub thumb: String,
    /// the duration ("3:05", "" unknown), right-aligned with the likes beside it
    pub dur: String,
    /// the sender's name ("Sem nome" when it gave none, "Você" for this member)
    pub from: String,
    /// 0 upcoming, 1 already played (dimmed), 2 the host's current track (v4)
    pub state: i32,
    /// its number in the host's queue (0: its place in the list)
    pub num: i32,
    /// the room members who liked it (v5)
    pub likers: Vec<Liker>,
    /// who added / suggested it (a face after the artist; None on the host's own list)
    pub by: Option<Liker>,
    /// its hover / accessible text: "Adicionada por …" / "Sugerida por …"
    pub by_label: String,
}

/// A member as the page lists it (v3: the host's DJ toggle and the DJ badge).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemberRow {
    pub id: String,
    /// display name ("Ana (anfitrião)")
    pub name: String,
    pub host: bool,
    pub dj: bool,
    /// this member
    pub me: bool,
    /// the icon of the YTune it runs (person when unknown)
    pub icon: String,
}

/// What the page shows, from the service's `together` part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TogetherView {
    /// 0 none, 1 host, 2 guest (the page's `role`)
    pub role: i32,
    pub code: String,
    pub connected: bool,
    pub status: String,
    pub members: Vec<MemberRow>,
    /// a guest the host made DJ, connected: transport and room-queue controls, sends go in directly (v3)
    pub dj: bool,
    /// the host or a connected DJ: playing a song or a list asks "play now, play next or add to
    /// the queue" first
    pub asks_pick: bool,
    /// the pick offers "Tocar em seguida" ("host" mode; the room queue keeps arrival order)
    pub pick_next: bool,
    /// a guest's "A seguir": the host's queue window (played, current, next; v4), or the room
    /// queue in requests mode (v3); read-only for a plain guest
    pub up_next: Vec<EntryRow>,
    /// the `up_next` row of the host's current track, -1 none (the panel scrolls to it)
    pub up_cur: i32,
    /// a click on an `up_next` row plays it (`together_jump`): a connected DJ (v4)
    pub up_jumps: bool,
    /// a click on a room queue row plays it now: the host or a DJ, in requests mode (v4)
    pub queue_jumps: bool,
    /// 0 the host's playlist, 1 only sent songs
    pub mode: i32,
    pub accept_sends: bool,
    pub auto_play: bool,
    /// song rows show "Enviar para a sala"
    pub can_send: bool,
    pub queue: Vec<EntryRow>,
    pub suggestions: Vec<EntryRow>,
    /// the parsed part, for the likes on the host's own queue rows (v5)
    pub room: RoomView,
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
        let members: Vec<MemberRow> = r
            .members
            .iter()
            .map(|(id, name, host)| MemberRow { id: id.clone(), name: member_label(name, *host), host: *host, dj: r.is_dj(id), me: !r.me.is_empty() && *id == r.me, icon: ytune_core::together::app_glyph(r.app_of(id)).to_string() })
            .collect();
        let status = status_line(role, &r.code, r.connected, &r.last_error, &r.status, members.len(), r.requests());
        let rows = |l: &[Entry], sug: bool| -> Vec<EntryRow> { l.iter().map(|e| with_by(EntryRow { likers: r.likers(&e.vid), ..entry_row(e, &r.me) }, e, &r, sug)).collect() };
        TogetherView {
            role,
            code: r.code.clone(),
            connected: r.connected,
            status,
            members,
            dj: r.dj() && r.can_control,
            asks_pick: r.asks_pick(),
            pick_next: r.pick_offers_next(),
            up_next: r
                .guest_rows()
                .iter()
                .map(|w| {
                    let row = entry_row(&w.entry, &r.me);
                    let state = match w.state {
                        RowState::Next => 0,
                        RowState::Played => 1,
                        RowState::Current => 2,
                    };
                    // the host's own list shows a sender only for what was added in the room (v5)
                    let row = EntryRow { state, num: w.num as i32, likers: r.likers(&w.entry.vid), ..row };
                    if r.requests() || !w.entry.by.is_empty() { with_by(row, &w.entry, &r, false) } else { EntryRow { from: String::new(), ..row } }
                })
                .collect(),
            up_cur: r.guest_cur_row().map(|c| c as i32).unwrap_or(-1),
            up_jumps: r.guest_rows_jump(),
            queue_jumps: r.room_queue_jumps(),
            mode: if r.requests() { 1 } else { 0 },
            accept_sends: r.settings.accept_sends,
            auto_play: r.settings.auto_play,
            can_send: r.can_send,
            queue: rows(&r.room_queue, false),
            suggestions: l_none(rows(&r.suggestions, true)),
            room: r.clone(),
        }
    }

    /// A guest follows its host: the host owns the transport and the queue.
    pub fn following(&self) -> bool {
        self.role == 2
    }

    /// The player bar's prev / play-pause / next are enabled (not a plain guest).
    pub fn transport_enabled(&self) -> bool {
        !self.following() || self.dj
    }

    /// The room queue gets reorder / remove buttons (the host, or a DJ); the page reads it as
    /// `role == 1 || dj`.
    #[cfg(test)]
    pub fn edits_room_queue(&self) -> bool {
        self.role == 1 || self.dj
    }

    /// The host gets a DJ toggle on this member's row.
    pub fn shows_dj_toggle(&self, m: &MemberRow) -> bool {
        self.role == 1 && !m.host && !m.me
    }

    /// Whether a page / queue item gets the "Enviar para a sala" button (the rows show it for
    /// songs while `can_send`).
    pub fn shows_send(&self, x: &Value) -> bool {
        self.can_send && ytune_core::together::send_args(x).is_some()
    }
}

/// An entry as a page row.
pub fn entry_row(e: &Entry, me: &str) -> EntryRow {
    let from = if !me.is_empty() && e.by == me {
        tr("Você")
    } else if e.from.trim().is_empty() {
        tr("Sem nome")
    } else {
        e.from.clone()
    };
    EntryRow {
        id: e.id.clone(),
        vid: e.vid.clone(),
        title: e.title.clone(),
        sub: e.artist.clone(),
        thumb: e.thumb.clone(),
        dur: ytune_core::together::dur_text(e.dur),
        from,
        ..Default::default()
    }
}

/// The member who sent an entry, as a face: matched by member id, else by name; one who left
/// keeps the stored name (an initial, no photo).
pub fn sender_face(r: &RoomView, e: &Entry) -> Liker {
    let photo = |id: &str| r.photos.iter().find(|(m, _)| m == id).map(|(_, p)| p.clone()).unwrap_or_default();
    let by_id = (!e.by.is_empty()).then(|| r.members.iter().find(|(id, _, _)| *id == e.by)).flatten();
    let by_name = || (!e.from.trim().is_empty()).then(|| r.members.iter().find(|(_, n, _)| n.trim() == e.from.trim())).flatten();
    match by_id.or_else(by_name) {
        Some((id, name, _)) => Liker { id: id.clone(), name: if name.trim().is_empty() { e.from.clone() } else { name.clone() }, photo: photo(id) },
        None => Liker { id: e.by.clone(), name: e.from.clone(), photo: String::new() },
    }
}

/// A room queue / suggestion row gets its sender's face and "Adicionada por …" / "Sugerida por …".
fn with_by(row: EntryRow, e: &Entry, r: &RoomView, suggestion: bool) -> EntryRow {
    let label = if suggestion { trf("Sugerida por {}", &[row.from.as_str()]) } else { trf("Adicionada por {}", &[row.from.as_str()]) };
    EntryRow { by: Some(sender_face(r, e)), by_label: label, ..row }
}

/// Who added one of the host's own queue items while in the room (its `by` / `from` stamp, v5):
/// the face and "Adicionada por …" / "Você"; None for an unstamped item or outside a room.
pub fn queue_sender(r: &RoomView, x: &Value) -> Option<(Liker, String)> {
    if r.role == "none" {
        return None;
    }
    let (by, from) = ytune_core::together::sender(x)?;
    let e = Entry { by, from, ..Default::default() };
    let row = with_by(entry_row(&e, &r.me), &e, r, false);
    Some((row.by?, row.by_label))
}

/// Suggestions are not in the room's shared lists: no likes on them.
fn l_none(mut rows: Vec<EntryRow>) -> Vec<EntryRow> {
    rows.iter_mut().for_each(|r| r.likers.clear());
    rows
}

/// Who liked a row, as its hover / accessible text ("Você" for this member).
pub fn like_names(likers: &[Liker], me: &str) -> String {
    if likers.is_empty() {
        return String::new();
    }
    let names: Vec<String> = likers.iter().map(|l| if !me.is_empty() && l.id == me { tr("Você") } else { member_label(&l.name, false) }).collect();
    trf("Curtida por {}", &[names.join(", ").as_str()])
}

/// The photos shown on a row (at most `LIKERS_SHOWN`) and how many more.
pub fn like_faces(likers: &[Liker]) -> (&[Liker], i32) {
    let n = likers.len().min(LIKERS_SHOWN);
    (&likers[..n], (likers.len() - n) as i32)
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
    let _ = requests;
    if role == 1 {
        trf("Na sala como anfitrião · {} ouvindo", &[members.to_string().as_str()])
    } else {
        tr("Conectado")
    }
}

/// What the host or a DJ picked in the "play now, play next or add to the queue" popup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickChoice {
    Now,
    Next,
    Queue,
    Cancel,
}

impl PickChoice {
    /// The popup's callback code (0 now, 1 add, 2 cancel, 3 next).
    pub fn from_code(k: i32) -> PickChoice {
        match k {
            0 => PickChoice::Now,
            1 => PickChoice::Queue,
            3 => PickChoice::Next,
            _ => PickChoice::Cancel,
        }
    }
}

/// The host clicked a song or a list while the room plays its queue: what it was, and how to play
/// it now (the app's own path: a radio, the page's tracks, the list).
pub struct PendingPick {
    pub x: Value,
    pub now: Box<dyn FnOnce(&Rc<App>)>,
}

/// The service command a pick choice becomes: None for the host's "play now" (the app plays it
/// itself; a DJ's goes to the host as an add + jump) and for cancel.
pub fn pick_command(choice: PickChoice, x: &Value, dj: bool) -> Option<(&'static str, Value)> {
    let how = match choice {
        PickChoice::Now if dj => "now",
        PickChoice::Next => "next",
        PickChoice::Queue => "queue",
        PickChoice::Now | PickChoice::Cancel => return None,
    };
    Some(("together_host_pick", ytune_core::together::pick_args(x, how, None)))
}

/// A typed room code as the field keeps it: upper case, only the relay's alphabet, at most 6.
pub fn norm_code(typed: &str) -> String {
    typed.to_uppercase().chars().filter(|c| ytune_core::together::valid_code(&c.to_string().repeat(6))).take(6).collect()
}

fn member_model(v: &TogetherView) -> ModelRc<TogetherMember> {
    let l: Vec<TogetherMember> = v
        .members
        .iter()
        .map(|m| TogetherMember { id: m.id.as_str().into(), name: m.name.as_str().into(), host: m.host, dj: m.dj, can_toggle: v.shows_dj_toggle(m), icon: m.icon.as_str().into() })
        .collect();
    ModelRc::new(VecModel::from(l))
}

fn entry_model(rows: &[EntryRow], stack: &dyn Fn(&[Liker]) -> LikeStack, face: &dyn Fn(&Liker) -> LikerFace, cover: &dyn Fn(&str) -> slint::Image) -> ModelRc<TogetherEntry> {
    let v: Vec<TogetherEntry> = rows
        .iter()
        .map(|e| TogetherEntry {
            likes: stack(&e.likers),
            id: e.id.as_str().into(),
            vid: e.vid.as_str().into(),
            title: e.title.as_str().into(),
            sub: e.sub.as_str().into(),
            img: cover(&e.thumb),
            has_thumb: !e.thumb.is_empty(),
            dur: e.dur.as_str().into(),
            from: e.from.as_str().into(),
            by: e.by.as_ref().map(face).unwrap_or_default(),
            by_label: e.by_label.as_str().into(),
            state: e.state,
            num: e.num,
        })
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
        ui.set_together_members(member_model(&v));
        ui.set_together_dj(v.dj);
        ui.set_together_transport(v.transport_enabled());
        let stack = |l: &[Liker]| self.like_stack(l, &v.room.me);
        let face = |l: &Liker| self.face(l);
        let cover = |u: &str| self.img(u, super::ROW);
        ui.set_together_up_next(entry_model(&v.up_next, &stack, &face, &cover));
        ui.set_together_up_cur(v.up_cur);
        ui.global::<crate::TogetherUi>().set_direct(v.dj);
        if !v.asks_pick {
            self.close_pick();
        }
        ui.set_together_mode(v.mode);
        ui.set_together_accept_sends(v.accept_sends);
        ui.set_together_auto_play(v.auto_play);
        ui.set_together_can_send(v.can_send);
        ui.set_together_queue(entry_model(&v.queue, &stack, &face, &cover));
        ui.set_together_sugs(entry_model(&v.suggestions, &stack, &face, &cover));
        *self.together.borrow_mut() = v;
        self.refresh_queue_likes();
    }

    /// A row's stack of liker photos (an initial where there is none) for the UI.
    pub(super) fn like_stack(&self, likers: &[Liker], me: &str) -> LikeStack {
        let (shown, more) = like_faces(likers);
        let faces: Vec<LikerFace> = shown.iter().map(|l| self.face(l)).collect();
        LikeStack { faces: ModelRc::new(VecModel::from(faces)), more, names: like_names(likers, me).into() }
    }

    /// A member's round photo (an initial where there is none) for the UI.
    pub(super) fn face(&self, l: &Liker) -> LikerFace {
        let img = self.img(&l.photo, LIKER);
        LikerFace { has_img: img.size().width > 0, img, initial: l.initial().into() }
    }

    /// The likes on one of the host's own queue rows (empty when not hosting).
    pub(super) fn queue_likes(&self, vid: &str) -> LikeStack {
        let t = self.together.borrow();
        if t.role != 1 || vid.is_empty() {
            return LikeStack::default();
        }
        self.like_stack(&t.room.likers(vid), &t.room.me)
    }

    /// Who added one of the host's own queue items in the room (v5), as the row's face and label.
    pub(super) fn queue_by(&self, x: &Value) -> crate::Item {
        let t = self.together.borrow();
        match queue_sender(&t.room, x) {
            Some((l, label)) => crate::Item { by: self.face(&l), by_label: label.into(), ..Default::default() },
            None => crate::Item::default(),
        }
    }

    /// Re-reads the likes and senders of the host's queue rows (the room's likes changed, a
    /// photo arrived, the room started or ended).
    pub(super) fn refresh_queue_likes(&self) {
        let items: Vec<Value> = self.st.borrow().queue.clone();
        for (i, x) in items.iter().enumerate().take(self.queue_model.row_count()) {
            let Some(mut r) = self.queue_model.row_data(i) else { continue };
            let l = self.queue_likes(x["videoId"].as_str().unwrap_or(""));
            let b = self.queue_by(x);
            if r.likes.names != l.names || r.likes.faces.row_count() != l.faces.row_count() || l.faces.row_count() > 0 || r.by_label != b.by_label || !b.by_label.is_empty() {
                r.likes = l;
                r.by = b.by;
                r.by_label = b.by_label;
                self.queue_model.set_row_data(i, r);
            }
        }
    }

    /// A member photo arrived (a liker or a sender): the room lists and the host's queue rows show it.
    pub(super) fn refresh_likers(&self) {
        let v = self.together.borrow().clone();
        if v.role == 0 {
            return;
        }
        let stack = |l: &[Liker]| self.like_stack(l, &v.room.me);
        let face = |l: &Liker| self.face(l);
        let cover = |u: &str| self.img(u, super::ROW);
        self.ui.set_together_up_next(entry_model(&v.up_next, &stack, &face, &cover));
        self.ui.set_together_queue(entry_model(&v.queue, &stack, &face, &cover));
        self.ui.set_together_sugs(entry_model(&v.suggestions, &stack, &face, &cover));
        self.refresh_queue_likes();
    }

    pub(super) fn following(&self) -> bool {
        self.together.borrow().following()
    }

    /// A DJ's prev / play-pause / next go to the service, which hands them to the host.
    pub(super) fn dj_transport(&self) -> bool {
        let t = self.together.borrow();
        t.following() && t.dj
    }

    /// The host or a DJ clicked a song or a list in a room: shows the "play now, play next or add
    /// to the queue" popup and returns true (`now` runs on the host's "Tocar agora").
    pub(super) fn ask_pick(&self, x: Value, now: impl FnOnce(&Rc<App>) + 'static) -> bool {
        let next = {
            let t = self.together.borrow();
            if !t.asks_pick {
                return false;
            }
            t.pick_next
        };
        self.ui.set_together_pick_next(next);
        let title = x["title"].as_str().unwrap_or("").to_string();
        log("together-pick-ask", json!({ "title": title }));
        *self.pick.borrow_mut() = Some(PendingPick { x, now: Box::new(now) });
        self.ui.set_together_pick_title(if title.is_empty() { tr("Ouvir junto").into() } else { title.into() });
        self.ui.set_together_pick_open(true);
        true
    }

    fn close_pick(&self) {
        self.pick.borrow_mut().take();
        self.ui.set_together_pick_open(false);
    }

    /// The popup's answer.
    pub(super) fn pick_done(self: &Rc<Self>, choice: PickChoice) {
        let p = self.pick.borrow_mut().take();
        self.ui.set_together_pick_open(false);
        let Some(p) = p else { return };
        log("together-pick", json!({ "choice": format!("{choice:?}") }));
        let dj = self.following();
        match choice {
            PickChoice::Now if !dj => (p.now)(self),
            _ => {
                if let Some((cmd, args)) = pick_command(choice, &p.x, dj) {
                    self.svc(cmd, args);
                }
            }
        }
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
        cb!(on_together_jump, |a, vid: SharedString, id: SharedString| {
            if let Some((cmd, args)) = jump_command(&vid, &id) {
                a.svc(cmd, args);
            }
        });
        cb!(on_together_send, |a, p: i32, s: i32, i: i32| a.send_item(p, s as usize, i as usize));
        cb!(on_together_copy, |a| a.together_copy());
        cb!(on_together_set_dj, |a, id: SharedString, on: bool| {
            a.svc("together_dj", ytune_core::together::dj_args(&id, on));
        });
        cb!(on_together_pick, |a, k: i32| a.pick_done(PickChoice::from_code(k)));
        ui.on_together_norm(|c| norm_code(&c).into());
    }
}

/// `together_settings` arguments from the page's controls.
pub fn settings_args(mode: i32, accept_sends: bool, auto_play: bool) -> Value {
    json!({ "mode": if mode == 1 { "requests" } else { "host" }, "accept_sends": accept_sends, "auto_play": auto_play })
}

/// A click on a listed track (the host's queue window, or a room queue entry with its `id`): the
/// `together_jump` command; None for a row without a video id. The page offers the click only to
/// the host (room queue) or a DJ (`up_jumps` / `queue_jumps`); the service checks it again.
pub fn jump_command(vid: &str, id: &str) -> Option<(&'static str, Value)> {
    ytune_core::together::valid_vid(vid).then(|| ("together_jump", ytune_core::together::jump_args(vid, id)))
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
        assert_eq!(host.members.iter().map(|m| m.name.clone()).collect::<Vec<_>>(), vec![member_label("Ana", true), tr("Sem nome")]);
        assert_eq!(host.suggestions, vec![EntryRow { id: "g1".into(), vid: "s0000000000".into(), title: "Sug".into(), sub: "X".into(), dur: "2:05".into(), from: "Bia".into(),
            by: Some(Liker { id: "2".into(), name: "Bia".into(), photo: "".into() }), by_label: trf("Sugerida por {}", &["Bia"]), ..Default::default() }]);
        assert_eq!(host.status, trf("Na sala como anfitrião · {} ouvindo", &["2"]));
        let guest = TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": false,
            "settings": { "mode": "requests", "accept_sends": false, "auto_play": false },
            "room_queue": [{ "id": "q1", "vid": "a0000000000", "title": "Mine", "from": "Bia", "by": "2" }, { "id": "q2", "vid": "b0000000000", "from": "", "by": "1" }],
            "suggestions": [] }));
        assert!(guest.following());
        assert_eq!((guest.mode, guest.can_send), (1, false));
        assert_eq!(guest.queue.iter().map(|e| (e.title.as_str(), e.from.clone())).collect::<Vec<_>>(),
            vec![("Mine", tr("Você")), ("b0000000000", tr("Sem nome"))], "everyone sees the room queue and who sent what");
        assert_eq!(guest.status, tr("Conectado"), "a guest's status stays short");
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
        assert_eq!(status_line(2, "AB23XY", true, "", "", 2, false), tr("Conectado"));
    }

    fn v3(role: &str, mode: &str, me: &str, can_control: bool) -> TogetherView {
        TogetherView::from_part(&json!({ "role": role, "code": "AB23XY", "connected": true, "me": me, "can_send": true, "can_control": can_control,
            "settings": { "mode": mode },
            "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia", "dj": true }, { "id": "3", "name": "Caio" }],
            "room_queue": [{ "id": "q1", "vid": "a0000000000", "title": "Room", "from": "Caio", "by": "3" }],
            "host_upcoming": [{ "vid": "u0000000001", "title": "Up", "artist": "X", "dur": 125 }] }))
    }

    #[test]
    fn v3_roles_controls_and_buttons() {
        // plain guest, host mode: read-only host list, transport off, no DJ switches
        let g = v3("guest", "host", "3", false);
        assert!(!g.dj && !g.transport_enabled() && !g.edits_room_queue() && !g.asks_pick);
        assert_eq!(g.up_next, vec![EntryRow { id: "".into(), vid: "u0000000001".into(), title: "Up".into(), sub: "X".into(), dur: "2:05".into(), num: 1, ..Default::default() }], "the host's own list: no sender face");
        assert!(g.members.iter().all(|m| !g.shows_dj_toggle(m)));
        assert_eq!(g.members.iter().map(|m| (m.dj, m.me)).collect::<Vec<_>>(), vec![(false, false), (true, false), (false, true)]);
        // the same guest in requests mode: the room queue
        assert_eq!(v3("guest", "requests", "3", false).up_next[0].title, "Room");
        // a DJ: transport and room queue controls
        let d = v3("guest", "requests", "2", true);
        assert!(d.dj && d.transport_enabled() && d.edits_room_queue() && d.following());
        assert!(d.asks_pick && !d.pick_next, "a DJ is asked too (requests mode: no play next)");
        assert!(v3("guest", "host", "2", true).pick_next);
        assert!(!v3("guest", "requests", "2", false).dj, "a DJ that lost its link controls nothing");
        // host: DJ switches on the guests only, the pick in requests mode
        let h = v3("host", "requests", "1", true);
        assert!(h.transport_enabled() && h.edits_room_queue() && h.asks_pick && h.up_next.is_empty());
        assert_eq!(h.members.iter().map(|m| h.shows_dj_toggle(m)).collect::<Vec<_>>(), vec![false, true, true]);
        let hm = v3("host", "host", "1", true);
        assert!(hm.asks_pick && hm.pick_next, "host mode: asked too, with play next");
        assert!(!h.pick_next, "requests mode: the room queue's order");
        // nobody in a room: the player bar is the user's own
        assert!(TogetherView::from_part(&json!({ "role": "none" })).transport_enabled());
    }

    #[test]
    fn pick_choices_become_commands() {
        let song = json!({ "kind": "song", "videoId": "a0000000000", "title": "T" });
        let list = json!({ "kind": "playlist", "playlistId": "PL1", "title": "L" });
        assert_eq!(pick_command(PickChoice::Queue, &song, false), Some(("together_host_pick", json!({ "x": song, "how": "queue" }))));
        assert_eq!(pick_command(PickChoice::Queue, &list, false).unwrap().1["x"]["playlistId"], "PL1");
        assert_eq!(pick_command(PickChoice::Next, &song, false), Some(("together_host_pick", json!({ "x": song, "how": "next" }))));
        assert_eq!(pick_command(PickChoice::Now, &song, false), None, "the host's play now: the app's own path");
        assert_eq!(pick_command(PickChoice::Now, &list, true), Some(("together_host_pick", json!({ "x": list, "how": "now" }))), "a DJ's: through the host");
        assert_eq!(pick_command(PickChoice::Next, &list, true).unwrap().1["how"], "next");
        assert_eq!(pick_command(PickChoice::Cancel, &song, true), None);
        assert_eq!([0, 1, 2, 3, 9].map(PickChoice::from_code), [PickChoice::Now, PickChoice::Queue, PickChoice::Cancel, PickChoice::Next, PickChoice::Cancel]);
        assert_eq!(ytune_core::together::dj_args("2", false), json!({ "id": "2", "on": false }));
    }

    #[test]
    fn typed_codes_are_normalized() {
        assert_eq!(norm_code("ab23xy"), "AB23XY");
        assert_eq!(norm_code("ab-23 xy99"), "AB23XY", "separators dropped, at most 6");
        assert_eq!(norm_code("o0i1"), "", "letters and digits the relay never uses");
        assert!(ytune_core::together::valid_code(&norm_code("zz9zz9")));
    }

    #[test]
    fn v4_window_rows_and_clicks() {
        let part = |me: &str, mode: &str, can: bool| {
            TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": me, "can_control": can,
                "settings": { "mode": mode },
                "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia", "dj": true }, { "id": "3", "name": "Caio" }],
                "room_queue": [{ "id": "q1", "vid": "r0000000001", "title": "Room", "from": "Caio", "by": "3" }],
                "host_upcoming": [{ "vid": "p0000000001", "title": "Played" }, { "vid": "c0000000001", "title": "Now" }, { "vid": "n0000000001", "title": "Next" }],
                "host_cur": 1, "host_at": 4 }))
        };
        // like the host's queue: played dimmed, the current highlighted and scrolled to, host numbering
        let g = part("3", "host", false);
        assert_eq!(g.up_next.iter().map(|e| (e.state, e.num)).collect::<Vec<_>>(), vec![(1, 5), (2, 6), (0, 7)]);
        assert_eq!(g.up_cur, 1);
        assert!(!g.up_jumps && !g.queue_jumps, "a plain guest's rows are read-only");
        // a DJ: a click on a host row jumps there, by video id
        let d = part("2", "host", true);
        assert!(d.up_jumps && !d.queue_jumps);
        assert_eq!(jump_command(&d.up_next[2].vid, &d.up_next[2].id), Some(("together_jump", json!({ "vid": "n0000000001" }))));
        // requests mode: the room queue, its entry id goes along
        let r = part("2", "requests", true);
        assert!(r.up_jumps && r.queue_jumps && r.up_cur == -1);
        assert_eq!(jump_command(&r.up_next[0].vid, &r.up_next[0].id), Some(("together_jump", json!({ "vid": "r0000000001", "id": "q1" }))));
        // the host clicks a room queue row
        let h = TogetherView::from_part(&json!({ "role": "host", "code": "AB23XY", "connected": true, "me": "1", "settings": { "mode": "requests" },
            "room_queue": [{ "id": "q1", "vid": "r0000000001" }] }));
        assert!(h.queue_jumps && !h.up_jumps);
        assert_eq!(jump_command(&h.queue[0].vid, &h.queue[0].id).unwrap().1["id"], "q1");
        assert!(!TogetherView::from_part(&json!({ "role": "host", "connected": true, "settings": { "mode": "host" } })).queue_jumps);
        assert_eq!(jump_command("bad", ""), None);
    }

    #[test]
    fn v5_likers_on_room_rows() {
        let m = |id: &str, name: &str, likes: &[&str], photo: &str| json!({ "id": id, "name": name, "host": id == "1", "likes": likes, "photo": photo });
        let v = TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "3", "settings": { "mode": "host" },
            "members": [m("1", "Ana", &["u0000000001"], "https://lh3.googleusercontent.com/a/ana"), m("2", "", &["u0000000001"], ""),
                m("3", "Caio", &["u0000000001", "q0000000001"], ""), m("4", "Duda", &["u0000000001"], ""), m("5", "Eva", &[], "")],
            "room_queue": [{ "id": "q1", "vid": "q0000000001", "title": "Room", "from": "Caio", "by": "3" }],
            "suggestions": [{ "id": "s1", "vid": "u0000000001", "title": "Sug", "from": "Eva", "by": "5" }],
            "host_upcoming": [{ "vid": "u0000000001", "title": "Up" }, { "vid": "n0000000001", "title": "None" }] }));
        let up = &v.up_next[0].likers;
        assert_eq!(up.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["1", "2", "3", "4"], "this member included");
        assert_eq!(up[0].photo, "https://lh3.googleusercontent.com/a/ana");
        assert!(v.up_next[1].likers.is_empty());
        assert_eq!(v.queue[0].likers.len(), 1, "the room queue too");
        assert!(v.suggestions[0].likers.is_empty(), "suggestions are not shared lists");
        let (shown, more) = like_faces(up);
        assert_eq!((shown.len(), more), (3, 1), "3 photos + \"+1\"");
        assert_eq!(like_names(up, "3"), trf("Curtida por {}", &[&format!("Ana, {}, {}, Duda", tr("Sem nome"), tr("Você"))]));
        assert_eq!(up[1].initial(), "?");
        assert_eq!(like_names(&[], "3"), "");
        // the host's own queue reads the same likes by video id
        let h = TogetherView::from_part(&json!({ "role": "host", "me": "1", "members": [m("1", "Ana", &["a0000000000"], ""), m("2", "Bia", &["a0000000000"], "")] }));
        assert_eq!(h.room.likers("a0000000000").len(), 2);
    }

    #[test]
    fn sender_faces_on_room_rows() {
        let v = TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "3", "settings": { "mode": "requests" },
            "members": [{ "id": "1", "name": "Ana", "host": true, "photo": "https://lh3.googleusercontent.com/a/ana" }, { "id": "2", "name": "Bia" }, { "id": "3", "name": "Caio" }],
            "room_queue": [
                { "id": "q1", "vid": "a0000000001", "title": "A", "from": "Ana", "by": "1" },
                { "id": "q2", "vid": "a0000000002", "title": "B", "from": "Bia" },
                { "id": "q3", "vid": "a0000000003", "title": "C", "from": "Zé", "by": "9" },
                { "id": "q4", "vid": "a0000000004", "title": "D", "from": "Caio", "by": "3" }] }));
        let by: Vec<(String, String, String)> = v.queue.iter().map(|e| { let b = e.by.clone().unwrap(); (b.id, b.name, b.photo) }).collect();
        assert_eq!(by[0], ("1".into(), "Ana".into(), "https://lh3.googleusercontent.com/a/ana".into()), "by member id, with the photo");
        assert_eq!(by[1].0, "2", "no id: matched by name");
        assert_eq!((by[2].1.as_str(), by[2].2.as_str()), ("Zé", ""), "a member who left keeps the stored name");
        assert_eq!(v.queue[2].by.as_ref().unwrap().initial(), "Z");
        assert_eq!(v.queue[0].by_label, trf("Adicionada por {}", &["Ana"]));
        assert_eq!(v.queue[3].by_label, trf("Adicionada por {}", &[&tr("Você")]));
        assert_eq!(v.up_next[0].by_label, v.queue[0].by_label, "a guest's up next in requests mode is the room queue");
    }

    #[test]
    fn sender_faces_on_the_host_queue() {
        let members = json!([{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia" }]);
        // a guest's mirror of the host's window (host mode): a face only on stamped entries
        let g = TogetherView::from_part(&json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "members": members,
            "host_upcoming": [{ "vid": "a0000000001", "title": "A", "artist": "X" }, { "vid": "a0000000002", "title": "B", "artist": "Y", "by": "1", "from": "Ana" },
                { "vid": "a0000000003", "title": "C", "by": "2", "from": "Bia" }], "host_cur": 0 }));
        assert!(g.up_next[0].by.is_none() && g.up_next[0].by_label.is_empty() && g.up_next[0].from.is_empty(), "unstamped: no face");
        assert_eq!(g.up_next[1].by.as_ref().unwrap().id, "1");
        assert_eq!((g.up_next[1].sub.as_str(), g.up_next[1].by_label.clone()), ("Y", trf("Adicionada por {}", &["Ana"])));
        assert_eq!(g.up_next[2].by_label, trf("Adicionada por {}", &[&tr("Você")]));
        // the host's own queue rows
        let h = RoomView::from_part(&json!({ "role": "host", "me": "1", "members": members }));
        assert!(queue_sender(&h, &json!({ "videoId": "a0000000001" })).is_none(), "unstamped");
        let (f, label) = queue_sender(&h, &json!({ "videoId": "a0000000001", "by": "2", "from": "Bia" })).unwrap();
        assert_eq!((f.id.as_str(), label), ("2", trf("Adicionada por {}", &["Bia"])));
        assert_eq!(queue_sender(&h, &json!({ "videoId": "a0000000001", "by": "1", "from": "Ana" })).unwrap().1, trf("Adicionada por {}", &[&tr("Você")]));
        assert_eq!(queue_sender(&h, &json!({ "videoId": "a0000000001", "by": "9", "from": "Zé" })).unwrap().0.initial(), "Z", "one who left: an initial");
        let out = RoomView::from_part(&json!({}));
        assert!(queue_sender(&out, &json!({ "videoId": "a0000000001", "by": "2", "from": "Bia" })).is_none(), "outside a room: none");
    }
}
