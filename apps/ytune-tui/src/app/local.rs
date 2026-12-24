// Local songs (Library > Local) have their own queue. While one plays, the YouTube Music session is
// parked: the playback code then works on the local queue and player. Playing something from YouTube
// Music (here, or in the service by a media key or `ytune play`) or the end of the local queue
// brings the session back.
use super::*;
use crate::model::{LIB_LOCAL, LIB_TABS};
use ytune_core::i18n::tr;

/// The service still reports "playing" for a moment after it was told to pause.
const PAUSE_SETTLE: Duration = Duration::from_millis(1500);

/// What belongs to one of the two playbacks.
#[derive(Debug)]
pub struct Session {
    pub queue: Queue,
    pub now: Now,
    pub lyrics: Lyrics,
    pub qsel: usize,
    pub cover_url: String,
    pub player: PlayerState,
    pub since: Instant,
}

/// Answers that change the YouTube Music queue or track.
pub fn playback_req(r: &Req) -> bool {
    matches!(r, Req::Radio { .. } | Req::List { .. } | Req::More { .. } | Req::PlayQuery { .. } | Req::Rating { .. } | Req::Rate { .. } | Req::Lyrics { .. })
}

impl State {
    /// Playback is the background service's (client mode, and no local song is loaded).
    pub fn service_plays(&self) -> bool {
        self.remote && self.parked.is_none()
    }

    /// A command for the player of the current session.
    pub fn player_fx(&self, c: PCmd) -> Effect {
        if self.parked.is_some() { Effect::Local(c) } else { Effect::Player(c) }
    }

    fn swap_session(&mut self, s: &mut Session) {
        std::mem::swap(&mut self.queue, &mut s.queue);
        std::mem::swap(&mut self.now, &mut s.now);
        std::mem::swap(&mut self.lyrics, &mut s.lyrics);
        std::mem::swap(&mut self.qsel, &mut s.qsel);
        std::mem::swap(&mut self.cover_url, &mut s.cover_url);
        std::mem::swap(&mut self.player, &mut s.player);
    }

    /// Plays local songs from `i`; YouTube Music pauses and is parked.
    pub fn play_local(&mut self, songs: Vec<Value>, i: usize) -> Vec<Effect> {
        if self.together.in_room() {
            self.toast(tr("Saia da sala para tocar músicas locais"));
            return vec![];
        }
        let mut fx = vec![];
        if self.parked.is_none() {
            if self.remote {
                fx.extend(self.rc("pause", json!({})));
            } else if !self.now.want.is_empty() {
                fx.push(Effect::Player(PCmd::Cmd(cmd_str("pauseVideo", ""))));
            }
            self.now.t = self.now.pos();
            self.now.playing = false;
            fx.extend(self.presence_fx(None));
            let queue = Queue { shuffle: self.queue.shuffle, repeat: self.queue.repeat, gen: self.queue.gen, ..Default::default() };
            let now = Now { volume: self.now.volume, muted: self.now.muted, ..Default::default() };
            let mut s = Session { queue, now, lyrics: Lyrics::default(), qsel: 0, cover_url: String::new(), player: PlayerState::Ready, since: Instant::now() };
            self.swap_session(&mut s);
            self.parked = Some(Box::new(s));
            fx.push(self.volume_fx());
            fx.push(self.player_fx(PCmd::Cmd(cmd_str(if self.now.muted { "mute" } else { "unMute" }, ""))));
        }
        // it may have failed to open the audio output last time: try again
        self.player = PlayerState::Ready;
        self.queue.gen += 1;
        self.queue.set(songs, i, None);
        fx.extend(self.play_index(i));
        fx
    }

    /// Stops the local songs and brings the YouTube Music session back.
    pub fn leave_local(&mut self) -> Vec<Effect> {
        let Some(mut s) = self.parked.take() else { return vec![] };
        self.swap_session(&mut s);
        vec![Effect::Local(PCmd::Cmd(cmd_str("pauseVideo", "")))]
    }

    pub fn back_to_youtube(&mut self, play: impl FnOnce(&mut Self) -> Vec<Effect>) -> Vec<Effect> {
        let mut fx = self.leave_local();
        fx.extend(play(self));
        fx
    }

