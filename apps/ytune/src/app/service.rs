// Client mode (the default): the hidden official player, the queue and the integrations (Discord,
// media controls, ListenBrainz) run in the YTune background service (`ytune-lite service`, on the
// same pipe / socket as the TUI's). This app builds lists (radio, playlists, search) and sends
// play / queue commands; it mirrors the service's `queue` / `now` / `session` events into its state
// and still reads the raw player events (time, ads, page) through the player link for the UI.
// Local mode (settings.json "player_service": false, or YTUNE_PLAYER=local) keeps the in-process
// player and integrations; a front end that embeds the player (e.g. mobile) works the same way.
// If the service cannot host the player, the app falls back to its in-process player and starts
// its own integrations (Discord, scrobbling, media controls) for as long as that lasts; it keeps
// looking for the service and, once one answers again, stops them and hands back (at the next
// track, or at once when nothing plays) so presence and scrobbles never come from both.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use ytune_core::queue::{video_id, Queue};
use ytune_service::{client, daemon, ipc, proto, remote};

static SERVICE: AtomicBool = AtomicBool::new(false);
/// The connected service owns the queue (cap `queue`); a player-only service leaves it here.
static QUEUE_HOST: AtomicBool = AtomicBool::new(true);

/// The service's sign-in, from its last `session` (see `login_code`).
static LOGIN: AtomicU8 = AtomicU8::new(LOGIN_NONE);
const LOGIN_NONE: u8 = 0;
const LOGIN_OUT: u8 = 1;
const LOGIN_IN: u8 = 2;
/// Not read from the player yet, but the service remembers a signed-in account.
const LOGIN_REMEMBERED: u8 = 3;

/// The sign-in a `session` reports: the player's (`logged_live`) when read, else the remembered
/// one (`logged`); a service without `logged_live` (older) only has the live value.
pub fn login_code(session: &Value) -> u8 {
    let live = if session.get("logged_live").is_some() { &session["logged_live"] } else { &session["logged"] };
    match live.as_bool() {
        Some(true) => LOGIN_IN,
        Some(false) => LOGIN_OUT,
        None if session["logged"] == true => LOGIN_REMEMBERED,
        None => LOGIN_NONE,
    }
}

/// Signed-out cookies from the service are not trusted while it only remembers a signed-in
/// account (its player has not read the profile yet): the app keeps showing the account.
/// The service's last reported sign-in code (diagnostics).
pub fn login_state() -> u8 {
    LOGIN.load(Ordering::SeqCst)
}

pub fn ignore_signed_out_cookies() -> bool {
    LOGIN.load(Ordering::SeqCst) == LOGIN_REMEMBERED
}

/// The mode from the env switch, else the setting (client mode by default).
pub fn wanted(env: Option<&str>, setting: Option<bool>) -> bool {
    match env {
        Some("service") => true,
        Some("local") => false,
        _ => setting.unwrap_or(true),
    }
}

/// At startup: picks the mode. In client mode the link (and the service, if none answers) starts
/// on a worker thread once the window is up (`App::link_service`).
pub fn configure(settings: &Value) {
    let on = wanted(std::env::var("YTUNE_PLAYER").ok().as_deref(), settings["player_service"].as_bool());
    SERVICE.store(on, Ordering::SeqCst);
    log("service-mode", json!({ "client": on }));
}

/// Client mode and the service is usable: no local integrations, no local player.
pub fn client() -> bool {
    !local_integrations(SERVICE.load(Ordering::SeqCst), remote::failed())
}

/// Client mode chosen, but the service failed: the in-process player stands in.
pub fn fallback() -> bool {
    SERVICE.load(Ordering::SeqCst) && remote::failed()
}

/// Whether this app runs Discord, scrobbling and the media controls itself.
pub fn local_integrations(service_mode: bool, failed: bool) -> bool {
    !service_mode || failed
}

/// Fallback with a service answering again: hand back now? Not in the middle of a track (the
/// listen would be split between two scrobblers): at the next track, or when nothing plays.
pub fn hand_back_now(fallback: bool, back: bool, playing: bool, new_track: bool) -> bool {
    fallback && back && (new_track || !playing)
}

