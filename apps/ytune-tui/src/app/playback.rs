// Playback: player events (port of the GUI's bridge.rs), playing tracks, transport, ads, likes.
use super::queue::Step;
use super::*;
use crate::model::{art_thumb, fmt_t};
use ytune_core::i18n::tr;

fn load_cmd(id: &str) -> PCmd {
    PCmd::Cmd(format!("{{op:'load',id:{}}}", serde_json::to_string(id).unwrap()))
}

impl State {
    pub fn on_player(&mut self, v: Value) -> Vec<Effect> {
        let ev = v["ev"].as_str().unwrap_or("?").to_string();
        let p = &v["p"];
        let mut fx = vec![];
        match ev.as_str() {
            "tui-ready" => {
                if self.player == PlayerState::Starting {
                    self.player = PlayerState::Ready;
                    fx.push(Effect::Player(PCmd::Cookies));
                    // a track picked while the player was starting
                    if !self.now.want.is_empty() {
                        fx.push(Effect::Player(PCmd::Load(self.now.want.clone())));
                    }
                }
            }
            "tui-error" | "tui-player-error" => {
                let e = p["e"].as_str().or(p.as_str()).unwrap_or("?").to_string();
                self.player = PlayerState::BrowseOnly(e.clone());
                self.toast(ytune_core::i18n::trf("Player indisponível: {}", &[&e]));
            }
            "tui-setup" => self.on_setup_result(p),
            "tui-scrobble" => fx.extend(self.on_scrobble(p)),
            "tui-cookies" => {
                if p["ok"] == true {
                    let c: ytune_core::player::Cookies = serde_json::from_value(p["cookies"].clone()).unwrap_or_default();
                    fx.extend(self.apply_cookies(c));
                }
            }
            "tui-logout" => {
                self.logged = false;
                self.logged_remembered = false;
                self.account.clear();
                fx.push(Effect::SetCookies(Default::default()));
                fx.push(Effect::Fetch(Req::Home));
                self.library = LibState::default();
                if !self.now.want.is_empty() {
                    fx.push(self.player_fx(PCmd::Reload(self.now.want.clone())));
                }
                self.toast(if p["ok"] == true { "Signed out".to_string() } else { format!("Sign out failed: {}", p["e"].as_str().unwrap_or("?")) });
            }
            "tui-login" => match p["state"].as_str() {
                Some("open") => {
                    self.login_open = true;
                    self.toast(ytune_core::i18n::tr("Entre na janela que abriu"));
                }
                Some("closed") => {
                    self.login_open = false;
                    fx.push(Effect::Player(PCmd::Cookies));
                    if !self.now.want.is_empty() {
                        fx.push(self.player_fx(PCmd::Reload(self.now.want.clone())));
                    }
                }
                _ => self.toast(format!("Sign in: {}", p["e"].as_str().unwrap_or("error"))),
            },
            "tui-skip" => {
                if p["found"] != true {
                    self.toast(ytune_core::i18n::tr("O botão Pular do YouTube não está disponível"));
                }
            }
            "process-failed" => {
                // the new web view opens the track from 0: seek back to where it was
                if !self.now.want.is_empty() {
                    self.now.resume = Some((self.now.want.clone(), self.now.pos()));
                }
                self.toast(ytune_core::i18n::tr("Player reiniciado"));
                fx.push(Effect::Player(PCmd::Recreate(self.now.want.clone())));
            }
            "yt-time" => fx.extend(self.on_time(p)),
            "yt-state" => {
                let state = p["s"].as_i64().unwrap_or(-1);
                let id = p["id"].as_str().unwrap_or("");
                if self.is_current(id) || id.is_empty() {
                    self.now.playing = state == 1;
                }
                if state == 0 && !self.now.ad && self.is_current(id) && self.now.ended_for != self.now.want && !self.fresh() {
                    self.now.ended_for = self.now.want.clone();
                    fx.extend(self.go(1, true));
                }
            }
            "yt-ad" => {
                let ad = p["ad"].as_bool().unwrap_or(false);
                self.now.ad_cd = (p["cd"].as_i64().unwrap_or(-1) as i32, p["left"].as_i64().unwrap_or(-1) as i32);
                fx.extend(self.apply_ad(ad, ad && p["skip"].as_bool().unwrap_or(false)));
            }
            "yt-ad-stale" => {
                fx.extend(self.apply_ad(false, false));
                let near_end = self.now.dur > 0.0 && self.now.t >= self.now.dur - 3.0;
                if near_end && self.now.ended_for != self.now.want {
                    self.now.ended_for = self.now.want.clone();
                    fx.extend(self.go(1, true));
                } else if !self.now.want.is_empty() {
                    self.now.stale_check = Some((Instant::now(), self.now.want.clone(), self.now.t));
                }
            }
            "yt-foreign" => {
                if !self.now.want.is_empty() && p["id"].as_str() != Some(&self.now.want) {
                    fx.push(Effect::Player(load_cmd(&self.now.want)));
                }
            }
            "yt-ready" => {
                fx.push(Effect::Player(PCmd::Cookies));
                fx.push(self.volume_fx());
                if !self.now.want.is_empty() && p["id"].as_str() != Some(&self.now.want) {
                    fx.push(Effect::Player(load_cmd(&self.now.want)));
                }
                fx.extend(self.sync_next());
            }
            "yt-cfg" => fx.push(Effect::YtCfg(p.clone())),
            "yt-error" => {
                let id = p["id"].as_str().unwrap_or("").to_string();
                if id == self.now.want {
                    self.toast(ytune_core::i18n::tr("Música indisponível, pulando…"));
                    self.now.err_check = Some((Instant::now(), id, self.now.t));
                }
            }
            "yt-media" => match p.as_str() {
                Some("next") => fx.extend(self.go(1, false)),
                Some("prev") => fx.extend(self.prev()),
                _ => {}
            },
            _ => self.dirty = false,
        }
        fx
    }

