// Library > Local: the user's own songs (`local_dirs`). The background service plays them, in a queue
// of their own (PROTOCOL.md "Local songs"); here are the tab and what they cannot do.
use super::*;
use crate::model::{LIB_LOCAL, LIB_TABS};
use ytune_core::i18n::tr;
use ytune_core::item::is_local;

impl State {
    /// The current queue is the local songs' one.
    pub fn playing_local(&self) -> bool {
        self.queue.current().is_some_and(is_local)
    }

    /// Plays local songs from `i`; the service sets the YouTube Music queue aside.
    pub fn play_local(&mut self, songs: Vec<Value>, i: usize) -> Vec<Effect> {
        if !self.remote {
            self.toast(tr("Músicas locais precisam do serviço do YTune"));
            return vec![];
        }
        if self.together.in_room() {
            self.toast(tr("Saia da sala para tocar músicas locais"));
            return vec![];
        }
        self.rc("play_tracks", json!({ "tracks": songs, "i": i }))
    }

    pub fn youtube_only(&mut self) -> Vec<Effect> {
        self.toast(tr("Só funciona com músicas do YouTube Music"));
        vec![]
    }

    pub fn on_local_tab(&self) -> bool {
        self.library.tab == LIB_LOCAL
    }

    /// The library tabs ("Locais" always, last: with no folder it offers "Configurar pastas").
    pub fn lib_tabs(&self) -> &'static [(&'static str, &'static str)] {
        &LIB_TABS
    }

    pub fn go_lib_tab(&mut self, t: usize) -> Vec<Effect> {
        // the playlists' and the local songs' searches share the field, not the text
        if self.on_local_tab() != (t == LIB_LOCAL) {
            self.library.filter.set("");
            self.library.filtering = false;
        }
        self.library.tab = t;
        self.load_library()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyCode;

    fn file(n: &str) -> Value {
        json!({ "kind": "song", "videoId": format!("local-{n}"), "path": format!("/m/{n}.m4a"), "title": n, "artist": format!("by {n}"), "duration": "3:00", "thumb": format!("local:/m/{n}.m4a") })
    }

    fn app(remote: bool) -> State {
        let (mut st, _) = State::new(Config { local_dirs: vec!["/m".into()], ..Default::default() }, None);
        st.remote = remote;
        st.player = PlayerState::Ready;
        st
    }

    fn sent(fx: &[Effect]) -> Vec<&Value> {
        fx.iter().filter_map(|e| if let Effect::Remote(v) = e { Some(v) } else { None }).collect()
    }

    #[test]
    fn youtube_only_actions_ask_nothing_for_a_local_song() {
        let mut st = app(true);
        st.logged = true;
        st.update(Msg::Remote(json!({ "ev": "queue", "data": { "items": [file("a")], "idx": 0 } })));
        let fx = st.update(Msg::Remote(json!({ "ev": "now", "data": { "want": "local-a", "cover": "local:/m/a.m4a" } })));
        // only its lyrics are asked (tags / LRCLIB, never YouTube Music: effects::run_req)
        assert!(st.playing_local() && fx.iter().all(|e| !matches!(e, Effect::Fetch(r) if !matches!(r, Req::Lyrics { .. }))));
        assert!(st.rate("like").is_empty() && st.open_save().is_empty());
        assert_eq!(sent(&st.go(1, false))[0]["cmd"], "next");
        // a room, or no service: a message
        st.together.room.role = "host".into();
        assert!(st.play_local(vec![file("a")], 0).is_empty());
        assert!(app(false).play_local(vec![file("a")], 0).is_empty());
        assert!(app(false).enqueue(file("a"), true).is_empty());
    }

    #[test]
    fn library_tab_scans_searches_and_plays_the_shown_list() {
        let mut st = app(true);
        assert_eq!(st.lib_tabs().last().unwrap().1, "Locais");
        st.go_screen(Screen::Library);
        // no account needed
        let fx = st.go_lib_tab(LIB_LOCAL);
        assert!(matches!(&fx[..], [Effect::Fetch(Req::Local { dirs })] if dirs == &["/m"]));
        st.update(Msg::Loaded(Req::Local { dirs: vec!["/m".into()] }, Ok(json!([[file("a"), file("b"), file("c")]]))));
        assert_eq!(st.library.list.shelf_items(0).len(), 3);
        st.library.list.bottom();
        st.library.list.move_by(-1);
        let fx = st.play_or_open();
        let c = sent(&fx)[0];
        assert_eq!((c["cmd"].as_str(), c["args"]["i"].as_u64(), c["args"]["tracks"].as_array().unwrap().len()), (Some("play_tracks"), Some(1), 3));
        st.library.filter.set("by c");
        st.lib_refilter();
        assert_eq!(st.library.list.shelf_items(0), [file("c")]);
        // another tab: the text does not follow; back again: no second scan
        st.go_lib_tab(0);
        assert!(st.library.filter.text.is_empty());
        assert!(st.go_lib_tab(LIB_LOCAL).is_empty());
        assert_eq!(st.library.list.shelf_items(0).len(), 3);
        assert!(matches!(&st.reload()[..], [Effect::Fetch(Req::Local { .. })]), "reload reads the folder again");
        // without folders the tab stays
        st.cfg.local_dirs.clear();
        assert_eq!(st.lib_tabs().len(), LIB_TABS.len());
    }

    fn key(c: KeyCode) -> ratatui::crossterm::event::KeyEvent {
        ratatui::crossterm::event::KeyEvent::new(c, ratatui::crossterm::event::KeyModifiers::NONE)
    }

    #[test]
    fn no_folders_offers_the_browser_and_adds_one() {
        let (mut st, _) = State::new(Config::default(), None);
        st.remote = true;
        assert_eq!(st.lib_tabs().last().unwrap().1, "Locais", "the tab is there with no folder and no account");
        st.go_screen(Screen::Library);
        st.focus = Focus::Main;
        assert!(st.go_lib_tab(LIB_LOCAL).is_empty(), "nothing to scan");
        // Enter: the browser, on the home folder
        st.on_key(key(KeyCode::Enter));
        let Overlay::Folders(b) = &mut st.overlay else { panic!("no browser") };
        assert_eq!(b.dir, dirs::home_dir());
        // somewhere else, then add it: saved, sent to the service (SaveConfig) and scanned
        let d = std::env::temp_dir().join(format!("ytune-addfolder-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        *b = folders::FolderBrowser::at(Some(d.clone()));
        let fx = st.on_key(key(KeyCode::Char('a')));
        let ds = d.to_str().unwrap().to_string();
        assert_eq!(st.cfg.local_dirs, [ds.clone()]);
        assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Local { dirs }) if dirs == &[ds.clone()])));
        assert_eq!(sent(&fx)[0]["args"]["local_dirs_add"], ds.as_str(), "the service keeps the shared list");
        // the same folder twice: once
        assert!(st.on_key(key(KeyCode::Char('a'))).is_empty() && st.cfg.local_dirs.len() == 1);
        st.on_key(key(KeyCode::Esc));
        assert!(matches!(st.overlay, Overlay::None));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn scopes_play_one_folder_or_all_and_remove_asks_first() {
        let (mut st, _) = State::new(Config { local_dirs: vec!["/m".into(), "/n".into()], ..Default::default() }, None);
        st.remote = true;
        st.player = PlayerState::Ready;
        st.go_screen(Screen::Library);
        st.focus = Focus::Main;
        st.go_lib_tab(LIB_LOCAL);
        let dirs = vec!["/m".to_string(), "/n".to_string()];
        // an answer for other folders is dropped
        st.update(Msg::Loaded(Req::Local { dirs: vec!["/old".into()] }, Ok(json!([[file("z")]]))));
        assert!(st.local_songs.is_none());
        // the same song in both folders (one inside the other) shows once in "Todas as pastas"
        st.update(Msg::Loaded(Req::Local { dirs: dirs.clone() }, Ok(json!([[file("b"), file("a")], [file("c"), file("a")]]))));
        let shown = |st: &State| st.library.list.shelf_items(0).iter().map(|x| x["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&st), ["a", "b", "c"]);
        // e: the first folder, then the second, then all again
        st.on_key(key(KeyCode::Char('e')));
        assert_eq!((st.library.local_scope, shown(&st)), (Some(0), vec!["b".to_string(), "a".to_string()]));
        st.on_key(key(KeyCode::Char('e')));
        assert_eq!(shown(&st), ["c", "a"]);
        // Enter plays that folder's songs only
        st.library.list.top();
        let fx = st.play_or_open();
        assert_eq!(sent(&fx)[0]["args"]["tracks"].as_array().unwrap().len(), 2);
        // the search stays inside the folder
        st.library.filter.set("by a");
        st.lib_refilter();
        assert_eq!(shown(&st), ["a"]);
        st.library.filter.set("");
        st.lib_refilter();
        st.on_key(key(KeyCode::Char('e')));
        assert_eq!((st.library.local_scope, shown(&st).len()), (None, 3));
        // x with every folder in scope: nothing to remove
        st.on_key(key(KeyCode::Char('x')));
        assert!(matches!(st.overlay, Overlay::None));
        // a folder: x asks, n keeps it, y takes it out of the list
        st.on_key(key(KeyCode::Char('e')));
        st.on_key(key(KeyCode::Char('e')));
        st.on_key(key(KeyCode::Char('x')));
        assert!(matches!(st.overlay, Overlay::ConfirmRemoveFolder(1)));
        st.on_key(key(KeyCode::Char('n')));
        assert_eq!(st.cfg.local_dirs.len(), 2);
        st.on_key(key(KeyCode::Char('x')));
        let fx = st.on_key(key(KeyCode::Char('y')));
        assert_eq!((st.cfg.local_dirs.clone(), st.library.local_scope), (vec!["/m".to_string()], None));
        assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Local { dirs }) if dirs == &["/m"])), "scanned again");
        assert_eq!(sent(&fx)[0]["args"]["local_dirs_remove"], "/n");
    }

    #[test]
    fn the_service_list_is_the_shared_one() {
        let mut st = app(true);
        st.go_screen(Screen::Library);
        st.go_lib_tab(LIB_LOCAL);
        st.update(Msg::Loaded(Req::Local { dirs: vec!["/m".into()] }, Ok(json!([[file("a")]]))));
        // the same list: nothing to do
        assert!(st.on_remote(json!({ "ev": "config", "data": { "local_dirs": ["/m"] } })).is_empty());
        // another front end added one: saved to tui.toml and scanned again
        let fx = st.on_remote(json!({ "ev": "config", "data": { "local_dirs": ["/m", "/n"] } }));
        assert_eq!(st.cfg.local_dirs, ["/m", "/n"]);
        assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Local { dirs }) if dirs.len() == 2)));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Remote(_))), "nothing sent back");
        // an older service without the list changes nothing
        assert!(st.on_remote(json!({ "ev": "config", "data": { "discord": true } })).is_empty());
        // tui.toml's list goes as a seed, never as the list itself
        let v = crate::service::client::service_config(&st.cfg);
        assert!(v.get("local_dirs").is_none() && v["local_dirs_seed"] == json!(["/m", "/n"]));
    }
}
