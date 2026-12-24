// "Salvar": the played part of the queue into one of the account's playlists or a new one (the
// service's `save_queue_options` / `save_queue`, PROTOCOL.md "Save the queue"). The modal mirrors the
// desktop one: the songs on the left, the playlists (with a search) on the right, options below.
use super::*;
use crate::input::{Edit, TextInput};
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;
use std::cell::Cell;
use ytune_core::i18n::{tr, trf};

/// Privacy choices of a new playlist, in the form's order (Particular is the default).
pub const PRIVACY: [(&str, &str); 3] = [("PRIVATE", "Particular"), ("UNLISTED", "Não listada"), ("PUBLIC", "Pública")];

#[derive(Debug, Default)]
pub struct NewForm {
    pub title: TextInput,
    pub privacy: usize,
}

/// Which column of the modal has the keyboard.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Songs,
    #[default]
    Lists,
}

/// Clickable parts of the modal (Hits::save), written while drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveHit {
    /// the whole modal: a click inside that hits nothing else does nothing (outside closes)
    Modal,
    /// the songs list body (2 lines per song) and the playlists list body (1 line per row)
    Songs,
    Lists,
    Search,
    New,
    /// a bottom-bar option, by its index in `options()`
    Opt(usize),
    Close,
    Save,
    Login,
    Privacy,
}

#[derive(Debug, Default)]
pub struct SaveDlg {
    /// waiting for `save_queue_options`
    pub loading: bool,
    pub signed_in: bool,
    pub songs: Vec<Value>,
    /// {id, title, count_text, thumb}
    pub playlists: Vec<Value>,
    pub col: Col,
    /// selected row of the filtered playlists (`shown()`)
    pub sel: usize,
    pub song_sel: usize,
    /// playlist search; `typing` while the field takes the letters
    pub query: TextInput,
    pub typing: bool,
    pub form: Option<NewForm>,
    /// option "Adicionar mesmo assim as repetidas": also add songs already in the playlist (off by default)
    pub add_duplicates: bool,
    /// `save_queue` sent, waiting for its answer
    pub busy: bool,
    pub error: String,
    /// scroll offsets and visible rows of the two columns (kept by the drawing)
    pub list_off: Cell<usize>,
    pub list_vis: Cell<usize>,
    pub song_off: Cell<usize>,
    pub song_vis: Cell<usize>,
}

pub use ytune_core::item::{filter_lists, filter_shelves};

/// An option of the bottom bar: its key, label and state. New options go here (and in `toggle_opt`).
pub struct Opt {
    pub key: char,
    pub label: String,
    pub on: bool,
}

impl SaveDlg {
    /// Indexes into `playlists` of the rows on screen (the search applied).
    pub fn shown(&self) -> Vec<usize> {
        filter_lists(&self.playlists, &self.query.text)
    }

    /// The selected playlist (the filtered row mapped back).
    pub fn selected(&self) -> Option<&Value> {
        self.shown().get(self.sel).map(|&i| &self.playlists[i])
    }

    pub fn options(&self) -> Vec<Opt> {
        vec![Opt { key: 'd', label: tr("Adicionar mesmo assim as repetidas"), on: self.add_duplicates }]
    }

    pub fn toggle_opt(&mut self, i: usize) {
        if i == 0 {
            self.add_duplicates = !self.add_duplicates;
        }
    }

    fn open_form(&mut self) {
        self.form = Some(NewForm::default());
        self.typing = false;
        self.error.clear();
    }

    fn set_query(&mut self) {
        self.sel = 0;
        self.list_off.set(0);
    }

    /// Moves the cursor of `col` by `d` rows.
    pub fn move_sel(&mut self, col: Col, d: isize) {
        let (n, v) = match col {
            Col::Lists => (self.shown().len(), &mut self.sel),
            Col::Songs => (self.songs.len(), &mut self.song_sel),
        };
        *v = (*v as isize + d).clamp(0, n.saturating_sub(1) as isize) as usize;
    }

    /// The wheel: the view of `col` moves; the cursor only when it would leave it.
    pub fn scroll(&mut self, col: Col, d: isize) {
        let (n, off, vis, sel) = match col {
            Col::Lists => (self.shown().len(), &self.list_off, self.list_vis.get(), &mut self.sel),
            Col::Songs => (self.songs.len(), &self.song_off, self.song_vis.get(), &mut self.song_sel),
        };
        let vis = vis.max(1);
        let o = (off.get() as isize + d).clamp(0, n.saturating_sub(vis) as isize) as usize;
        off.set(o);
        if n > 0 {
            *sel = (*sel).clamp(o, (o + vis).min(n) - 1);
        }
    }
}