/// How often the fallback looks for the service (a restarted one resumes playing: found quickly,
/// the in-process player stops before two play at once).
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// After the service's stream ended with no restart notice, how long to wait for it before
/// starting one (it may be coming back by itself).
const GONE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Fallback with a service answering again: a service that resumed a hand-over and plays is taken
/// back at once (else both would play); otherwise the usual rule (`hand_back_now`).
pub fn hand_back_at_once(restored: bool, service_playing: bool) -> bool {
    restored && service_playing
}

/// Client mode with a service that owns the queue: no local auto-advance.
pub fn queue_remote() -> bool {
    client() && QUEUE_HOST.load(Ordering::SeqCst)
}

/// The player for `first`: the service's in client mode (with its link for service commands),
/// else the in-process one.
pub fn start_player(first: &str, on_msg: Rc<dyn Fn(Value)>) -> (Rc<dyn PlayerBackend>, Option<Rc<remote::RemotePlayer>>) {
    if client() {
        let post: remote::Post = Arc::new(|f| {
            let _ = slint::invoke_from_event_loop(f);
        });
        let r = remote::RemotePlayer::start(ipc::endpoint(), Arc::new(daemon::spawn_detached), post, first, on_msg);
        return (r.clone(), Some(r));
    }
    super::diag::profile_open("player");
    (Player::start(data_dir().join("webview"), first, on_msg), None)
}

/// `ytune-lite service` (or `--service`): this binary hosts the background service (queue, player,
/// integrations); started detached by the app in client mode. The very same session as `ytune on`
/// (`ytune_service::serve`): whichever binary started it, every front end shares it.
pub fn run_service() -> i32 {
    match ytune_service::serve(ipc::endpoint(), env!("CARGO_PKG_VERSION")) {
        Ok(()) | Err(ytune_service::StartError::AlreadyRunning) => 0,
        Err(ytune_service::StartError::Other(e)) => {
            log("error", json!({ "where": "service", "e": e }));
            1
        }
    }
}

/// settings.json key of "Continuar tocando ao sair" (default off).
pub const KEEP_PLAYING_KEY: &str = "keep_playing_on_quit";

/// Quitting leaves the service playing (else it stops when no other client uses it).
pub fn keep_playing(s: &Value) -> bool {
    s[KEEP_PLAYING_KEY].as_bool().unwrap_or(false)
}

/// Idle minutes offered in Settings (0 = never); the index is the Seg's.
pub const IDLE_CHOICES: [u32; 5] = [0, 5, 10, 30, 60];

pub fn idle_index(m: u32) -> i32 {
    IDLE_CHOICES.iter().position(|c| *c == m).unwrap_or(2) as i32
}

/// The settings the service acts on, from settings.json (`config` command).
pub fn service_config(s: &Value) -> Value {
    let badge = s["discord_badge"].as_array().map(|b| json!([b.first().and_then(|v| v.as_u64()).unwrap_or(0), b.get(1).and_then(|v| v.as_u64()).unwrap_or(0)]));
    json!({
        "discord": s["discord"].as_bool().unwrap_or(true),
        "discord_bar": s["discord_bar"].as_str().unwrap_or("full"),
        "badge": badge.unwrap_or(json!([0, 0])),
        "scrobble": s["scrobble"].as_bool().unwrap_or(false),
        "auto_skip_ads": s["skip_mode"].as_i64().unwrap_or(2) == 2,
        "idle_minutes": s["idle_minutes"].as_u64().unwrap_or(ytune_service::policy::DEFAULT_IDLE_MINUTES as u64).min(24 * 60),
        "room_likes": s["room_likes"].as_bool().unwrap_or(true),
        "skip_ai": s["skip_ai"].as_bool().unwrap_or(false),
        "ai_scan": s["ai_scan"].as_bool().unwrap_or(false),
        "local_share": s["local_share"].as_bool().unwrap_or(true),
        "local_art": s["local_art"].as_bool().unwrap_or(true),
    })
}

