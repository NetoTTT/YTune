// "Salvar" on the "A seguir" panel: the played part of the queue into one of the account's
// playlists or a new one, through the service (`save_queue_options` / `save_queue`, PROTOCOL.md
// "Save the queue"). The modal always shows the playlists ("Nova playlist" opens a small form) and
// the songs that will be saved; repeated songs are skipped unless "Adicionar mesmo assim" is on.
use super::*;
use crate::SaveRow;

/// Privacy of a new playlist, in the form's order (Particular is the default).
pub const PRIVACY: [&str; 3] = ["PRIVATE", "UNLISTED", "PUBLIC"];

thread_local! {
    /// the playlists the modal lists ({id, title, ...}), in its order
    static LISTS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    /// the playlists shown (indexes into LISTS) after the search
    static SHOWN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// One modal row of a playlist option: title, count ("4 itens", as YouTube words it) and cover.
pub fn playlist_row(p: &Value) -> (String, String, String) {
    let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
    (s("title"), s("count_text"), s("thumb"))
}

/// One modal row of a song: title, artist and cover.
pub fn song_row(x: &Value) -> (String, String, String) {
    (x["title"].as_str().unwrap_or("").to_string(), x["artist"].as_str().unwrap_or("").to_string(), art_thumb(x))
}

/// `save_queue` arguments for the playlist row `sel`; None when there is no such row.
pub fn save_args(lists: &[Value], sel: i32, add_duplicates: bool) -> Option<Value> {
    let p = lists.get(usize::try_from(sel).ok()?)?;
    let id = p["id"].as_str().filter(|s| !s.is_empty())?;
    Some(json!({ "playlist_id": id, "title": p["title"], "add_duplicates": add_duplicates }))
}

/// `save_queue` arguments of the "Nova playlist" form; None without a title.
pub fn create_args(title: &str, privacy: i32) -> Option<Value> {
    let t = title.trim();
    if t.is_empty() {
        return None;
    }
    let p = PRIVACY.get(usize::try_from(privacy).unwrap_or(0)).copied().unwrap_or("PRIVATE");
    Some(json!({ "new": { "title": t, "privacy": p } }))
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

/// The modal's rows; `img` gives the cover already in cache (the rest come in through `on_cover`).
fn rows(v: &[Value], f: fn(&Value) -> (String, String, String), img: impl Fn(&str) -> slint::Image) -> ModelRc<SaveRow> {
    let r: Vec<SaveRow> = v
        .iter()
        .map(f)
        .map(|(title, sub, thumb)| SaveRow { title: title.into(), sub: sub.into(), img: img(&thumb), thumb: thumb.into() })
        .collect();
    ModelRc::new(VecModel::from(r))
}

pub use ytune_core::item::{filter_lists, filter_shelves};

/// Puts a cover that just arrived on the modal rows showing it; true when one changed.
pub fn fill_cover(m: &ModelRc<SaveRow>, url: &str, img: &slint::Image) -> bool {
    let mut hit = false;
    for i in 0..m.row_count() {
        if let Some(mut r) = m.row_data(i) {
            if r.thumb == url && r.img.size() != img.size() {
                r.img = img.clone();
                m.set_row_data(i, r);
                hit = true;
            }
        }
    }
    hit
}

impl App {
    /// The "Salvar" button: opens the modal and asks the service for its contents.
    fn save_open(&self) {
        let ui = &self.ui;
        ui.set_save_error("".into());
        ui.set_save_busy(false);
        ui.set_save_new_open(false);
        ui.set_save_add_dupes(false);
        ui.set_save_title("".into());
        ui.set_save_privacy(0);
        ui.set_save_sel(0);
        ui.set_save_playlists(rows(&[], playlist_row, |_| Default::default()));
        ui.set_save_songs(rows(&[], song_row, |_| Default::default()));
        ui.set_save_signed_in(self.st.borrow().logged || ui.get_logged());
        ui.set_save_loading(true);
        if !self.svc("save_queue_options", json!({})) {
            self.toast(&tr("Salvar a fila precisa do serviço do YTune"));
            return;
        }
        ui.set_save_open(true);
    }

    /// The service's answers (`ev` named after the command; `error` with the command's name).
    pub(super) fn save_event(&self, ev: &str, d: &Value) {
        let ui = &self.ui;
        match ev {
            "save_queue_options" => {
                let lists = d["playlists"].as_array().cloned().unwrap_or_default();
                let songs = d["songs"].as_array().cloned().unwrap_or_default();
                ui.set_save_loading(false);
                ui.set_save_signed_in(d["signed_in"] == true);
                ui.set_save_query("".into());
                ui.set_save_playlists(rows(&lists, playlist_row, |u| self.img(u, ROW)));
                SHOWN.with(|s| *s.borrow_mut() = (0..lists.len()).collect());
                ui.set_save_songs(rows(&songs, song_row, |u| self.img(u, ROW)));
                ui.set_save_count(songs.len() as i32);
                LISTS.with(|l| *l.borrow_mut() = lists);
            }
            "save_queue" => {
                ui.set_save_open(false);
                ui.set_save_busy(false);
                self.toast(&save_toast(d));
            }
            _ => {
                let e = save_error(d["text"].as_str().unwrap_or("?"));
                ui.set_save_loading(false);
                ui.set_save_busy(false);
                if ui.get_save_open() {
                    ui.set_save_error(e.into());
                } else {
                    self.toast(&e);
                }
            }
        }
    }

    pub(super) fn wire_save(self: &Rc<Self>) {
        let ui = &self.ui;
        macro_rules! cb {
            ($on:ident, |$a:ident $(, $x:ident : $t:ty)*| $body:expr) => {{
                let w = Rc::downgrade(self);
                ui.$on(move |$($x: $t),*| { if let Some($a) = w.upgrade() { $body } });
            }};
        }
        cb!(on_save_queue, |a| a.save_open());
        cb!(on_save_pick, |a, sel: i32, dupes: bool| {
            // the row picked in the (searched) list -> its playlist
            let sel = SHOWN.with(|s| s.borrow().get(sel.max(0) as usize).map(|&i| i as i32).unwrap_or(-1));
            if let Some(args) = LISTS.with(|l| save_args(&l.borrow(), sel, dupes)) {
                a.ui.set_save_busy(true);
                a.ui.set_save_error("".into());
                a.svc("save_queue", args);
            }
        });
        cb!(on_save_create, |a, title: SharedString, privacy: i32| {
            match create_args(&title, privacy) {
                Some(args) => {
                    a.ui.set_save_busy(true);
                    a.ui.set_save_error("".into());
                    a.svc("save_queue", args);
                }
                None => a.ui.set_save_error(tr("Dê um nome à playlist").into()),
            }
        });
        cb!(on_save_filter, |a, q: SharedString| {
            let shown: Vec<Value> = LISTS.with(|l| {
                let l = l.borrow();
                let idx = filter_lists(&l, &q);
                let v = idx.iter().map(|&i| l[i].clone()).collect();
                SHOWN.with(|s| *s.borrow_mut() = idx);
                v
            });
            a.ui.set_save_playlists(rows(&shown, playlist_row, |u| a.img(u, ROW)));
        });
        cb!(on_save_close, |a| a.ui.set_save_open(false));
        cb!(on_save_login, |a| {
            a.ui.set_save_open(false);
            a.ui.invoke_login();
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn playlist_search_ignores_case_and_accents() {
        let l = vec![serde_json::json!({"title": "Música Japonesa"}), serde_json::json!({"title": "Rock"}), serde_json::json!({"title": "japan alt"})];
        assert_eq!(super::filter_lists(&l, "JAPON"), vec![0]);
        assert_eq!(super::filter_lists(&l, "musica"), vec![0]);
        assert_eq!(super::filter_lists(&l, "jap"), vec![0, 2]);
        assert_eq!(super::filter_lists(&l, "  "), vec![0, 1, 2]);
    }

    use super::*;

    #[test]
    fn modal_rows_and_arguments() {
        let lists = vec![json!({ "id": "PL1", "title": "Road trip", "count_text": "4 itens", "thumb": "https://p/1" }), json!({ "id": "", "title": "broken", "thumb": null })];
        assert_eq!(playlist_row(&lists[0]), ("Road trip".into(), "4 itens".into(), "https://p/1".into()));
        assert_eq!(playlist_row(&lists[1]).2, "", "no cover: an empty thumb");
        assert_eq!(song_row(&json!({ "title": "One", "artist": "Band", "thumb": "https://s/1" })), ("One".into(), "Band".into(), "https://s/1".into()));
        assert_eq!(song_row(&json!({ "title": "One", "artist": "Band" })).2, "");
        assert_eq!(save_args(&lists, 0, false), Some(json!({ "playlist_id": "PL1", "title": "Road trip", "add_duplicates": false })));
        assert_eq!(save_args(&lists, 0, true).unwrap()["add_duplicates"], true);
        assert_eq!(save_args(&lists, 1, false), None, "no id");
        assert_eq!(save_args(&lists, -1, false), None);
        assert_eq!(save_args(&lists, 5, false), None);
        assert_eq!(create_args(" Mix ", 0), Some(json!({ "new": { "title": "Mix", "privacy": "PRIVATE" } })));
        assert_eq!(create_args("Mix", 2).unwrap()["new"]["privacy"], "PUBLIC");
        assert_eq!(create_args("Mix", 9).unwrap()["new"]["privacy"], "PRIVATE");
        assert_eq!(create_args("   ", 1), None);
    }

    #[test]
    fn rows_carry_thumbs_and_take_late_covers() {
        let songs = vec![json!({ "title": "One", "artist": "Band", "thumb": "https://s/1" }), json!({ "title": "Two", "artist": "Band", "thumb": "https://s/2" })];
        let cached = slint::Image::from_rgba8(slint::SharedPixelBuffer::new(4, 4));
        // the cached cover is on its row at once; the other one waits
        let m = rows(&songs, song_row, |u| if u == "https://s/1" { cached.clone() } else { Default::default() });
        assert_eq!(m.row_count(), 2);
        let r0 = m.row_data(0).unwrap();
        assert_eq!((r0.title.as_str(), r0.sub.as_str(), r0.thumb.as_str()), ("One", "Band", "https://s/1"));
        assert_eq!(r0.img.size().width, 4);
        assert_eq!(m.row_data(1).unwrap().img.size().width, 0);
        let late = slint::Image::from_rgba8(slint::SharedPixelBuffer::new(8, 8));
        assert!(fill_cover(&m, "https://s/2", &late));
        assert_eq!(m.row_data(1).unwrap().img.size().width, 8);
        assert!(!fill_cover(&m, "https://s/2", &late), "already there");
        assert!(!fill_cover(&m, "https://other", &late));
        let lists = vec![json!({ "id": "PL1", "title": "Road trip", "count_text": "4 itens", "thumb": "https://p/1" })];
        let p = rows(&lists, playlist_row, |_| Default::default());
        assert!(fill_cover(&p, "https://p/1", &late));
        let r = p.row_data(0).unwrap();
        assert_eq!((r.title.as_str(), r.sub.as_str(), r.img.size().width), ("Road trip", "4 itens", 8));
    }

    #[test]
    fn toasts_and_errors() {
        assert!(save_toast(&json!({ "status": "saved", "title": "Road", "added": 2, "skipped": 0 })).contains("Road"));
        assert!(save_toast(&json!({ "status": "saved", "title": "Road", "skipped": 3 })).contains('3'));
        assert!(save_toast(&json!({ "status": "created", "title": "New" })).contains("New"));
        assert!(save_toast(&json!({ "status": "all_present", "title": "Road" })).contains("Road"));
        assert!(save_error("boom").contains("boom"));
        assert_ne!(save_error("signed_out"), save_error("nothing to save"));
    }
}
