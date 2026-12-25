// Library > Local: the user's own songs (`local_dir`). The background service plays them, in a queue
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

    /// The library tabs: "Local" only with `local_dir` set.
    pub fn lib_tabs(&self) -> &'static [(&'static str, &'static str)] {
        if self.cfg.local_dir.is_empty() { &LIB_TABS[..LIB_LOCAL] } else { &LIB_TABS }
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

    fn file(n: &str) -> Value {
        json!({ "kind": "song", "videoId": format!("local-{n}"), "path": format!("/m/{n}.m4a"), "title": n, "artist": format!("by {n}"), "duration": "3:00", "thumb": format!("local:/m/{n}.m4a") })
    }

    fn app(remote: bool) -> State {
        let (mut st, _) = State::new(Config { local_dir: "/m".into(), ..Default::default() }, None);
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
        assert!(st.playing_local() && !fx.iter().any(|e| matches!(e, Effect::Fetch(_))), "no lyrics request");
        assert!(!st.lyrics.msg.is_empty());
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
        assert!(matches!(&fx[..], [Effect::Fetch(Req::Local { dir })] if dir == "/m"));
        st.update(Msg::Loaded(Req::Local { dir: "/m".into() }, Ok(json!([file("a"), file("b"), file("c")]))));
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
        // without local_dir there is no tab
        st.cfg.local_dir.clear();
        assert_eq!(st.lib_tabs().len(), LIB_TABS.len() - 1);
    }
}