    /// Whether a player event's id is the track being played (see `Now::prev`).
    pub fn is_current(&self, id: &str) -> bool {
        !self.now.want.is_empty() && (id == self.now.want || (!id.is_empty() && id != self.now.prev))
    }

    fn fresh(&self) -> bool {
        self.now.started.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false)
    }

    fn on_time(&mut self, p: &Value) -> Vec<Effect> {
        let mut fx = vec![];
        let (t, d) = (p["t"].as_f64().unwrap_or(0.0), p["d"].as_f64().unwrap_or(0.0));
        let ad = p["ad"].as_bool().unwrap_or(false);
        let stale = match self.now.seek_hold {
            Some((to, at)) => at.elapsed() < Duration::from_millis(2000) && (t - to).abs() > 2.5,
            None => false,
        };
        if !stale {
            self.now.seek_hold = None;
        }
        let cur = self.is_current(p["id"].as_str().unwrap_or(""));
        if let Some((id, at)) = self.now.resume.clone() {
            if id != self.now.want {
                self.now.resume = None;
            } else if cur && !ad && d > 0.0 {
                self.now.resume = None;
                if at > 2.0 && t + 2.0 < at {
                    fx.extend(self.seek_to(at));
                    return fx;
                }
            }
        }
        if !ad && !stale && cur {
            self.now.dur = d;
            self.now.t = t;
            self.now.t_at = Some(Instant::now());
        }
        if cur || p["id"].as_str().unwrap_or("").is_empty() {
            self.now.playing = p["s"].as_i64() == Some(1);
        }
        // pauses, stalls, seeks and ads add no listening time
        // (an ad's or another track's length is not this track's)
        let td = if cur && !ad { d } else { 0.0 };
        fx.extend(self.scrobble_tick(t, td, cur && !stale && p["s"].as_i64() == Some(1), ad));
        if let Some(v) = p["m"].as_bool() {
            self.now.muted = v;
        }
        if ad {
            self.now.ad_pos = (p["at"].as_f64().unwrap_or(0.0).max(0.0), p["ad_d"].as_f64().unwrap_or(0.0));
            // a missed "yt-ad" edge: the time report says ad, so show it (yt-time without ad clears it)
            if !self.now.ad {
                fx.extend(self.apply_ad(true, false));
            }
        }
        if !ad {
            if self.now.ad {
                fx.extend(self.apply_ad(false, false));
            }
            if p["s"].as_i64() == Some(0) && cur && self.now.ended_for != self.now.want && !self.fresh() {
                self.now.ended_for = self.now.want.clone();
                fx.extend(self.go(1, true));
            }
            fx.extend(self.presence_fx(None));
        }
        fx
    }

    /// Ad state from the bridge. With the opt-in auto skip (same rule as the desktop app) YouTube's own
    /// Skip button is pressed once it is offered: at most 3 tries per ad, 1.5 s apart.
    pub fn apply_ad(&mut self, ad: bool, skip: bool) -> Vec<Effect> {
        let mut fx = vec![];
        if ad != self.now.ad {
            fx.push(Effect::Player(PCmd::SetAd(ad)));
        }
        self.now.ad = ad;
        self.now.can_skip = skip;
        if !ad {
            self.now.auto_skip = (0, None);
            self.now.ad_cd = (-1, -1);
            self.now.ad_pos = (0.0, 0.0);
            return fx;
        }
        if self.cfg.auto_skip_ads && skip {
            let (n, last) = self.now.auto_skip;
            if n < 3 && last.map(|t| t.elapsed() > Duration::from_millis(1500)).unwrap_or(true) {
                self.now.auto_skip = (n + 1, Some(Instant::now()));
                fx.push(Effect::Player(PCmd::SkipAd));
            }
        }
        fx
    }

    /// Delayed checks of the GUI's timers (stale ad, track error), run on ticks.
    pub fn playback_checks(&mut self) -> Vec<Effect> {
        let mut fx = vec![];
        if let Some((at, want, t)) = self.now.stale_check.clone() {
            if at.elapsed() >= Duration::from_secs(4) {
                self.now.stale_check = None;
                let moving = self.now.playing && !self.now.ad && (self.now.t - t).abs() > 1.0;
                if self.now.want == want && !moving {
                    fx.push(self.player_fx(load_cmd(&want)));
                }
            }
        }
        if let Some((at, id, t0)) = self.now.err_check.clone() {
            if at.elapsed() >= Duration::from_millis(1500) {
                self.now.err_check = None;
                let moving = self.now.playing && self.now.t > t0 + 0.4;
                if self.now.want == id && !moving {
                    fx.extend(self.go(1, false));
                }
            }
        }
        fx
    }

    pub fn volume_fx(&self) -> Effect {
        let f = self.now.volume as f32 / 100.0;
        self.player_fx(PCmd::Cmd(format!("{{op:'setVolume',args:[{}]}}", (f * f * 100.0).round())))
    }

    pub fn set_volume(&mut self, v: i32) -> Vec<Effect> {
        self.now.volume = v.clamp(0, 100) as u8;
        if self.parked.is_some() {
            // one volume for both players
            let mut fx = vec![self.volume_fx()];
            fx.extend(self.on_youtube(|s| s.set_volume(v)));
            return fx;
        }
        if self.service_plays() {
            return self.rc("vol", json!({ "v": self.now.volume }));
        }
        vec![self.volume_fx(), self.save_cfg()]
    }

    pub fn sync_next(&self) -> Vec<Effect> {
        if self.player != PlayerState::Ready || self.service_plays() {
            return vec![];
        }
        let id = self.queue.next_id();
        vec![self.player_fx(PCmd::Cmd(format!("{{op:'setNext',id:{}}}", serde_json::to_string(&id).unwrap())))]
    }

    pub fn apply_cookies(&mut self, c: ytune_core::player::Cookies) -> Vec<Effect> {
        let logged = ytune_core::player::is_logged(&c);
        // a remembered sign-in had no cookies: the first real ones count as a change (home, library)
        let was = self.logged && !std::mem::take(&mut self.logged_remembered);
        self.logged = logged;
        let mut fx = vec![Effect::SetCookies(if logged { c } else { Default::default() })];
        if logged {
            fx.push(Effect::Fetch(Req::Account));
            fx.push(Effect::Fetch(Req::NavPlaylists));
        } else {
            self.account.clear();
            self.nav_playlists.clear();
        }
        if logged != was {
            fx.push(Effect::Fetch(Req::Home));
            self.library.loaded_for = None;
            if self.screen == Screen::Library {
                fx.extend(self.load_library());
            }
        }
        fx
    }

    /// Plays queue[i]: now-playing state, cover, and the hidden player.
    pub fn play_index(&mut self, i: usize) -> Vec<Effect> {
        if self.service_plays() {
            return self.rc("play_index", json!({ "i": i }));
        }
        let Some(x) = self.queue.items.get(i).cloned() else { return vec![] };
        let Some(vid) = x["videoId"].as_str().map(String::from) else { return vec![] };
        let mut fx = vec![];
        self.queue.idx = Some(i);
        self.qsel = i;
        // late events of the previous track carry its id; anything else is this track (YouTube
        // may swap a song for its audio/video twin and report the other id)
        self.now.prev = std::mem::replace(&mut self.now.want, vid.clone());
        self.now.ended_for.clear();
        self.now.started = Some(Instant::now());
        self.now.dur = crate::model::parse_t(x["duration"].as_str().unwrap_or("")).unwrap_or(0.0);
        self.now.t = 0.0;
        self.now.t_at = None;
        self.scrobble_start();
        self.now.rating = x["rating"].as_str().unwrap_or("none").to_string();
        let thumb = art_thumb(&x);
        self.cover_url = thumb.clone();
        if !thumb.is_empty() && !self.headless {
            if let Some(CoverSlot::Ready(p)) = self.covers.get(&thumb) {
                // an open album page / search header keeps its own cover's theme
                if self.cfg.theme == "cover" && self.theme_source() == thumb {
                    let pal = theme::from_cover(&p.rgba);
                    self.theme.go(pal, true);
                }
            }
            // a card's small cover may be cached: shown until the big one is here
            fx.extend(self.want_cover(&thumb, crate::app::HIRES_PX));
        }
        if self.logged && self.parked.is_none() {
            fx.push(Effect::Fetch(Req::Rating { vid: vid.clone() }));
        }
        match &self.player {
            PlayerState::Ready => fx.push(self.player_fx(PCmd::Load(vid))),
            PlayerState::Starting => {}
            PlayerState::Off => fx.extend(self.wake_player()),
            PlayerState::BrowseOnly(r) => {
                let r = r.clone();
                self.toast(ytune_core::i18n::trf("Só navegação: {}", &[&r]));
            }
        }
        fx.extend(self.maybe_more());
        fx.extend(self.sync_next());
        fx.extend(self.presence_fx(None));
        // Letra is a panel now: load it with every track
        if !self.headless {
            fx.extend(self.load_lyrics());
        }
        fx
    }

    /// Plays a song now; its radio replaces the queue when `next` answers.
    pub fn start_radio(&mut self, song: Value) -> Vec<Effect> {
        if !song["videoId"].is_string() {
            return vec![];
        }
        if crate::local::is_local(&song) {
            return self.play_local(vec![song], 0);
        }
        if self.parked.is_some() {
            return self.back_to_youtube(|s| s.start_radio(song));
        }
        if self.service_plays() {
            if self.together.asks_pick() {
                return self.ask_pick(song.clone(), "radio", json!({ "song": song }));
            }
            return self.rc("radio", json!({ "song": song }));
        }
        self.queue.gen += 1;
        let gen = self.queue.gen;
        self.queue.set(vec![song.clone()], 0, None);
        let mut fx = self.play_index(0);
        fx.push(Effect::Fetch(Req::Radio { gen, song }));
        fx
    }

    pub fn play_list(&mut self, x: Value) -> Vec<Effect> {
        if self.parked.is_some() {
            return self.back_to_youtube(|s| s.play_list(x));
        }
        if self.remote && self.together.asks_pick() {
            let args = json!({ "x": x });
            return self.ask_pick(x, "play_list", args);
        }
        self.queue.gen += 1;
        self.toast(ytune_core::i18n::trf("Abrindo {}…", &[x["title"].as_str().unwrap_or("")]));
        if self.service_plays() {
            return self.rc("play_list", json!({ "x": x }));
        }
        vec![Effect::Fetch(Req::List { gen: self.queue.gen, x })]
    }

    /// Queue = a page's tracks starting at `i`.
    pub fn play_tracks(&mut self, tracks: Vec<Value>, i: usize, shuffled: bool) -> Vec<Effect> {
        if self.parked.is_some() {
            return self.back_to_youtube(|s| s.play_tracks(tracks, i, shuffled));
        }
        if self.service_plays() {
            let a = json!({ "tracks": tracks, "i": i, "shuffled": shuffled });
            if self.together.asks_pick() {
                if let Some(x) = ytune_core::together::pick_item("play_tracks", &a) {
                    return self.ask_pick(x, "play_tracks", a);
                }
            }
            return self.rc("play_tracks", a);
        }
        let mut q: Vec<Value> = tracks.into_iter().filter(|t| t["kind"] == "song").collect();
        if q.is_empty() {
            return vec![];
        }
        let first = q.get(i).cloned();
        if shuffled {
            super::queue::shuffle(&mut q);
        }
        let q = self.queue.prep(q, &[]);
        let start = if shuffled { 0 } else { first.and_then(|f| q.iter().position(|x| x["videoId"] == f["videoId"])).unwrap_or(0) };
        self.queue.gen += 1;
        self.queue.set(q, start, None);
        self.play_index(start)
    }

    pub fn maybe_more(&mut self) -> Vec<Effect> {
        if self.service_plays() {
            return vec![];
        }
        match self.queue.wants_more() {
            Some(cont) => {
                self.queue.loading_more = true;
                vec![Effect::Fetch(Req::More { gen: self.queue.gen, vid: self.now.want.clone(), cont })]
            }
            None => vec![],
        }
    }

    /// Next (+1) / previous (-1); `auto` = the track ended by itself.
    pub fn go(&mut self, d: isize, auto: bool) -> Vec<Effect> {
        if self.service_plays() {
            return self.rc(if d > 0 { "next" } else { "back" }, json!({}));
        }
        match self.queue.step(d, auto) {
            Step::Play(j) => self.play_index(j),
            // the local queue ended: no radio, the YouTube Music session comes back (paused)
            Step::Radio(_) if self.parked.is_some() => self.leave_local(),
            Step::Radio(x) => self.start_radio(x),
            Step::Nothing => vec![],
        }
    }

    pub fn prev(&mut self) -> Vec<Effect> {
        if self.service_plays() {
            return self.rc("prev", json!({}));
        }
        if self.now.pos() > 3.0 {
            self.seek_to(0.0)
        } else {
            self.go(-1, false)
        }
    }

    pub fn toggle(&mut self) -> Vec<Effect> {
        if self.now.want.is_empty() {
            // nothing loaded yet: play the selection
            return self.activate_selection(true);
        }
        let op = if self.now.playing { "pauseVideo" } else { "playVideo" };
        self.now.playing = !self.now.playing;
        self.now.t = self.now.pos();
        self.now.t_at = Some(Instant::now());
        if self.service_plays() {
            return self.rc("toggle", json!({}));
        }
        if self.hibernating && self.player == PlayerState::Off {
            // the player comes back on this track; `resume` seeks to where it was
            return if self.now.playing { self.wake_player() } else { vec![] };
        }
        vec![self.player_fx(PCmd::Cmd(cmd_str(op, "")))]
    }

    /// Starts the web player (first play, or waking from hibernation); `tui-ready` loads `want`.
    fn wake_player(&mut self) -> Vec<Effect> {
        if self.hibernating {
            self.hibernating = false;
            ytune_core::log::log("service", json!({ "hibernate": false }));
        }
        self.player = PlayerState::Starting;
        vec![Effect::StartPlayer]
    }

    pub fn seek_to(&mut self, t: f64) -> Vec<Effect> {
        self.seek_exact(t.floor())
    }

    /// Like `seek_to` without rounding down to whole seconds (a lyrics line starts mid-second).
    fn seek_exact(&mut self, t: f64) -> Vec<Effect> {
        if self.now.ad || self.now.want.is_empty() {
            return vec![];
        }
        let t = if self.now.dur > 0.0 { t.clamp(0.0, (self.now.dur - 1.0).max(0.0)) } else { t.max(0.0) };
        let t = (t * 1000.0).round() / 1000.0;
        self.now.t = t;
        self.now.t_at = Some(Instant::now());
        self.now.seek_hold = Some((t, Instant::now()));
        if self.service_plays() {
            return self.rc("seek", json!({ "t": t }));
        }
        if self.hibernating && self.player == PlayerState::Off {
            // no player to seek: the position it wakes up at
            self.now.resume = Some((self.now.want.clone(), t));
            return vec![];
        }
        vec![self.player_fx(PCmd::Cmd(format!("{{op:'seek',t:{t}}}")))]
    }

    /// `S` / `:skip`: only presses YouTube's own Skip button, and only once YouTube offers it.
    pub fn skip_ad(&mut self) -> Vec<Effect> {
        if self.now.ad && self.now.can_skip {
            if self.service_plays() {
                return self.rc("skip_ad", json!({}));
            }
            vec![Effect::Player(PCmd::SkipAd)]
        } else if self.now.ad {
            self.toast(ytune_core::i18n::tr("O YouTube ainda não ofereceu o Pular"));
            vec![]
        } else {
            self.toast(ytune_core::i18n::tr("Nenhum anúncio tocando"));
            vec![]
        }
    }

    pub fn rate(&mut self, action: &str) -> Vec<Effect> {
        if self.now.want.is_empty() {
            return vec![];
        }
        if self.parked.is_some() {
            return self.youtube_only();
        }
        if !self.logged {
            self.toast(tr(if action == "dislike" {
                "Entre na sua conta do YouTube Music para marcar como não curti."
            } else {
                "Entre na sua conta do YouTube Music para curtir."
            }));
            return vec![];
        }
        let undo = self.now.rating.clone();
        self.now.rating = match action {
            "like" => "like",
            "dislike" => "dislike",
            _ => "none",
        }
        .into();
        if self.service_plays() {
            return self.rc("rate", json!({ "action": action }));
        }
        let mut fx = vec![Effect::Fetch(Req::Rate { vid: self.now.want.clone(), action: action.into(), undo })];
        if action == "dislike" {
            self.queue.banned.insert(self.now.want.clone());
            fx.extend(self.go(1, false));
        }
        fx.extend(self.presence_fx(None));
        fx
    }

    pub fn load_lyrics(&mut self) -> Vec<Effect> {
        let vid = self.now.want.clone();
        if vid.is_empty() {
            self.lyrics.msg = tr("Toque uma música para ver a letra.");
            return vec![];
        }
        if self.lyrics.vid == vid {
            return vec![];
        }
        if self.parked.is_some() {
            self.lyrics = Lyrics { vid, msg: tr("Músicas locais não têm letra."), ..Default::default() };
            return vec![];
        }
        self.lyrics = Lyrics { vid: vid.clone(), msg: tr("Carregando letra…"), ..Default::default() };
        let x = self.queue.current().filter(|x| x["videoId"].as_str() == Some(vid.as_str())).cloned().unwrap_or(Value::Null);
        vec![Effect::Fetch(Req::Lyrics { vid, x, fallback: self.cfg.lyrics_fallback })]
    }

    /// Seeks to the start of synced lyrics line `i` (a click, or Enter on the ↑/↓ pick). The seek
    /// bar's rules: nothing during an ad, and a "Ouvir junto" guest can't move the host's position
    /// (a DJ neither: the service refuses a guest's seek, the room protocol has no seek op for DJs).
    /// Plain lyrics: nothing.
    pub fn lyric_seek(&mut self, i: usize) -> Vec<Effect> {
        if !self.lyrics.synced || self.lyrics.vid != self.now.want || self.now.ad {
            return vec![];
        }
        let Some(ms) = self.lyrics.lines.get(i).and_then(|l| l.1) else { return vec![] };
        if self.together.following() {
            self.toast(tr("Ouvindo junto: quem escolhe as músicas é o anfitrião"));
            return vec![];
        }
        self.lyrics.manual = false;
        self.lyrics.sel = None;
        self.seek_exact(ms as f64 / 1000.0)
    }

    /// Index of the synced line being sung.
    pub fn lyric_line(&self) -> Option<usize> {
        if !self.lyrics.synced || self.lyrics.vid != self.now.want {
            return None;
        }
        let ms = (self.now.pos() * 1000.0) as u64;
        self.lyrics.lines.iter().rposition(|(_, at)| at.map(|a| a <= ms).unwrap_or(false))
    }

    pub fn time_text(&self) -> (String, String) {
        let d = if self.now.dur > 0.0 { fmt_t(self.now.dur) } else { "-:--".into() };
        (fmt_t(self.now.pos()), d)
    }

    /// Client mode: the effect that sends `cmd` to the service.
    pub fn rc(&self, cmd: &str, args: Value) -> Vec<Effect> {
        vec![Effect::Remote(json!({ "cmd": cmd, "args": args }))]
    }

    pub fn mute(&mut self) -> Vec<Effect> {
        self.now.muted = !self.now.muted;
        if self.service_plays() {
            return self.rc("mute", json!({ "on": self.now.muted }));
        }
        vec![self.player_fx(PCmd::Cmd(cmd_str(if self.now.muted { "mute" } else { "unMute" }, "")))]
    }

    pub fn shuffle(&mut self) -> Vec<Effect> {
        if self.service_plays() {
            return self.rc("shuffle", json!({}));
        }
        self.queue.toggle_shuffle();
        self.toast(format!("{}: {}", tr("Aleatório"), if self.queue.shuffle { "on" } else { "off" }));
        let mut fx = self.sync_next();
        if self.parked.is_none() {
            fx.push(self.save_cfg());
        }
        fx
    }

    /// `None` cycles off / all / one.
    pub fn repeat(&mut self, r: Option<u8>) -> Vec<Effect> {
        if self.service_plays() {
            return self.rc("repeat", json!({ "r": r }));
        }
        match r {
            Some(r) => self.queue.repeat = r.min(2),
            None => {
                self.queue.cycle_repeat();
                self.toast(ytune_core::i18n::trf("Repetir: {}", &[&tr(["não", "todas", "uma"][self.queue.repeat as usize])]));
            }
        }
        let mut fx = self.sync_next();
        if self.parked.is_none() {
            fx.push(self.save_cfg());
        }
        fx
    }

    /// "Add to queue" (`next` = "Play next"); an empty queue starts the song's radio.
    pub fn enqueue(&mut self, x: Value, next: bool) -> Vec<Effect> {
        match (crate::local::is_local(&x), self.parked.is_some()) {
            // each kind only goes into its own queue
            (true, false) => return self.play_local(vec![x], 0),
            (false, true) => return self.on_youtube(|s| s.enqueue(x, next)),
            _ => {}
        }
        let title = x["title"].as_str().unwrap_or("").to_string();
        if self.queue.items.is_empty() {
            return self.start_radio(x);
        }
        if next {
            self.toast(ytune_core::i18n::trf("Toca em seguida: {}", &[&title]));
        } else if self.queue.items.iter().all(|y| y["videoId"] != x["videoId"]) {
            self.toast(ytune_core::i18n::trf("Adicionada à fila: {}", &[&title]));
        }
        if self.service_plays() {
            return self.rc(if next { "queue_next" } else { "queue_add" }, json!({ "x": x }));
        }
        if next {
            self.queue.insert_next(x);
        } else {
            self.queue.push(x);
        }
        self.sync_next()
    }

    pub fn queue_remove(&mut self, i: usize) -> Vec<Effect> {
        if self.queue.idx == Some(i) {
            self.toast(tr("A música tocando fica na fila"));
            return vec![];
        }
        if self.service_plays() {
            return self.rc("queue_remove", json!({ "i": i }));
        }
        if !self.queue.remove(i) {
            return vec![];
        }
        self.qsel = self.qsel.min(self.queue.items.len().saturating_sub(1));
        let mut fx = self.sync_next();
        fx.extend(self.maybe_more());
        fx
    }

    pub fn queue_move(&mut self, from: usize, to: usize) -> Vec<Effect> {
        let n = self.queue.items.len();
        if from >= n || to >= n || from == to {
            return vec![];
        }
        self.qsel = to;
        if self.service_plays() {
            return self.rc("queue_move", json!({ "from": from, "to": to }));
        }
        self.queue.move_item(from, to);
        self.sync_next()
    }

    pub fn queue_clear(&mut self) -> Vec<Effect> {
        self.qsel = 0;
        if self.service_plays() {
            return self.rc("queue_clear", json!({}));
        }
        self.queue.clear();
        self.sync_next()
    }

    /// Searches songs for `q` and plays the first one with its radio.
    pub fn play_query(&mut self, q: String) -> Vec<Effect> {
        if self.parked.is_some() {
            return self.back_to_youtube(|s| s.play_query(q));
        }
        if self.service_plays() {
            return self.rc("play_query", json!({ "q": q }));
        }
        self.queue.gen += 1;
        vec![Effect::Fetch(Req::PlayQuery { gen: self.queue.gen, q })]
    }

    pub fn login(&mut self) -> Vec<Effect> {
        if self.remote {
            return self.rc("login", json!({}));
        }
        if self.player != PlayerState::Ready {
            self.toast(tr("Entrar precisa do player"));
            return vec![];
        }
        vec![Effect::Player(PCmd::Login)]
    }

    pub fn logout(&mut self) -> Vec<Effect> {
        if self.remote {
            return self.rc("logout", json!({}));
        }
        vec![Effect::Logout]
    }

    pub fn reload(&mut self) -> Vec<Effect> {
        if self.view == View::Browse && self.screen == Screen::Library && self.pages.is_empty() && self.on_local_tab() {
            self.local_songs = None;
            self.library.loaded_for = None;
            return self.load_library();
        }
        if self.now.want.is_empty() {
            return if self.headless { vec![] } else { vec![Effect::Fetch(Req::Home)] };
        }
        if self.service_plays() {
            return self.rc("reload", json!({}));
        }
        vec![self.player_fx(PCmd::Reload(self.now.want.clone()))]
    }

    /// Pause (or play) only when it is not already in that state.
    pub fn set_playing(&mut self, on: bool) -> Vec<Effect> {
        if self.now.want.is_empty() || self.now.playing == on {
            return vec![];
        }
        self.toggle()
    }

    /// A command from the system media controls: the same actions as the CLI (session.rs).
    pub fn media_cmd(&mut self, c: ytune_media::MediaCmd) -> Vec<Effect> {
        use ytune_media::MediaCmd as M;
        match c {
            // a media key with nothing loaded does nothing (no surprise playback of a selection)
            M::Toggle if self.now.want.is_empty() => vec![],
            M::Toggle => self.toggle(),
            M::Play => self.set_playing(true),
            M::Pause => self.set_playing(false),
            M::Stop => {
                let mut fx = self.set_playing(false);
                fx.extend(self.seek_to(0.0));
                fx
            }
            M::Next => self.go(1, false),
            M::Prev => self.prev(),
            M::SetPosition(t) => self.seek_to(t.as_secs_f64()),
            M::Raise | M::Quit => vec![],
        }
    }

    /// What the system media controls show; None = nothing loaded.
    pub fn media_info(&self) -> Option<ytune_media::MediaInfo> {
        let x = self.queue.current()?;
        if self.now.want.is_empty() {
            return None;
        }
        Some(ytune_media::MediaInfo {
            track_id: self.now.want.clone(),
            title: x["title"].as_str().unwrap_or("").into(),
            artist: crate::model::song_sub(x),
            album: x["album"].as_str().filter(|a| !a.is_empty()).map(String::from),
            // a local song's cover has no URL the system could load
            cover_url: if crate::local::is_local(x) { String::new() } else { crate::model::art_thumb(x) },
            duration: self.now.dur,
            playing: self.now.playing && !self.now.ad,
            position: self.now.pos(),
        })
    }
}