/// A row YouTube labels "made with AI": marked on the item, or among the ids the service found.
pub fn is_ai(x: &Value, ids: &HashSet<String>, scan: bool) -> bool {
    scan && (x["ai"] == true || x["videoId"].as_str().is_some_and(|v| ids.contains(v)))
}

/// The service's `ai_ids` (a `now` part), when present.
pub fn ai_ids(now: &Value) -> Option<HashSet<String>> {
    Some(now["ai_ids"].as_array()?.iter().filter_map(|v| v.as_str().map(String::from)).collect())
}

/// Settings keys the service cares about.
pub fn is_service_key(k: &str) -> bool {
    matches!(k, "discord" | "discord_bar" | "discord_badge" | "scrobble" | "skip_mode" | "idle_minutes" | "room_likes" | "skip_ai" | "ai_scan" | "local_share" | "local_art")
}

/// What the app does with a mirrored queue part.
#[derive(Debug, PartialEq)]
pub enum QueueSync {
    /// same tracks: only the index / modes move
    Index(Option<usize>),
    /// different tracks: the list is replaced
    Replace(Vec<Value>, Option<usize>),
}

/// Compares the service's queue with the app's (by video id, in order).
pub fn queue_sync(mine: &[Value], theirs: &Queue) -> QueueSync {
    let same = mine.len() == theirs.items.len() && mine.iter().zip(&theirs.items).all(|(a, b)| video_id(a) == video_id(b));
    if same {
        QueueSync::Index(theirs.idx)
    } else {
        QueueSync::Replace(theirs.items.clone(), theirs.idx)
    }
}

/// The service's volume (wire unit: integer percent 0-100, as front ends show it) as the app's
/// slider value (0..1), when it differs from what the slider shows.
pub fn mirror_volume(now: &Value, cur: f32) -> Option<f32> {
    let v = now["volume"].as_i64()?.clamp(0, 100);
    (v != (cur * 100.0).round() as i64).then(|| v as f32 / 100.0)
}

/// A mirrored `now` part: the track that plays now, when it is another than the app shows.
pub fn now_changed(now: &Value, want: &str) -> Option<(usize, String)> {
    let w = now["want"].as_str().filter(|w| !w.is_empty())?;
    let i = now["idx"].as_u64()? as usize;
    (w != want).then(|| (i, w.to_string()))
}

impl App {
    /// Starts Discord, scrobbling and the media controls here (local mode at startup, or the
    /// fallback); nothing when they already run.
    pub(super) fn start_local_integrations(&self) {
        let s = self.settings.borrow().clone();
        let mut started = false;
        if self.discord.borrow().is_none() {
            *self.discord.borrow_mut() = Some(Discord::start(s["discord"].as_bool().unwrap_or(true), discord::Bar::from_str(s["discord_bar"].as_str().unwrap_or("full"))));
            started = true;
        }
        if self.scrobbler.borrow().is_none() {
            let mut sc = scrobble::start(s["scrobble"].as_bool().unwrap_or(false));
            // the playing track counts from here (the service's scrobbler had the part before)
            let cur = { let st = self.st.borrow(); st.idx.and_then(|i| st.queue.get(i).cloned()).map(|x| (st.want.clone(), x)) };
            if let Some((vid, x)) = cur.filter(|(v, _)| !v.is_empty()) {
                sc.track_start(scrobble::track_of(&vid, &x));
            }
            *self.scrobbler.borrow_mut() = Some(sc);
            started = true;
        }
        if !self.media_on.replace(true) {
            crate::os::media_start(|c| with_app(|a| a.media_cmd(c)));
            started = true;
        }
        if started {
            self.st.borrow_mut().presence = None;
            log("local-integrations", json!({ "on": true }));
            self.scrobble_ui_sync();
        }
    }

    /// Stops this app's Discord (its presence is cleared), scrobbler and media controls.
    pub(super) fn stop_local_integrations(&self) {
        let d = self.discord.borrow_mut().take();
        let sc = self.scrobbler.borrow_mut().take();
        if let Some(mut sc) = sc {
            sc.track_stop();
        }
        let had = d.is_some() || self.media_on.get();
        drop(d);
        if self.media_on.replace(false) {
            crate::os::media_stop();
        }
        self.st.borrow_mut().presence = None;
        self.sent_hue.set(None);
        if had {
            log("local-integrations", json!({ "on": false }));
        }
    }