impl State {
    /// The "Salvar" button, `S` on the queue panel, `:save`: opens the overlay and asks the service for its contents.
    pub fn open_save(&mut self) -> Vec<Effect> {
        if self.parked.is_some() {
            return self.youtube_only();
        }
        if !self.remote {
            self.toast(tr("Salvar a fila precisa do serviço do YTune"));
            return vec![];
        }
        self.overlay = Overlay::Save(SaveDlg { loading: true, signed_in: self.logged, ..Default::default() });
        self.rc("save_queue_options", json!({}))
    }

    /// The service's answers (`ev` named after the command) and its refusals.
    pub fn on_save_answer(&mut self, ev: &str, d: &Value) -> Vec<Effect> {
        match ev {
            "save_queue_options" => {
                if let Overlay::Save(s) = &mut self.overlay {
                    s.loading = false;
                    s.signed_in = d["signed_in"] == true;
                    s.songs = d["songs"].as_array().cloned().unwrap_or_default();
                    s.playlists = d["playlists"].as_array().cloned().unwrap_or_default();
                    s.sel = 0;
                }
            }
            "save_queue" => {
                if matches!(self.overlay, Overlay::Save(_)) {
                    self.overlay = Overlay::None;
                }
                self.toast(save_toast(d));
            }
            _ => {
                // "error" for one of the save commands
                let text = save_error(d["text"].as_str().unwrap_or("?"));
                match &mut self.overlay {
                    Overlay::Save(s) => {
                        s.loading = false;
                        s.busy = false;
                        s.error = text;
                    }
                    _ => self.toast(text),
                }
            }
        }
        vec![]
    }

    /// Enter / "Salvar" / a double click: saves into the selected playlist, or creates the new one.
    pub fn save_commit(&mut self) -> Vec<Effect> {
        let Overlay::Save(s) = &mut self.overlay else { return vec![] };
        if !s.signed_in {
            if s.loading {
                return vec![];
            }
            self.overlay = Overlay::None;
            return self.login();
        }
        if s.loading || s.busy || s.songs.is_empty() {
            return vec![];
        }
        if let Some(f) = &s.form {
            let title = f.title.text.trim().to_string();
            if title.is_empty() {
                s.error = tr("Dê um nome à playlist");
                return vec![];
            }
            s.busy = true;
            s.error.clear();
            let privacy = PRIVACY[f.privacy].0;
            return self.rc("save_queue", json!({ "new": { "title": title, "privacy": privacy } }));
        }
        match s.selected() {
            Some(p) => {
                let args = json!({ "playlist_id": p["id"], "title": p["title"], "add_duplicates": s.add_duplicates });
                s.busy = true;
                s.error.clear();
                self.rc("save_queue", args)
            }
            // no playlist yet: the new one
            None if s.playlists.is_empty() => {
                s.open_form();
                vec![]
            }
            None => vec![],
        }
    }

