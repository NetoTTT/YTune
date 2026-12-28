// Client mode: the playback state is the background service's; these events mirror it here. The service
// side of the same shapes is ytune-service's session (queue_session.rs, PROTOCOL.md).
use super::*;
use ytune_core::i18n::tr;

impl State {
    pub fn on_remote(&mut self, v: Value) -> Vec<Effect> {
        let d = &v["data"];
        let mut fx = vec![];
        if ytune_core::diag::on() {
            crate::diag::remote(v["ev"].as_str().unwrap_or(""), d);
        }
        match v["ev"].as_str().unwrap_or("") {
            "state" => {
                fx.extend(self.mirror_session(&d["session"]));
                self.mirror_queue(&d["queue"]);
                fx.extend(self.mirror_now(&d["now"]));
                self.mirror_time(&d["time"]);
                // opened while something plays: straight to Now Playing
                if !self.now.want.is_empty() && self.view == View::Browse {
                    fx.extend(self.open_now(None));
                }
                fx.extend(self.rc("get_cookies", json!({})));
            }
            "now" => fx.extend(self.mirror_now(d)),
            "time" => self.mirror_time(d),
            "queue" => self.mirror_queue(d),
            "session" => fx.extend(self.mirror_session(d)),
            // the service's settings: its music folders are the ones every front end shows
            "config" => fx.extend(self.adopt_local_dirs(d)),
            // the host (or a DJ) played something in a room: ask what it meant
            "error" if d["text"] == ytune_core::together::ROOM_PICK_NEEDED => {
                let cmd = d["cmd"].as_str().unwrap_or("");
                if let Some(x) = ytune_core::together::pick_item(cmd, &d["args"]) {
                    fx.extend(self.ask_pick(x, cmd, d["args"].clone()));
                }
            }
            "save_queue_options" | "save_queue" => fx.extend(self.on_save_answer(v["ev"].as_str().unwrap_or(""), d)),
            "error" if d["cmd"].as_str().is_some_and(|c| c.starts_with("save_queue")) => fx.extend(self.on_save_answer("error", d)),
            "toast" | "error" => self.toast(d["text"].as_str().unwrap_or("?").to_string()),
            // ListenBrainz results of the service's worker (connected, failed...)
            "scrobble" => fx.extend(self.on_scrobble(d)),
            "cookies" => {
                if !d["ytcfg"].is_null() {
                    fx.push(Effect::YtCfg(d["ytcfg"].clone()));
                }
                let c: ytune_core::player::Cookies = serde_json::from_value(d["cookies"].clone()).unwrap_or_default();
                if let Some(g) = d["gen"].as_u64() {
                    self.cookie_gen = g;
                }
                if d["refreshing"] == true {
                    // an old copy (the service's player was hibernated): the fresh one is seconds
                    // away (`cookies_changed`; this re-ask is for a service that changed nothing)
                    self.cookies_asked = Instant::now() - COOKIES_REASK + COOKIES_RETRY;
                    self.cookies_refetch = true;
                }
                // no cookies yet behind a remembered sign-in: keep showing it until the player read them,
                // and ask again shortly (the service's player is still starting) instead of browsing
                // signed out until the next periodic ask
                if self.logged_remembered && !ytune_core::player::is_logged(&c) {
                    self.cookies_asked = Instant::now() - COOKIES_REASK + COOKIES_RETRY;
                    if ytune_core::diag::on() {
                        crate::diag::cookies_skipped(self, d);
                    }
                } else {
                    if ytune_core::diag::on() {
                        crate::diag::note_cookie_src(&d["diag"]);
                    }
                    fx.extend(self.apply_cookies(c));
                }
            }
            // the service read a different jar: ask for it now instead of at the next periodic ask
            "cookies_changed" => {
                let g = d["gen"].as_u64().unwrap_or(0);
                let ask = g != self.cookie_gen;
                if ytune_core::diag::on() {
                    crate::diag::cookie_flow("tui-cookies-changed", json!({ "gen": g, "had": self.cookie_gen, "ask": ask, "logged": self.logged }));
                }
                if ask {
                    self.cookies_asked = Instant::now();
                    fx.extend(self.rc("get_cookies", json!({})));
                }
            }
            // the service hands its state to the next one (an update): it comes back on its own
            "restarting" => self.toast(tr("O serviço do YTune está reiniciando…")),
            "gone" if d["restarting"] == true => {
                self.player = PlayerState::Starting;
                self.now.playing = false;
            }
            "gone" => {
                self.player = PlayerState::BrowseOnly(tr("O serviço do YTune parou"));
                self.now.playing = false;
                self.toast(tr("O serviço do YTune parou"));
            }
            _ => self.dirty = false,
        }
        fx
    }