    /// The service failed in client mode: the in-process player takes over with its integrations,
    /// and the app keeps looking for the service.
    pub(super) fn fall_back(self: &Rc<Self>) {
        if !fallback() {
            return;
        }
        self.start_local_integrations();
        if self.svc_watch.running() {
            return;
        }
        log("service-fallback", json!({}));
        if ytune_core::diag::on() {
            super::diag::link("fallback", json!({}));
        }
        let w = Rc::downgrade(self);
        self.svc_watch.start(slint::TimerMode::Repeated, WATCH_EVERY, move || {
            let Some(a) = w.upgrade() else { return };
            if !fallback() {
                a.svc_watch.stop();
                return;
            }
            std::thread::spawn(|| {
                // only a running service: the fallback never starts one again by itself
                let ep = ipc::endpoint();
                let ok = ipc::alive(&ep).is_some_and(|h| client::check_hello(&h, &[proto::CAP_PLAYER, proto::CAP_TOGETHER_V5, proto::CAP_SAVE_QUEUE]).is_ok());
                if ok {
                    let st = ipc::Client::connect(&ep).and_then(|mut c| c.call("status", json!({}))).unwrap_or(Value::Null);
                    let at_once = hand_back_at_once(st["session"]["restored"] == true, st["time"]["playing"] == true);
                    let _ = slint::invoke_from_event_loop(move || with_app(|a| a.service_seen(at_once)));
                }
            });
        });
    }

    /// Fallback: a service answers again. `at_once`: it resumed a hand-over and plays.
    fn service_seen(self: &Rc<Self>, at_once: bool) {
        if !fallback() {
            return;
        }
        if !self.svc_back.replace(true) {
            log("service-back", json!({ "playing": self.st.borrow().playing, "at_once": at_once }));
        }
        if at_once || hand_back_now(true, true, self.st.borrow().playing, false) {
            self.hand_back();
            // nothing plays: mirror what the service has (an empty one takes the app's queue)
            self.svc_adopt.set(true);
            self.link_service();
        }
    }

    /// Before a new track plays: a pending hand back happens now (the track then goes to the
    /// service). True when it did.
    pub(super) fn hand_back_before_track(self: &Rc<Self>) -> bool {
        if !hand_back_now(fallback(), self.svc_back.get(), self.st.borrow().playing, true) {
            return false;
        }
        self.hand_back();
        true
    }

    /// Leaves the fallback: the local integrations stop first (no double presence / scrobble),
    /// then the in-process player goes and client mode is back.
    fn hand_back(self: &Rc<Self>) {
        log("service-handback", json!({}));
        self.svc_watch.stop();
        self.svc_back.set(false);
        self.stop_local_integrations();
        remote::reset_failed();
        self.link.borrow_mut().take();
        if let Some(old) = self.player.borrow_mut().take() {
            // silent at once: the service may already be playing
            old.cmd("{op:'pauseVideo'}");
            Timer::single_shot(std::time::Duration::from_millis(200), move || drop(old));
        }
        self.set_playing(false);
    }