    pub fn save_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let Overlay::Save(s) = &mut self.overlay else { return vec![] };
        if let Some(f) = &mut s.form {
            match k.code {
                KeyCode::Tab | KeyCode::Down => f.privacy = (f.privacy + 1) % PRIVACY.len(),
                KeyCode::BackTab | KeyCode::Up => f.privacy = (f.privacy + PRIVACY.len() - 1) % PRIVACY.len(),
                KeyCode::Enter => return self.save_commit(),
                _ => {
                    if let Edit::Cancel = f.title.key(&k) {
                        s.form = None;
                        s.error.clear();
                    }
                }
            }
            return vec![];
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL) || k.modifiers.contains(KeyModifiers::ALT);
        match k.code {
            KeyCode::Esc => {
                if s.typing || !s.query.text.is_empty() {
                    s.query.set("");
                    s.typing = false;
                    s.set_query();
                } else {
                    self.overlay = Overlay::None;
                }
            }
            KeyCode::Enter => return self.save_commit(),
            KeyCode::Tab | KeyCode::BackTab => {
                s.col = if s.col == Col::Lists { Col::Songs } else { Col::Lists };
                s.typing = false;
            }
            KeyCode::Up => s.move_sel(s.col, -1),
            KeyCode::Down => s.move_sel(s.col, 1),
            KeyCode::PageUp => s.move_sel(s.col, -10),
            KeyCode::PageDown => s.move_sel(s.col, 10),
            _ if s.typing => {
                if let Edit::Changed = s.query.key(&k) {
                    s.set_query();
                }
            }
            KeyCode::Char('q') if !ctrl => self.overlay = Overlay::None,
            KeyCode::Char('k') if !ctrl => s.move_sel(s.col, -1),
            KeyCode::Char('j') if !ctrl => s.move_sel(s.col, 1),
            KeyCode::Char('n') if !ctrl && s.signed_in && !s.loading => s.open_form(),
            KeyCode::Char('d') if !ctrl => s.toggle_opt(0),
            KeyCode::Char('/') if !ctrl && s.signed_in => {
                s.col = Col::Lists;
                s.typing = true;
            }
            // a letter on the playlists column starts the search with it
            KeyCode::Char(c) if !ctrl && s.col == Col::Lists && s.signed_in && !s.loading && !c.is_control() => {
                s.typing = true;
                if let Edit::Changed = s.query.key(&k) {
                    s.set_query();
                }
            }
            _ => {}
        }
        vec![]
    }

    /// A click on the modal (`hits` of the last frame); outside it closes.
    pub fn save_click(&mut self, hits: &[(Rect, SaveHit)], x: u16, y: u16, double: bool) -> Vec<Effect> {
        let inside = |r: &Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        let hit = hits.iter().filter(|(_, h)| *h != SaveHit::Modal).find(|(r, _)| inside(r)).copied();
        let Overlay::Save(s) = &mut self.overlay else { return vec![] };
        let Some((r, h)) = hit else {
            if !hits.iter().any(|(r, h)| *h == SaveHit::Modal && inside(r)) {
                self.overlay = Overlay::None;
            }
            return vec![];
        };
        match h {
            SaveHit::Lists => {
                let row = s.list_off.get() + (y - r.y) as usize;
                s.col = Col::Lists;
                if row < s.shown().len() {
                    s.sel = row;
                    if double {
                        return self.save_commit();
                    }
                }
            }
            SaveHit::Songs => {
                let row = s.song_off.get() + (y - r.y) as usize / 2;
                s.col = Col::Songs;
                s.typing = false;
                if row < s.songs.len() {
                    s.song_sel = row;
                }
            }
            SaveHit::Search => {
                s.col = Col::Lists;
                s.typing = true;
            }
            SaveHit::New => s.open_form(),
            SaveHit::Opt(i) => s.toggle_opt(i),
            SaveHit::Privacy => {
                if let Some(f) = &mut s.form {
                    f.privacy = (f.privacy + 1) % PRIVACY.len();
                }
            }
            SaveHit::Close => {
                if s.form.is_some() {
                    s.form = None;
                    s.error.clear();
                } else {
                    self.overlay = Overlay::None;
                }
            }
            SaveHit::Save | SaveHit::Login => return self.save_commit(),
            SaveHit::Modal => {}
        }
        vec![]
    }

    /// The wheel over the modal: the column under the cursor scrolls.
    pub fn save_wheel(&mut self, hits: &[(Rect, SaveHit)], x: u16, y: u16, d: isize) {
        let inside = |r: &Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        let Overlay::Save(s) = &mut self.overlay else { return };
        match hits.iter().find(|(r, h)| matches!(h, SaveHit::Songs | SaveHit::Lists) && inside(r)).map(|(_, h)| *h) {
            Some(SaveHit::Songs) => s.scroll(Col::Songs, d),
            Some(SaveHit::Lists) => s.scroll(Col::Lists, d),
            _ => {}
        }
    }
}

/// The toast after a save.
pub fn save_toast(d: &Value) -> String {
    let title = d["title"].as_str().filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| tr("playlist"));
    let skipped = d["skipped"].as_u64().unwrap_or(0);
    match d["status"].as_str().unwrap_or("") {
        "created" => trf("Playlist criada: {}", &[title.as_str()]),
        "all_present" => trf("Todas as músicas já estão em {}", &[title.as_str()]),
        _ if skipped > 0 => trf("Salvo em {} ({} repetidas ignoradas)", &[title.as_str(), skipped.to_string().as_str()]),
        _ => trf("Salvo em {}", &[title.as_str()]),
    }
}

/// A refused save, in words.
pub fn save_error(e: &str) -> String {
    match e {
        "signed_out" => tr("Entre na sua conta do YouTube Music para salvar a fila."),
        "nothing to save" => tr("Nada tocou ainda nesta fila."),
        _ => trf("Não deu para salvar: {}", &[e]),
    }
}