    fn mirror_session(&mut self, d: &Value) -> Vec<Effect> {
        if d.is_null() {
            return vec![];
        }
        self.player = match d["player"].as_str().unwrap_or("") {
            // hibernating / off: the service (re)creates its player on the next play, the client acts as ready
            "ready" | "hibernating" | "off" | "" => PlayerState::Ready,
            "starting" => PlayerState::Starting,
            "browse" => PlayerState::BrowseOnly(d["reason"].as_str().unwrap_or("").to_string()),
            _ => PlayerState::Ready,
        };
        self.login_open = d["login_open"] == true;
        self.mirror_together(&d["together"]);
        let mut fx = self.mirror_scrobble(&d["scrobble"]);
        // `logged_live`: what the service's player read (null: not yet, `logged` is then its
        // memory of the last sign-in); an older service only sends `logged`
        let live = if d.get("logged_live").is_some() { &d["logged_live"] } else { &d["logged"] };
        if live.is_null() && d["logged"] == true && (!self.logged || self.logged_remembered) {
            // signed in as far as the service knows: never show "Entrar" just because its player is off
            self.logged = true;
            self.logged_remembered = true;
            if let Some(n) = d["account"].as_str().filter(|n| !n.is_empty()) {
                self.account = n.to_string();
            }
            return fx;
        }
        let logged = *live == true;
        if logged != self.logged || (logged && self.logged_remembered) {
            // the session changed in the service: fetch its cookies for browsing
            fx.extend(self.rc("get_cookies", json!({})));
        }
        fx
    }

    fn mirror_queue(&mut self, d: &Value) {
        if d.is_null() {
            return;
        }
        self.queue.items = d["items"].as_array().cloned().unwrap_or_default();
        self.queue.idx = d["idx"].as_u64().map(|i| i as usize);
        self.queue.shuffle = d["shuffle"] == true;
        self.queue.repeat = d["repeat"].as_u64().unwrap_or(0).min(2) as u8;
        self.queue.gen = d["gen"].as_u64().unwrap_or(self.queue.gen);
        self.qsel = self.qsel.min(self.queue.items.len().saturating_sub(1));
        self.fix_view();
    }

    fn mirror_now(&mut self, d: &Value) -> Vec<Effect> {
        if d.is_null() {
            return vec![];
        }
        let mut fx = vec![];
        let want = d["want"].as_str().unwrap_or("").to_string();
        if want != self.now.want {
            self.now.prev = std::mem::replace(&mut self.now.want, want);
            self.now.t = 0.0;
            self.now.t_at = None;
            self.now.seek_hold = None;
            if let Some(i) = self.queue.idx {
                self.qsel = i;
            }
            let cover = d["cover"].as_str().unwrap_or("").to_string();
            self.cover_url = cover.clone();
            if !cover.is_empty() {
                if let Some(CoverSlot::Ready(p)) = self.covers.get(&cover) {
                    if self.cfg.theme == "cover" && self.theme_source() == cover {
                        let pal = theme::from_cover(&p.rgba);
                        self.theme.go(pal, true);
                    }
                }
                fx.extend(self.want_cover(&cover, HIRES_PX));
            }
            fx.extend(self.load_lyrics());
        } else if let Some(c) = d["cover"].as_str().filter(|c| !c.is_empty() && *c != self.cover_url) {
            self.cover_url = c.to_string();
            fx.extend(self.want_cover(c, HIRES_PX));
        }
        self.now.rating = d["rating"].as_str().unwrap_or("none").to_string();
        self.now.ai = d["ai"] == true;
        crate::model::set_ai_ids(&d["ai_ids"]);
        self.now.ad = d["ad"] == true;
        self.now.can_skip = d["can_skip"] == true;
        let pair = |k: &str, i: usize| d[k][i].as_f64().unwrap_or(-1.0);
        self.now.ad_cd = (pair("ad_cd", 0) as i32, pair("ad_cd", 1) as i32);
        self.now.ad_pos = (pair("ad_pos", 0).max(0.0), pair("ad_pos", 1).max(0.0));
        self.now.volume = d["volume"].as_u64().unwrap_or(self.now.volume as u64).min(100) as u8;
        self.now.muted = d["muted"] == true;
        fx
    }