    /// Runs `f` on the YouTube Music session, parked or not. When it started to play there (a media
    /// key, `ytune play`), the local songs stop.
    pub fn on_youtube(&mut self, f: impl FnOnce(&mut Self) -> Vec<Effect>) -> Vec<Effect> {
        let Some(mut s) = self.parked.take() else { return f(self) };
        let ui = (self.view, self.focus, self.view_wait);
        self.swap_session(&mut s);
        let want = self.now.want.clone();
        let mut fx = f(self);
        let changed = !self.now.want.is_empty() && self.now.want != want;
        if changed || (self.now.playing && s.since.elapsed() > PAUSE_SETTLE) {
            fx.push(Effect::Local(PCmd::Cmd(cmd_str("pauseVideo", ""))));
            return fx;
        }
        self.now.playing = false;
        self.swap_session(&mut s);
        (self.view, self.focus, self.view_wait) = ui;
        self.parked = Some(s);
        fx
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

    fn yt(id: &str) -> Value {
        json!({ "kind": "song", "videoId": id, "title": id, "artist": "A", "thumb": "" })
    }

    fn file(n: &str) -> Value {
        json!({ "kind": "song", "local": true, "videoId": format!("/m/{n}.m4a"), "title": n, "artist": format!("by {n}"), "duration": "3:00", "thumb": format!("local:/m/{n}.m4a") })
    }

    fn app(remote: bool) -> State {
        let (mut st, _) = State::new(Config { local_dir: "/m".into(), ..Default::default() }, None);
        st.remote = remote;
        st.player = PlayerState::Ready;
        st
    }

    /// The service plays "yt1" in client mode.
    fn client() -> State {
        let mut st = app(true);
        st.update(Msg::Remote(json!({ "ev": "queue", "data": { "items": [yt("yt1"), yt("yt2")], "idx": 0, "gen": 3 } })));
        st.update(Msg::Remote(json!({ "ev": "now", "data": { "want": "yt1", "volume": 40 } })));
        st.update(Msg::Remote(time(12.0, true)));
        st
    }

    fn time(t: f64, playing: bool) -> Value {
        json!({ "ev": "time", "data": { "t": t, "dur": 200.0, "playing": playing } })
    }

    fn cmds(fx: &[Effect]) -> Vec<String> {
        fx.iter().filter_map(|e| if let Effect::Remote(v) = e { v["cmd"].as_str().map(String::from) } else { None }).collect()
    }

    fn local(fx: &[Effect]) -> String {
        fx.iter().filter_map(|e| if let Effect::Local(c) = e { Some(format!("{c:?} ")) } else { None }).collect()
    }

    fn settle(st: &mut State) {
        st.parked.as_mut().unwrap().since = Instant::now() - PAUSE_SETTLE * 2;
    }

    #[test]
    fn local_songs_park_the_service_and_give_it_back() {
        let mut st = client();
        let fx = st.play_local(vec![file("a"), file("b")], 0);
        assert_eq!(cmds(&fx), ["pause"], "the service only pauses");
        assert!(local(&fx).contains("Load(\"/m/a.m4a\")"));
        assert_eq!(st.now.volume, 40);
        // late reports of the paused session change neither the local one nor the view
        st.view = View::Now;
        st.update(Msg::Remote(time(12.3, true)));
        st.update(Msg::Remote(json!({ "ev": "queue", "data": { "items": [], "idx": null } })));
        st.update(Msg::Remote(json!({ "ev": "queue", "data": { "items": [yt("yt1"), yt("yt2")], "idx": 0 } })));
        assert_eq!((st.now.want.as_str(), st.queue.items.len(), st.view), ("/m/a.m4a", 2, View::Now));
        // transport goes to the local player only
        for fx in [st.toggle(), st.seek_to(30.0), st.mute(), st.shuffle(), st.repeat(Some(1)), st.repeat(Some(0)), st.queue_move(1, 1)] {
            assert!(cmds(&fx).is_empty() && !fx.iter().any(|e| matches!(e, Effect::Player(_) | Effect::SaveConfig)), "{fx:?}");
        }
        // one volume for both
        let fx = st.set_volume(55);
        assert_eq!(cmds(&fx), ["vol"]);
        assert!(local(&fx).contains("setVolume"));
        assert_eq!((st.now.volume, st.parked.as_ref().unwrap().now.volume), (55, 55));
        // the last song ends: no radio, YouTube Music is back where it was, paused
        assert!(local(&st.go(1, true)).contains("/m/b.m4a"));
        let fx = st.go(1, true);
        assert!(local(&fx).contains("pauseVideo") && cmds(&fx).is_empty());
        assert_eq!((st.now.want.as_str(), st.now.playing, st.parked.is_some()), ("yt1", false, false));
        assert_eq!(cmds(&st.toggle()), ["toggle"]);
    }

    #[test]
    fn youtube_starting_stops_the_local_songs() {
        // picked here
        let mut st = client();
        st.play_local(vec![file("a")], 0);
        let fx = st.start_radio(yt("yt9"));
        assert!(local(&fx).contains("pauseVideo") && cmds(&fx) == ["radio"] && st.parked.is_none());
        // a media key or `ytune play` in the service
        st.play_local(vec![file("a")], 0);
        settle(&mut st);
        st.update(Msg::Remote(time(12.0, false)));
        assert!(st.parked.is_some(), "a paused report is no reason to stop");
        let fx = st.update(Msg::Remote(time(12.0, true)));
        assert!(local(&fx).contains("pauseVideo") && st.parked.is_none() && st.now.playing);
        // events the local player sent before it stopped are ignored
        st.update(Msg::Local(json!({ "ev": "yt-time", "p": { "id": "/m/a.m4a", "t": 99.0, "d": 180.0, "s": 1 } })));
        assert_eq!(st.now.t, 12.0);
    }

    #[test]
    fn standalone_uses_two_players() {
        let mut st = app(false);
        st.play_tracks(vec![yt("yt1"), yt("yt2")], 0, false);
        let fx = st.play_local(vec![file("a")], 0);
        assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c.contains("pauseVideo"))));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Load(_)) | Effect::Fetch(Req::Lyrics { .. } | Req::Rating { .. }))));
        st.update(Msg::Player(json!({ "ev": "yt-state", "p": { "s": 2, "id": "yt1" } })));
        st.update(Msg::Local(json!({ "ev": "yt-time", "p": { "id": "/m/a.m4a", "t": 5.0, "d": 180.0, "s": 1 } })));
        assert!(st.now.playing && st.now.t == 5.0 && !st.parked.as_ref().unwrap().now.playing);
        // a radio that answers late goes to the YouTube Music queue
        let gen = st.parked.as_ref().unwrap().queue.gen;
        st.update(Msg::Loaded(Req::Radio { gen, song: yt("yt1") }, Err("x".into())));
        assert_eq!(st.now.want, "/m/a.m4a");
        // the web player ended its track (media key): nothing advances here
        assert_eq!(st.queue.items.len(), 1);
    }

    #[test]
    fn queues_never_mix() {
        let mut st = client();
        st.play_local(vec![file("a")], 0);
        assert_eq!(cmds(&st.enqueue(yt("yt3"), false)), ["queue_add"]);
        assert_eq!(st.queue.items.len(), 1);
        assert!(cmds(&st.enqueue(file("b"), true)).is_empty());
        assert_eq!(st.queue.items.len(), 2);
        // YouTube-only actions leave everything as it is
        assert!(st.rate("like").is_empty() && st.open_save().is_empty());
        assert!(st.load_lyrics().is_empty());
        assert!(st.parked.is_some());
        // and a room plays YouTube Music only
        st.leave_local();
        st.together.room.role = "host".into();
        assert!(st.play_local(vec![file("a")], 0).is_empty() && st.parked.is_none());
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
        st.play_or_open();
        assert_eq!((st.now.want.as_str(), st.queue.items.len(), st.view), ("/m/b.m4a", 3, View::Now));
        st.library.filter.set("by c");
        st.lib_refilter();
        assert_eq!(st.library.list.shelf_items(0), [file("c")]);
        // another tab: the text does not follow; back again: no second scan
        st.go_lib_tab(0);
        assert!(st.library.filter.text.is_empty());
        assert!(st.go_lib_tab(LIB_LOCAL).is_empty());
        assert_eq!(st.library.list.shelf_items(0).len(), 3);
        st.close_now();
        assert!(matches!(&st.reload()[..], [Effect::Fetch(Req::Local { .. })]), "reload reads the folder again");
        // without local_dir there is no tab
        st.cfg.local_dir.clear();
        assert_eq!(st.lib_tabs().len(), LIB_TABS.len() - 1);
    }
}