    /// Client mode, the service's stream ended: the link goes, and the app links up again as soon
    /// as a service answers (`restarting`: it announced a hand-over, so give the next one time to
    /// come; else a short wait), starting one if none came. Never the in-process player here: a
    /// restarted service resumes the track itself, and the fallback only follows a failed start.
    pub(super) fn await_service(self: &Rc<Self>, restarting: bool) {
        self.link.borrow_mut().take();
        if let Some(old) = self.player.borrow_mut().take() {
            Timer::single_shot(std::time::Duration::from_millis(200), move || drop(old));
        }
        self.ui.set_login_open(false);
        self.set_playing(false);
        let wait = if restarting { client::RESTART_WAIT } else { GONE_WAIT };
        log("service-await", json!({ "restarting": restarting, "wait_s": wait.as_secs() }));
        if ytune_core::diag::on() {
            super::diag::link("gone", json!({ "restarting": restarting, "wait_s": wait.as_secs() }));
        }
        std::thread::spawn(move || {
            let ep = ipc::endpoint();
            ipc::wait_until(|| ipc::alive(&ep).is_some(), wait);
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.relink_service()));
        });
    }

    /// Links up with the service again after it went away (starting it if none answers), with the
    /// app's queue ready to hand over should it come back empty.
    pub(super) fn relink_service(self: &Rc<Self>) {
        if self.player.borrow().is_some() || !service::queue_remote() {
            return;
        }
        let plan = {
            let st = self.st.borrow();
            client::resume_plan(&st.queue, st.idx, st.shuffle, st.t)
        };
        log("service-relink", json!({ "resume_steps": plan.len() }));
        if ytune_core::diag::on() {
            super::diag::link("relink", json!({ "resume_steps": plan.len() }));
        }
        *self.svc_resume.borrow_mut() = plan;
        self.spawn_player("");
    }

    /// Client mode: links up with the service at startup (starting it when none answers) so the
    /// app mirrors what it plays (also after the app restarted while the service kept playing).
    pub(super) fn link_service(self: &Rc<Self>) {
        if !client() || self.player.borrow().is_some() {
            return;
        }
        self.spawn_player("");
    }

    /// Starts the player (the service link in client mode) and wires the mirror.
    pub(super) fn spawn_player(self: &Rc<Self>, first: &str) {
        let Some(m) = self.on_msg.borrow().clone() else { return };
        let (p, link) = start_player(first, m);
        if ytune_core::diag::on() {
            super::diag::link("spawn", json!({ "linked": link.is_some(), "first": !first.is_empty() }));
        }
        if let Some(l) = &link {
            let w = Rc::downgrade(self);
            l.on_service(Rc::new(move |v| {
                if let Some(a) = w.upgrade() {
                    a.service_event(v);
                }
            }));
        }
        *self.player.borrow_mut() = Some(p);
        *self.link.borrow_mut() = link;
    }

    /// Sends a service command (client mode only).
    pub(super) fn svc(&self, cmd: &str, args: Value) -> bool {
        if !client() {
            return false;
        }
        match self.link.borrow().as_ref() {
            Some(l) => {
                l.call(cmd, args);
                true
            }
            None => false,
        }
    }

    /// Pushes the service settings (client mode).
    pub(super) fn push_service_config(&self) {
        let c = service_config(&self.settings.borrow());
        self.svc("config", c);
    }

    /// The queue rows follow the service's "made with AI" ids.
    pub(super) fn refresh_queue_ai(&self) {
        let items: Vec<Value> = self.st.borrow().queue.clone();
        let ids = self.st.borrow().ai_ids.clone();
        let scan = self.st.borrow().ai_scan;
        for (i, x) in items.iter().enumerate().take(self.queue_model.row_count()) {
            let Some(mut r) = self.queue_model.row_data(i) else { continue };
            let ai = is_ai(x, &ids, scan);
            if r.ai != ai {
                r.ai = ai;
                self.queue_model.set_row_data(i, r);
            }
        }
    }

    /// Hands the app's queue to the service (it keeps the playing track); `new` = another list.
    pub(super) fn push_queue(&self, new: bool) {
        if !queue_remote() {
            return;
        }
        let (tracks, idx, shuffle) = {
            let st = self.st.borrow();
            (st.queue.clone(), st.idx, st.shuffle)
        };
        self.svc("queue_set", json!({ "tracks": tracks, "idx": idx, "shuffle": shuffle, "new": new }));
    }

    /// One event of the service (client mode): the queue and the playing track follow it.
    /// The service's sign-in into the account chip, even while its player is off: a remembered
    /// account shows at once; the real cookies are fetched when the player read them.
    fn mirror_login(self: &Rc<Self>, d: &Value) {
        if d.is_null() || (d.get("logged").is_none() && d.get("logged_live").is_none()) {
            return;
        }
        let code = login_code(d);
        let before = LOGIN.swap(code, Ordering::SeqCst);
        let logged = self.st.borrow().logged;
        if ytune_core::diag::on() && code != before {
            let action = if code == LOGIN_REMEMBERED && !logged {
                "show_remembered"
            } else if code == LOGIN_IN && before != LOGIN_IN && !logged {
                "service_cookies"
            } else {
                "none"
            };
            super::diag::service_session(d, before, code, logged, action);
        }
        if code == LOGIN_REMEMBERED && !logged {
            self.ui.set_logged(true);
            if let Some(n) = d["account"].as_str().filter(|n| !n.is_empty()) {
                self.ui.set_account_name(n.into());
            }
        }
        if code == LOGIN_IN && before != LOGIN_IN && !logged {
            self.service_cookies(1);
        }
    }

    pub(super) fn service_event(self: &Rc<Self>, v: Value) {
        let d = &v["data"];
        // "state" is split into queue/now/session below and those come back through here
        if ytune_core::diag::on() {
            super::diag::service_ev(v["ev"].as_str().unwrap_or(""), d);
        }
        if v["ev"] == "session" {
            self.mirror_login(d);
            self.mirror_together(&d["together"]);
        }
        if v["ev"] == "now" && !d.is_null() {
            self.ui.set_now_ai(self.st.borrow().ai_scan && d["ai"] == true);
            if let Some(ids) = ai_ids(d).filter(|ids| *ids != self.st.borrow().ai_ids) {
                self.st.borrow_mut().ai_ids = ids;
                self.refresh_queue_ai();
            }
        }
        if v["ev"] == "now" {
            let cur = self.st.borrow().volume;
            if let Some(f) = mirror_volume(d, cur) {
                self.show_volume(f);
            }
        }
        match v["ev"].as_str().unwrap_or("") {
            "hello" => {
                let q = client::has_cap(d, proto::CAP_QUEUE);
                QUEUE_HOST.store(q, Ordering::SeqCst);
                log("service-link", json!({ "version": d["version"], "caps": d["caps"], "queue_host": q }));
                if ytune_core::diag::on() {
                    super::diag::link("hello", json!({ "queue_host": q }));
                }
                self.push_service_config();
            }
            // the service's settings: its music folders are the ones Library > Locais shows
            "config" => self.adopt_local_dirs(d),
            // the service read a different cookie jar: browse with that one
            "cookies_changed" => self.service_cookies_changed(d),
            "state" => {
                for k in ["queue", "now", "session"] {
                    self.service_event(json!({ "ev": k, "data": d[k] }));
                }
            }
            "queue" if queue_remote() => {
                let q = Queue::from_json(d);
                // a fresh service's empty queue never wipes the list the app is about to hand over
                if q.items.is_empty() && !self.st.borrow().queue.is_empty() {
                    // it went away and came back empty (no hand-over): give it the queue again,
                    // on the same track and second
                    let plan = std::mem::take(&mut *self.svc_resume.borrow_mut());
                    if !plan.is_empty() {
                        log("service-resume", json!({ "steps": plan.len() }));
                        for (cmd, args) in plan {
                            self.svc(cmd, args);
                        }
                        return;
                    }
                    // handed back while idle: the empty service takes the app's list
                    if self.svc_adopt.replace(false) {
                        self.push_queue(true);
                    }
                    return;
                }
                self.svc_adopt.set(false);
                // it resumed a hand-over (or kept its queue): that one plays, nothing to resend
                self.svc_resume.borrow_mut().clear();
                self.mirror_queue(&q);
            }
            "now" if queue_remote() => {
                let want = self.st.borrow().want.clone();
                if let Some((i, id)) = now_changed(d, &want) {
                    // the service moved on (the track ended, a media key...): show that track
                    if self.st.borrow().queue.get(i).map(|x| video_id(x) == id).unwrap_or(false) {
                        log("mirror-now", json!({ "i": i, "id": id }));
                        self.show_index(i);
                        self.maybe_more();
                    }
                }
            }
            "session" if queue_remote() => {
                let ended = d["ended"] == true;
                if ended && !self.ended_seen.get() {
                    // the queue ran out: a fresh radio from the last track, as in local mode
                    let cur = { let st = self.st.borrow(); st.idx.and_then(|i| st.queue.get(i).cloned()) };
                    log("queue-end", json!({ "radio": cur.is_some(), "via": "service" }));
                    if let Some(x) = cur {
                        self.start_radio(x);
                    }
                }
                self.ended_seen.set(ended);
            }
            "toast" => {
                if let Some(t) = d["text"].as_str() {
                    self.toast(t);
                }
            }
            "scrobble" => self.scrobble_remote(d),
            // "Salvar" on the queue panel: the service's answers (and refusals)
            "save_queue_options" | "save_queue" => self.save_event(v["ev"].as_str().unwrap_or(""), d),
            "error" if d["cmd"].as_str().is_some_and(|c| c.starts_with("save_queue")) => self.save_event("error", d),
            _ => {}
        }
    }

    /// The service's queue into the app's state and list (no command goes back).
    fn mirror_queue(self: &Rc<Self>, q: &Queue) {
        let sync = queue_sync(&self.st.borrow().queue, q);
        match sync {
            QueueSync::Index(idx) => self.st.borrow_mut().idx = idx,
            QueueSync::Replace(items, idx) => {
                let rows: Vec<Item> = items.iter().map(|x| self.item(x, ROW)).collect();
                self.queue_model.set_vec(rows);
                let mut st = self.st.borrow_mut();
                st.queue = items;
                st.idx = idx;
            }
        }
        if self.st.borrow().repeat != q.repeat {
            self.st.borrow_mut().repeat = q.repeat;
            self.ui.set_repeat(q.repeat as i32);
        }
        self.mark_playing();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Value {
        json!({ "videoId": id, "title": id })
    }

    #[test]
    fn volume_mirrors_the_percent_the_tui_set() {
        // "ytune vol 40" in the TUI: the desktop bar shows 40% too (not the page's squared 16)
        assert_eq!(mirror_volume(&json!({ "volume": 40 }), 0.8), Some(0.4));
        assert_eq!(mirror_volume(&json!({ "volume": 40 }), 0.4), None, "already there");
        assert_eq!(mirror_volume(&json!({ "want": "x" }), 0.4), None, "no volume in the event");
        assert_eq!(mirror_volume(&json!({ "volume": 0 }), 0.4), Some(0.0));
    }

    #[test]
    fn env_switch_wins_over_setting() {
        assert!(wanted(None, None), "client mode is the default");
        assert!(!wanted(None, Some(false)), "local mode stays selectable");
        assert!(wanted(Some("service"), Some(false)));
        assert!(!wanted(Some("local"), Some(true)));
        assert!(wanted(Some("other"), None));
    }

    #[test]
    fn settings_reach_the_service() {
        let c = service_config(&json!({ "discord": false, "discord_bar": "elapsed", "discord_badge": [1, 4], "scrobble": true, "skip_mode": 1, "idle_minutes": 30 }));
        assert_eq!(c, json!({ "discord": false, "discord_bar": "elapsed", "badge": [1, 4], "scrobble": true, "auto_skip_ads": false, "idle_minutes": 30, "room_likes": true, "skip_ai": false, "ai_scan": false, "local_share": true, "local_art": true }));
        assert_eq!(service_config(&json!({ "room_likes": false }))["room_likes"], false);
        assert_eq!(service_config(&json!({ "skip_ai": true }))["skip_ai"], true);
        assert!(is_service_key("skip_ai"));
        assert!(is_service_key("ai_scan"));
        assert_eq!(service_config(&json!({ "ai_scan": true }))["ai_scan"], true);
        assert!(is_service_key("room_likes"));
        let d = service_config(&json!({}));
        assert_eq!(d["auto_skip_ads"], true);
        assert_eq!(d["idle_minutes"], 10);
        assert!(is_service_key("idle_minutes") && !is_service_key("volume"));
        assert_eq!(idle_index(30), 3);
        assert_eq!(idle_index(7), 2, "an unknown value shows the default");
    }

    #[test]
    fn fallback_runs_its_own_integrations() {
        assert!(local_integrations(false, false), "local mode");
        assert!(!local_integrations(true, false), "client mode: the service runs them");
        assert!(local_integrations(true, true), "client mode fallen back to the in-process player");
    }

    #[test]
    fn a_restored_playing_service_is_taken_back_at_once() {
        assert!(hand_back_at_once(true, true), "both would play: the in-process player stops now");
        assert!(!hand_back_at_once(true, false), "paused: the usual rule");
        assert!(!hand_back_at_once(false, true), "an ordinary service: at the next track");
    }

    #[test]
    fn hands_back_between_tracks() {
        assert!(!hand_back_now(true, false, false, true), "no service answered yet");
        assert!(!hand_back_now(false, true, false, true), "not in fallback");
        assert!(!hand_back_now(true, true, true, false), "never in the middle of a playing track");
        assert!(hand_back_now(true, true, true, true), "at the next track");
        assert!(hand_back_now(true, true, false, false), "at once when nothing plays");
    }

    #[test]
    fn sign_in_known_without_the_player() {
        assert_eq!(login_code(&json!({ "logged": true, "logged_live": null })), LOGIN_REMEMBERED);
        assert_eq!(login_code(&json!({ "logged": true, "logged_live": true })), LOGIN_IN);
        assert_eq!(login_code(&json!({ "logged": false, "logged_live": null })), LOGIN_NONE);
        assert_eq!(login_code(&json!({ "logged": false, "logged_live": false })), LOGIN_OUT);
        // an older service: only the live value
        assert_eq!(login_code(&json!({ "logged": true })), LOGIN_IN);
        assert_eq!(login_code(&json!({ "logged": null })), LOGIN_NONE);
    }

    #[test]
    fn ai_ids_mark_rows() {
        let ids = ai_ids(&json!({ "ai_ids": ["a0000000000"] })).unwrap();
        assert!(is_ai(&json!({ "videoId": "a0000000000" }), &ids, true));
        assert!(!is_ai(&json!({ "videoId": "b0000000000" }), &ids, true));
        assert!(is_ai(&json!({ "videoId": "b0000000000", "ai": true }), &ids, true));
        // the alpha scan off: no badge at all
        assert!(!is_ai(&json!({ "videoId": "a0000000000" }), &ids, false));
        assert!(!is_ai(&json!({ "videoId": "b0000000000", "ai": true }), &ids, false));
        assert!(ai_ids(&json!({ "want": "x" })).is_none(), "absent: kept");
    }

    #[test]
    fn keep_playing_is_off_by_default() {
        assert!(!keep_playing(&json!({})));
        assert!(keep_playing(&json!({ "keep_playing_on_quit": true })));
        use ytune_service::policy::{quit_action, QuitAction};
        assert_eq!(quit_action(keep_playing(&json!({})), Some(0)), QuitAction::StopService);
        assert_eq!(quit_action(keep_playing(&json!({})), Some(1)), QuitAction::Leave);
    }

    #[test]
    fn mirrors_the_service_queue() {
        let mine = vec![song("a"), song("b")];
        let mut q = Queue::default();
        q.set(vec![song("a"), song("b")], 1);
        assert_eq!(queue_sync(&mine, &q), QueueSync::Index(Some(1)), "same tracks: only the index moves");
        q.items.push(song("c"));
        assert_eq!(queue_sync(&mine, &q), QueueSync::Replace(vec![song("a"), song("b"), song("c")], Some(1)));
        // the wire form round-trips
        assert_eq!(queue_sync(&mine, &Queue::from_json(&json!({ "items": [song("b"), song("a")], "idx": 0 }))), QueueSync::Replace(vec![song("b"), song("a")], Some(0)));
    }

    #[test]
    fn follows_the_playing_track() {
        assert_eq!(now_changed(&json!({ "want": "b", "idx": 1 }), "a"), Some((1, "b".into())));
        assert_eq!(now_changed(&json!({ "want": "a", "idx": 0 }), "a"), None, "already shown");
        assert_eq!(now_changed(&json!({ "want": "", "idx": null }), "a"), None, "nothing plays");
        assert_eq!(now_changed(&json!({ "want": "b" }), "a"), None, "no index: nothing to show");
    }
}