    fn mirror_time(&mut self, d: &Value) {
        if d.is_null() {
            return;
        }
        let t = d["t"].as_f64().unwrap_or(0.0);
        // a seek just sent: old reports would jump the bar back
        let stale = self.now.seek_hold.map(|(to, at)| at.elapsed() < Duration::from_millis(2000) && (t - to).abs() > 2.5).unwrap_or(false);
        if !stale {
            self.now.seek_hold = None;
            self.now.t = t;
            self.now.t_at = Some(Instant::now());
        }
        self.now.dur = d["dur"].as_f64().unwrap_or(self.now.dur);
        self.now.playing = d["playing"] == true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Value {
        json!({ "kind": "song", "videoId": id, "title": format!("Song {id}"), "artist": "Artist", "thumb": "" })
    }

    fn remote_state() -> State {
        let (mut st, _) = State::new(Config::default(), None);
        st.remote = true;
        st
    }

    fn snapshot() -> Value {
        json!({ "ev": "state", "data": {
            "session": { "player": "ready", "logged": false, "login_open": false },
            "queue": { "items": [song("aaaaaaaaaaa"), song("bbbbbbbbbbb")], "idx": 0, "shuffle": false, "repeat": 1, "gen": 3 },
            "now": { "want": "aaaaaaaaaaa", "rating": "like", "ad": false, "can_skip": false, "ad_cd": [-1, -1], "ad_pos": [0, 0], "volume": 40, "muted": false, "cover": "" },
            "time": { "t": 12.5, "dur": 200.0, "playing": true }
        }})
    }

    #[test]
    fn snapshot_mirrors_and_opens_now_playing() {
        let mut st = remote_state();
        let fx = st.update(Msg::Remote(snapshot()));
        assert_eq!(st.now.want, "aaaaaaaaaaa");
        assert_eq!(st.queue.items.len(), 2);
        assert_eq!(st.queue.repeat, 1);
        assert_eq!(st.now.volume, 40);
        assert!(st.now.playing);
        assert_eq!(st.player, PlayerState::Ready);
        assert_eq!(st.view, View::Now);
        assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "get_cookies")));
        // lyrics are still fetched by the client itself
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Lyrics { .. }))));
    }

    #[test]
    fn remembered_sign_in_shows_without_the_player() {
        let mut st = remote_state();
        let mut snap = snapshot();
        snap["data"]["session"] = json!({ "player": "hibernating", "logged": true, "logged_live": null, "account": "Someone" });
        st.update(Msg::Remote(snap));
        assert!(st.logged, "not \"Entrar\" while the service's player is off");
        assert_eq!(st.account, "Someone");
        // the empty cookies of a player that has not read the profile do not sign it out
        st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": {}, "ytcfg": null } })));
        assert!(st.logged);
        // the player read them: real cookies asked for and applied
        let fx = st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "logged": true, "logged_live": true, "account": "Someone" } })));
        assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "get_cookies")));
        let mut c = ytune_core::player::Cookies::default();
        c.insert("SAPISID".into(), "x".into());
        st.library.loaded_for = Some(0);
        let fx = st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": c, "ytcfg": null } })));
        assert!(st.logged && !st.logged_remembered);
        // the anonymous first load is not final: Home, the playlists and the library (history) again
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::NavPlaylists))));
        assert!(st.library.loaded_for.is_none());
        // the service says signed out: shown signed out
        st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "logged": false, "logged_live": false } })));
        st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": {}, "ytcfg": null } })));
        assert!(!st.logged);
    }

    fn jar(v: &str) -> ytune_core::player::Cookies {
        let mut c = ytune_core::player::Cookies::default();
        c.insert("SAPISID".into(), v.into());
        c
    }

    fn asks_cookies(fx: &[Effect]) -> bool {
        fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "get_cookies"))
    }

    fn signed_in(gen: u64) -> State {
        let mut st = remote_state();
        st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("a"), "ytcfg": null, "gen": gen } })));
        assert!(st.logged && st.cookie_gen == gen);
        st
    }

    #[test]
    fn a_changed_jar_is_asked_for_at_once() {
        let mut st = signed_in(1);
        assert!(asks_cookies(&st.update(Msg::Remote(json!({ "ev": "cookies_changed", "data": { "gen": 2, "logged": true } })))));
        // the copy of that generation is here already: nothing to ask
        st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("b"), "ytcfg": null, "gen": 2 } })));
        assert!(!asks_cookies(&st.update(Msg::Remote(json!({ "ev": "cookies_changed", "data": { "gen": 2 } })))));
    }

    #[test]
    fn a_signed_out_answer_asks_again_soon_and_once() {
        let mut st = signed_in(1);
        assert!(!asks_cookies(&st.update(Msg::Tick)));
        let out = || Ok(json!({ "loggedIn": false, "header": {}, "shelves": [] }));
        st.update(Msg::Loaded(Req::NavPlaylists, out()));
        assert!(st.signed_out_seen);
        let first = st.signed_out_ask;
        assert!(first.is_some());
        // more signed-out answers in the same burst do not push the ask again
        st.update(Msg::Loaded(Req::Library { tab: 0 }, out()));
        st.update(Msg::Loaded(Req::Account, Err("sem conta".into())));
        assert_eq!(st.signed_out_ask, first, "debounced");
        // due within COOKIES_RETRY
        assert!(st.cookies_asked.elapsed() >= COOKIES_REASK - COOKIES_RETRY);
        // a signed-in answer is no sign of a stale jar
        let mut st = signed_in(1);
        st.update(Msg::Loaded(Req::NavPlaylists, Ok(json!({ "loggedIn": true, "header": {}, "shelves": [] }))));
        assert!(!st.signed_out_seen && st.signed_out_ask.is_none());
    }

    #[test]
    fn a_new_jar_after_signed_out_answers_reloads_the_screens() {
        let mut st = signed_in(1);
        st.update(Msg::Loaded(Req::NavPlaylists, Ok(json!({ "loggedIn": false, "header": {}, "shelves": [] }))));
        st.library.loaded_for = Some(0);
        // the same jar again: nothing to reload
        let fx = st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("a"), "ytcfg": null, "gen": 1 } })));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))));
        assert!(st.signed_out_seen);
        // a different one: home, playlists, account and the library again
        let fx = st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("b"), "ytcfg": null, "gen": 2 } })));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::NavPlaylists))));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Account))));
        assert!(st.library.loaded_for.is_none());
        assert!(!st.signed_out_seen);
        // a routine rotation later (no signed-out answers): the jar changes, the screens stay
        st.library.loaded_for = Some(0);
        let fx = st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("c"), "ytcfg": null, "gen": 3 } })));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))));
        assert_eq!(st.library.loaded_for, Some(0));
    }

    #[test]
    fn a_refreshing_answer_reloads_when_the_fresh_jar_comes() {
        let mut st = signed_in(1);
        let fx = st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("a"), "ytcfg": null, "gen": 1, "refreshing": true } })));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))), "the old copy changes nothing");
        assert!(st.cookies_refetch);
        assert!(st.cookies_asked.elapsed() >= COOKIES_REASK - COOKIES_RETRY, "asked again shortly");
        let fx = st.update(Msg::Remote(json!({ "ev": "cookies", "data": { "cookies": jar("b"), "ytcfg": null, "gen": 2 } })));
        assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))));
        assert!(!st.cookies_refetch);
    }

    #[test]
    fn deltas_update_track_and_time() {
        let mut st = remote_state();
        st.update(Msg::Remote(snapshot()));
        st.update(Msg::Remote(json!({ "ev": "queue", "data": { "items": [song("aaaaaaaaaaa"), song("bbbbbbbbbbb")], "idx": 1, "shuffle": true, "repeat": 0, "gen": 3 } })));
        st.update(Msg::Remote(json!({ "ev": "now", "data": { "want": "bbbbbbbbbbb", "rating": "none", "volume": 40 } })));
        st.update(Msg::Remote(json!({ "ev": "time", "data": { "t": 3.0, "dur": 100.0, "playing": false } })));
        assert_eq!(st.now.want, "bbbbbbbbbbb");
        assert_eq!(st.now.prev, "aaaaaaaaaaa");
        assert_eq!(st.qsel, 1);
        assert!(st.queue.shuffle);
        assert!(!st.now.playing);
        assert_eq!(st.now.t, 3.0);
        st.update(Msg::Remote(json!({ "ev": "gone" })));
        assert!(matches!(st.player, PlayerState::BrowseOnly(_)));
    }

    #[test]
    fn a_restart_reconnects_on_the_same_track() {
        let mut st = remote_state();
        st.update(Msg::Remote(snapshot()));
        // an update restarts the service: the TUI waits for it instead of giving up
        st.update(Msg::Remote(json!({ "ev": "restarting", "data": { "handover": true } })));
        st.update(Msg::Remote(json!({ "ev": "gone", "data": { "restarting": true } })));
        assert_eq!(st.player, PlayerState::Starting);
        st.update(Msg::Remote(json!({ "ev": "reconnecting" })));
        st.update(Msg::Remote(json!({ "ev": "hello", "data": { "proto": 4 } })));
        // the next service's first event is its full state: the same track at the same second
        st.update(Msg::Remote(snapshot()));
        assert_eq!(st.player, PlayerState::Ready);
        assert_eq!(st.now.want, "aaaaaaaaaaa");
        assert_eq!(st.now.t, 12.5);
        assert!(st.now.playing);
    }

    #[test]
    fn actions_become_commands() {
        let mut st = remote_state();
        st.update(Msg::Remote(snapshot()));
        let cmd = |fx: Vec<Effect>| fx.iter().find_map(|e| if let Effect::Remote(v) = e { Some(v.clone()) } else { None });
        assert_eq!(cmd(st.go(1, false)).unwrap()["cmd"], "next");
        assert_eq!(cmd(st.prev()).unwrap()["cmd"], "prev");
        assert_eq!(cmd(st.toggle()).unwrap()["cmd"], "toggle");
        assert_eq!(cmd(st.seek_to(30.0)).unwrap()["args"]["t"], 30.0);
        assert_eq!(cmd(st.set_volume(55)).unwrap()["args"]["v"], 55);
        assert_eq!(cmd(st.start_radio(song("ccccccccccc"))).unwrap()["cmd"], "radio");
        assert_eq!(cmd(st.queue_move(0, 1)).unwrap()["cmd"], "queue_move");
        assert!(st.queue_remove(0).is_empty(), "the playing track stays");
        assert_eq!(cmd(st.queue_remove(1)).unwrap()["args"]["i"], 1);
        // nothing ever goes to a local player in client mode
        assert!(!st.play_index(1).iter().any(|e| matches!(e, Effect::Player(_) | Effect::StartPlayer)));
        assert!(st.init().is_empty() || !st.init().iter().any(|e| matches!(e, Effect::StartPlayer)));
    }
}
