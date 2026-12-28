// The YTune service session, the one every binary hosts (`ytune on` / `ytune service` of the TUI,
// `ytune-lite service` of the desktop app): it owns the queue and plays it on the hidden official
// player, with the integrations next to it (Discord presence, system media controls, ListenBrainz).
// Any front end (desktop, TUI, quick commands, later mobile and Termux) sends play / queue commands
// and mirrors the `now`, `time`, `queue` and `session` events, so whichever binary started it the
// behaviour is the same and only one player ever plays.
// Lists come two ways: a front end builds them (InnerTube in ytune-core) and hands them over with
// `play_tracks` / `queue_set`, or asks the service to build them (`radio`, `play_list`,
// `play_query`, cap `lists`: the same ytune-core InnerTube calls, on worker threads). The service
// advances by itself when a track ends, loads more of a radio as it nears its end and, when the
// queue runs out with repeat off, starts a fresh radio from the last track (as the front ends do).
// It also offers the player link (`player` command / events) so a front end can still read the raw
// bridge events (ads countdown, cookies, page state) and run page scripts (likes, lyrics clock).
// Ads are never skipped by policy: with `auto_skip_ads` the service presses YouTube's own Skip only
// once YouTube offers it, like the front ends do.
use crate::integrations::{IntegrationEv, Integrations, ScrobbleOp};
use crate::player::{self, PCmd, PlayerHandle};
use crate::policy::{self, IdleAction};
use crate::together::{Link, Role, TEv};
use crate::{proto, server::Session};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use ytune_core::discord::{self, Presence};
use ytune_core::i18n::{tr, trf};
use ytune_core::innertube::playlist::{self, PlaylistApi, Privacy};
use ytune_core::innertube::Api;
use ytune_core::item::{art_thumb, is_local, is_local_id, listen_of, song_sub};
use ytune_core::queue::{prep, shuffle, video_id, Queue};
use ytune_core::scrobble::Tracker;

/// Messages the workers send back to the loop.
#[derive(Debug)]
pub enum QMsg {
    Player(Value),
    /// the same from the local songs' player (its ids are paths)
    Local(Value),
    Integration(IntegrationEv),
    /// An InnerTube request finished.
    Fetched(Fetch, Result<Value, String>),
    /// The listen-together link of room generation `.0` reported something.
    Together(u64, TEv),
}

/// InnerTube work the service does itself (on a worker thread). `gen`: the request generation
/// (lists) or the queue generation (more of a radio); late answers for an older one are dropped.
#[derive(Clone, Debug)]
pub enum Fetch {
    Radio { gen: u64, song: Value },
    List { gen: u64, x: Value },
    Query { gen: u64, q: String },
    More { gen: u64, vid: String, cont: String },
    Rate { vid: String, action: String, undo: String },
    Rating { vid: String },
    Account,
    /// the badge colour of a cover (no front end connected to pick it)
    Badge { url: String },
    /// a playlist / album the host or a DJ picked for the room (`together_host_pick`
    /// "next" / "queue", a DJ's "now"): its tracks, `how` the pick
    PickList { x: Value, how: String },
    /// a page of the account's "Liked music" (LM), for the room's likes (v5)
    Liked { cont: Option<String>, page: u32 },
    /// whether YouTube labels a track "made with AI" (badge; skipped with `skip_ai`)
    Ai { vid: String },
    /// `save_queue_options`: the account's playlists; `req` the waiting reply, `songs` what is saved
    SaveOptions { req: u64, songs: Vec<Value> },
    /// `save_queue`: into a playlist or a new one
    Save { req: u64, ids: Vec<String>, target: SaveTarget, add_duplicates: bool },
    /// the online cover of a local song (its https address, for Discord); `path` is only read here
    LocalArt { vid: String, path: String },
}

/// Where `save_queue` puts the tracks.
#[derive(Clone, Debug, PartialEq)]
pub enum SaveTarget {
    Existing { id: String, title: String },
    New { title: String, privacy: Privacy },
}

/// The save flow on any playlist API (the real one, or a mock in tests). Answers
/// `{status: saved | all_present | created, playlist_id, title, added, skipped}`.
pub fn run_save(api: &impl PlaylistApi, ids: &[String], target: &SaveTarget, add_duplicates: bool) -> Result<Value, String> {
    match target {
        SaveTarget::New { title, privacy } => {
            let id = api.create_playlist(title, *privacy, ids)?;
            Ok(json!({ "status": "created", "playlist_id": id, "title": title, "added": ids.len(), "skipped": 0 }))
        }
        SaveTarget::Existing { id, title } if add_duplicates => {
            api.add_to_playlist(id, ids, true)?;
            Ok(json!({ "status": "saved", "playlist_id": id, "title": title, "added": ids.len(), "skipped": 0 }))
        }
        SaveTarget::Existing { id, title } => {
            let r = playlist::add_new_only(api, id, ids)?;
            let status = if r.added == 0 { "all_present" } else { "saved" };
            Ok(json!({ "status": status, "playlist_id": id, "title": title, "added": r.added, "skipped": r.skipped }))
        }
    }
}

/// The songs `save_queue` saves: the queue up to and including the playing track, in order, each
/// video once (what YouTube Music's "Salvar" on its queue panel sends).
pub fn played_part(items: &[Value], idx: Option<usize>) -> Vec<Value> {
    let Some(i) = idx else { return vec![] };
    let mut seen = HashSet::new();
    items
        .iter()
        .take(i + 1)
        .filter(|x| !video_id(x).is_empty() && seen.insert(video_id(x).to_string()))
        .map(|x| json!({ "videoId": x["videoId"], "title": x["title"], "artist": song_sub(x), "thumb": x["thumb"] }))
        .collect()
}

/// Cover size fetched to pick the badge colour.
const BADGE_PX: u32 = 96;

fn run_fetch(api: &Api, f: &Fetch) -> Result<Value, String> {
    match f {
        Fetch::Radio { song, .. } => api.next(song["videoId"].as_str(), None, None),
        Fetch::List { x, .. } | Fetch::PickList { x, .. } => api.list_queue(x),
        Fetch::Query { q, .. } => api.first_song(q),
        Fetch::More { vid, cont, .. } => api.next(Some(vid), None, Some(cont)),
        Fetch::Rate { vid, action, .. } => api.rate(vid, action).map(|_| Value::Null),
        Fetch::Rating { vid } => api.next(Some(vid), None, None),
        Fetch::Account => api.account(),
        Fetch::Liked { cont, .. } => api.next(None, Some("LM"), cont.as_deref()),
        Fetch::Ai { vid } => api.ai_made(vid).map(|b| json!(b)),
        Fetch::Badge { .. } => Err("needs the agent".into()),
        Fetch::LocalArt { path, .. } => Ok(crate::local::art_url(path).map(Value::from).unwrap_or(Value::Null)),
        Fetch::SaveOptions { songs, .. } => {
            let ids: Vec<String> = songs.iter().map(|x| video_id(x).to_string()).collect();
            api.add_to_playlist_options(&ids).map(|o| json!(o))
        }
        Fetch::Save { ids, target, add_duplicates, .. } => run_save(api, ids, target, *add_duplicates),
    }
}

/// A failed like / dislike, in words.
fn rate_error(e: &str, dislike: bool) -> String {
    let l = e.to_lowercase();
    tr(if l.contains("401") || l.contains("unauthenticated") || l.contains("signed in") {
        if dislike { "Entre na sua conta do YouTube Music para marcar como não curti." } else { "Entre na sua conta do YouTube Music para curtir." }
    } else if l.contains("403") {
        if dislike { "O YouTube não permitiu marcar como não curti agora. Tente de novo." } else { "O YouTube não permitiu curtir agora. Tente de novo." }
    } else if dislike {
        "Não deu para marcar como não curti. Verifique sua conexão."
    } else {
        "Não deu para curtir. Verifique sua conexão."
    })
}

/// The volume a front end shows (0-100, perceptual) to the page's (squared, like the TUI always did).
pub fn page_volume(v: i64) -> i64 {
    let f = v.clamp(0, 100) as f64 / 100.0;
    (f * f * 100.0).round() as i64
}

/// The page's volume back to the scale a front end shows.
pub fn ui_volume(page: f64) -> i64 {
    (page.clamp(0.0, 100.0) * 100.0).sqrt().round() as i64
}

/// Age after which the session cookies are read from the player again (Google rotates some).
const COOKIES_FRESH: Duration = Duration::from_secs(300);

/// The settings a front end pushes with `config` (absent keys stay). Persisted next to the data.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueCfg {
    pub discord: bool,
    pub discord_bar: String,
    /// [style, colour]: colour 0 follows the cover (`badge_hue`), else hue + 1
    pub badge: [u64; 2],
    pub badge_hue: u64,
    pub scrobble: bool,
    pub auto_skip_ads: bool,
    pub idle_minutes: u32,
    pub media_controls: bool,
    /// lists the service builds prefer the clip over the song version
    pub prefer_video: bool,
    /// language of the service's own texts (toasts); "" or unknown = the system's
    pub language: String,
    /// the listen-together relay (http(s) base URL)
    pub together_relay: String,
    /// share which of the room's songs this account liked ("Mostrar minhas curtidas na sala", v5)
    pub room_likes: bool,
    /// "Pular músicas feitas com IA": the queue / radio moves past tracks YouTube labels made with AI
    pub skip_ai: bool,
    /// "Detectar músicas feitas com IA (alpha)": off = no "made with AI" requests at all (no badge, no skip)
    pub ai_scan: bool,
    /// the front end's music folders (`local_dirs`): the only places local songs are played from
    pub local_dirs: Vec<String>,
    /// a front end set `local_dirs` at least once (then `local_dirs_seed` is ignored): the service
    /// owns the list, shared by every front end
    pub local_dirs_set: bool,
    /// "Enviar músicas locais para as integrações": tagged local songs go to Discord, ListenBrainz and
    /// the bot history (their tags only)
    pub local_share: bool,
    /// "Buscar capas na internet" for local songs without one (`local::online_art`)
    pub local_art: bool,
}

impl Default for QueueCfg {
    fn default() -> Self {
        QueueCfg {
            discord: true,
            discord_bar: "full".into(),
            badge: [0, 0],
            badge_hue: 0,
            scrobble: false,
            auto_skip_ads: true,
            idle_minutes: policy::DEFAULT_IDLE_MINUTES,
            media_controls: true,
            prefer_video: false,
            language: String::new(),
            together_relay: ytune_core::together::DEFAULT_RELAY.into(),
            room_likes: true,
            skip_ai: false,
            ai_scan: false,
            local_dirs: vec![],
            local_dirs_set: false,
            local_share: true,
            local_art: true,
        }
    }
}

impl QueueCfg {
    pub fn to_json(&self) -> Value {
        json!({ "discord": self.discord, "discord_bar": self.discord_bar, "badge": self.badge, "badge_hue": self.badge_hue,
            "scrobble": self.scrobble, "auto_skip_ads": self.auto_skip_ads, "idle_minutes": self.idle_minutes, "media_controls": self.media_controls,
            "prefer_video": self.prefer_video, "language": self.language, "together_relay": self.together_relay,
            "room_likes": self.room_likes, "skip_ai": self.skip_ai, "ai_scan": self.ai_scan, "local_dirs": self.local_dirs, "local_dirs_set": self.local_dirs_set,
            "local_share": self.local_share, "local_art": self.local_art })
    }

    /// Applies the keys present in `a`; errors leave everything as it was.
    pub fn apply(&mut self, a: &Value) -> Result<(), String> {
        let mut c = self.clone();
        let b = |k: &str| -> Result<Option<bool>, String> {
            match a.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v.as_bool().map(Some).ok_or_else(|| format!("'{k}' must be true or false")),
            }
        };
        if let Some(v) = b("discord")? {
            c.discord = v;
        }
        if let Some(v) = b("scrobble")? {
            c.scrobble = v;
        }
        if let Some(v) = b("auto_skip_ads")? {
            c.auto_skip_ads = v;
        }
        if let Some(v) = b("media_controls")? {
            c.media_controls = v;
        }
        if let Some(v) = b("prefer_video")? {
            c.prefer_video = v;
        }
        if let Some(v) = b("room_likes")? {
            c.room_likes = v;
        }
        if let Some(v) = b("skip_ai")? {
            c.skip_ai = v;
        }
        if let Some(v) = b("ai_scan")? {
            c.ai_scan = v;
        }
        if let Some(v) = b("local_share")? {
            c.local_share = v;
        }
        if let Some(v) = b("local_art")? {
            c.local_art = v;
        }
        if let Some(v) = a.get("language").filter(|v| !v.is_null()) {
            c.language = v.as_str().ok_or("'language' must be text")?.chars().take(16).collect();
        }
        if let Some(v) = a.get("together_relay").filter(|v| !v.is_null()) {
            let u = v.as_str().ok_or("'together_relay' must be text")?.trim().trim_end_matches('/');
            if !(u.starts_with("https://") || u.starts_with("http://")) || u.len() > 200 {
                return Err("'together_relay' must be an http(s) URL".into());
            }
            c.together_relay = if u.is_empty() { ytune_core::together::DEFAULT_RELAY.into() } else { u.to_string() };
        }
        // older front ends send one folder (`local_dir`); `local_dirs` wins when both come
        if let Some(v) = a.get("local_dir").filter(|v| !v.is_null()) {
            let d = v.as_str().ok_or("'local_dir' must be text")?.trim();
            if d.len() > 4096 {
                return Err("'local_dir' is too long".into());
            }
            c.local_dirs = if d.is_empty() { vec![] } else { vec![d.to_string()] };
            c.local_dirs_set = true;
        }
        if let Some(v) = a.get("local_dirs").filter(|v| !v.is_null()) {
            let l = v.as_array().ok_or("'local_dirs' must be a list of text")?;
            if l.len() > 64 {
                return Err("'local_dirs' has too many folders".into());
            }
            let mut dirs = vec![];
            for d in l {
                let d = d.as_str().ok_or("'local_dirs' must be a list of text")?.trim();
                if d.len() > 4096 {
                    return Err("'local_dirs' has a folder too long".into());
                }
                if !d.is_empty() && !dirs.iter().any(|x: &String| x == d) {
                    dirs.push(d.to_string());
                }
            }
            c.local_dirs = dirs;
            c.local_dirs_set = true;
        }
        // one folder in or out, so two front ends never undo each other's list
        let one = |k: &str| -> Result<Option<String>, String> {
            match a.get(k).filter(|v| !v.is_null()) {
                None => Ok(None),
                Some(v) => {
                    let d = v.as_str().ok_or_else(|| format!("'{k}' must be text"))?.trim();
                    if d.is_empty() || d.len() > 4096 {
                        return Err(format!("'{k}' must be a folder"));
                    }
                    Ok(Some(d.to_string()))
                }
            }
        };
        if let Some(d) = one("local_dirs_add")? {
            if !c.local_dirs.contains(&d) {
                if c.local_dirs.len() >= 64 {
                    return Err("'local_dirs' has too many folders".into());
                }
                c.local_dirs.push(d);
            }
            c.local_dirs_set = true;
        }
        if let Some(d) = one("local_dirs_remove")? {
            c.local_dirs.retain(|x| *x != d);
            c.local_dirs_set = true;
        }
        // a whole settings answer (or service.json) brings the flag as it was
        if let Some(v) = b("local_dirs_set")? {
            c.local_dirs_set = v;
        }
        // a front end's own older list (the TUI's tui.toml): taken only while no front end set one
        if let Some(v) = a.get("local_dirs_seed").filter(|v| !v.is_null()) {
            let l = v.as_array().ok_or("'local_dirs_seed' must be a list of text")?;
            if !c.local_dirs_set {
                let mut dirs = vec![];
                for d in l.iter().take(64) {
                    let d = d.as_str().ok_or("'local_dirs_seed' must be a list of text")?.trim();
                    if !d.is_empty() && d.len() <= 4096 && !dirs.iter().any(|x: &String| x == d) {
                        dirs.push(d.to_string());
                    }
                }
                if !dirs.is_empty() {
                    c.local_dirs = dirs;
                    c.local_dirs_set = true;
                }
            }
        }
        if let Some(v) = a.get("discord_bar").filter(|v| !v.is_null()) {
            c.discord_bar = discord::Bar::from_str(v.as_str().ok_or("'discord_bar' must be text")?).as_str().to_string();
        }
        if let Some(v) = a.get("badge").filter(|v| !v.is_null()) {
            let s = v[0].as_u64().ok_or("'badge' must be [style, colour]")?;
            let k = v[1].as_u64().ok_or("'badge' must be [style, colour]")?;
            c.badge = [s.min(1), k.min(discord::BADGE_GRADIENTS.len() as u64)];
        }
        if let Some(v) = a.get("badge_hue").filter(|v| !v.is_null()) {
            c.badge_hue = v.as_u64().ok_or("'badge_hue' must be a number")? % discord::BADGE_GRADIENTS.len() as u64;
        }
        if let Some(v) = a.get("idle_minutes").filter(|v| !v.is_null()) {
            c.idle_minutes = v.as_u64().filter(|m| *m <= 24 * 60).ok_or("'idle_minutes' must be 0..1440")? as u32;
        }
        *self = c;
        Ok(())
    }

    pub fn badge_url(&self) -> String {
        let hue = if self.badge[1] > 0 { self.badge[1] - 1 } else { self.badge_hue };
        discord::badge_url(self.badge[0] as usize, hue as usize)
    }

    fn path() -> std::path::PathBuf {
        ytune_core::paths::data_dir().join("service.json")
    }

    pub fn load() -> QueueCfg {
        let mut c = QueueCfg::default();
        if let Some(v) = std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            let _ = c.apply(&v);
            // only what the file says: a saved list is not "set" unless a front end set it
            c.local_dirs_set = v["local_dirs_set"] == true;
        }
        c
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(ytune_core::paths::data_dir());
        let _ = std::fs::write(Self::path(), self.to_json().to_string());
    }
}

/// What the service remembers between runs besides the settings: volume, shuffle and repeat
/// (`service_state.json` in the data folder).
#[derive(Clone, Debug, PartialEq)]
struct Remembered {
    volume: i64,
    shuffle: bool,
    repeat: u8,
}

impl Remembered {
    fn path() -> std::path::PathBuf {
        ytune_core::paths::data_dir().join("service_state.json")
    }

    fn load() -> Remembered {
        let v = std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        Remembered { volume: v["volume"].as_i64().map(|v| v.clamp(0, 100)).unwrap_or(-1), shuffle: v["shuffle"] == true, repeat: v["repeat"].as_u64().unwrap_or(0).min(2) as u8 }
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(ytune_core::paths::data_dir());
        let _ = std::fs::write(Self::path(), json!({ "volume": self.volume, "shuffle": self.shuffle, "repeat": self.repeat }).to_string());
    }
}

#[derive(Clone, Debug, Default)]
pub struct QueueOpts {
    /// the fake player instead of the web view (tests)
    pub fake: bool,
    /// no integrations and no settings file (tests)
    pub bare: bool,
    /// InnerTube requests fail at once (tests: no network)
    pub offline: bool,
    /// Where the playback state is handed from a stopping service to the next one (`restart`,
    /// `shutdown {save: true}`); None: no hand-over (tests that do not need it).
    pub handover: Option<std::path::PathBuf>,
    /// Where the last known sign-in (signed in or not, account name) is kept between runs, so a
    /// service whose player is off or hibernating still reports it; None: not kept (tests).
    pub account_file: Option<std::path::PathBuf>,
}

/// File name of the last known sign-in in the data folder.
pub const ACCOUNT_FILE: &str = "account.json";

/// The last sign-in the player reported: `(logged, account name)`.
fn load_account(path: Option<&std::path::Path>) -> Option<(bool, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path?).ok()?).ok()?;
    Some((v["logged"].as_bool()?, v["account"].as_str().unwrap_or("").to_string()))
}

/// How often an idle service checks whether its binary was replaced.
const STALE_CHECK_EVERY: Duration = Duration::from_secs(60);

/// File name of the hand-over state in the data folder.
pub const HANDOVER_FILE: &str = "handover.json";

/// A hand-over older than this is ignored (the service was stopped for good, not replaced).
pub const HANDOVER_FRESH_SECS: u64 = 120;

/// The hand-over at `path`, read once: the file is removed whether or not it is still fresh.
pub fn take_handover(path: &std::path::Path, now: u64) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok();
    let _ = std::fs::remove_file(path);
    let v: Value = serde_json::from_str(&text?).ok()?;
    let at = v["at"].as_u64()?;
    // fresh, and not from the future (a clock change): within a minute of now at most
    (at <= now + 60 && now.saturating_sub(at) <= HANDOVER_FRESH_SECS).then_some(v)
}

pub struct QueueSession {
    opts: QueueOpts,
    tx: Sender<QMsg>,
    agent: ureq::Agent,
    api: Api,
    emit: player::Emit,
    player: Option<PlayerHandle>,
    /// plays the local songs (started by the first one)
    local: Option<PlayerHandle>,
    /// Local songs play: the YouTube Music queue waits here, paused (a hand-over state; `loaded`:
    /// the web player still has its track).
    parked: Option<Value>,
    /// local songs in a row that did not play
    local_fails: usize,
    ready: bool,
    q: Queue,
    /// The last `queue` part built: (q.rev, q.idx, JSON). Rebuilt only when either moved.
    queue_part: std::sync::Mutex<Option<(u64, Option<usize>, std::sync::Arc<Value>)>>,
    want: String,
    /// end already handled for this load
    ended_for: String,
    started: Option<Instant>,
    /// the queue ran out (repeat off): a front end may start a radio from the last track
    ended: bool,
    t: f64,
    dur: f64,
    playing: bool,
    ad: bool,
    can_skip: bool,
    ad_cd: [i64; 2],
    auto_skip: (u32, Option<Instant>),
    volume: i64,
    rating: String,
    hibernated: bool,
    idle: policy::Idle,
    cfg: QueueCfg,
    integ: Option<Integrations>,
    tracker: Tracker,
    presence: Option<Presence>,
    presence_off: bool,
    out: Vec<(String, Value)>,
    toast: Option<String>,
    ui_seen: bool,
    /// The Google sign-in window (on the service's player, the one web view on the profile) is open.
    login_open: bool,
    /// Signed in, as the last cookie read said (None: not read yet).
    logged: Option<bool>,
    /// when the cookies were last read from the player: Google rotates session cookies, so a copy
    /// older than COOKIES_FRESH is read again on the next `get_cookies`
    cookies_at: Option<Instant>,
    /// why the last cookie read was asked for (diagnostics: `svc-cookies-read` trigger)
    cookie_trigger: &'static str,
    /// fingerprint of the jar in `api` (names and values hashed, never logged): a read that changes
    /// it bumps `cookie_gen` and tells the front ends (`cookies_changed`)
    cookie_fp: u64,
    cookie_gen: u64,
    /// the player was started while hibernated only to read fresh cookies: it closes again after
    cookie_peek: bool,
    account: String,
    /// the account's profile photo (shared with a v5 room)
    account_photo: String,
    /// likes / unlikes made during this run (front end or service), newest state per vid
    rated: HashMap<String, bool>,
    /// requests answered when their fetch is back (`save_queue_options`, `save_queue`)
    replies: HashMap<u64, crate::server::Reply>,
    reply_seq: u64,
    /// the first pages of the account's "Liked music", when last read, and a read is running
    liked_music: HashSet<String>,
    liked_next: HashSet<String>,
    liked_at: Option<Instant>,
    liked_loading: bool,
    /// The last sign-in a player of an earlier run (or this one) reported, shown while `logged`
    /// is still unknown (player off, hibernating or starting).
    known_account: Option<(bool, String)>,
    /// Last time the binary was checked for a package upgrade.
    stale_check: Instant,
    quit_now: bool,
    muted: bool,
    /// [seconds in, length] of the ad playing
    ad_pos: [f64; 2],
    /// the page volume last set here (its reports differ by rounding only)
    page_vol: i64,
    /// the page has reported `page_vol` since it was last set: until then its reports are its own
    /// default (a fresh page says 100 or 0) and must not overwrite the remembered volume
    vol_synced: bool,
    /// continuation of a radio the service built (more tracks as it nears the end)
    cont: Option<String>,
    loading_more: bool,
    /// the order before shuffle was switched on
    unshuffled: Option<Vec<Value>>,
    /// disliked here: never queued again this run
    banned: HashSet<String>,
    /// generation of the list requests (radio, play_list, play_query): a newer one wins
    req_gen: u64,
    /// the last ListenBrainz status, mirrored in the session part
    scrobble_status: Value,
    remembered: Remembered,
    /// badge colours picked per cover (by a front end or here), newest last
    badge_cache: Vec<(String, u64)>,
    badge_pending: Option<String>,
    /// this run resumed the state a previous service handed over
    restored: bool,
    /// a `play_tracks` / `play_list` the host of a "requests" room chose to play now
    pick_now: bool,
    /// the listen-together room this service is in (host or guest)
    room: Option<Room>,
    /// generation of the rooms: events of an older room's link are dropped
    room_gen: u64,
    /// how the last room ended (shown until the next one starts)
    room_end: String,
    /// "made with AI" answers per video id, and the questions in flight
    ai: HashMap<String, bool>,
    ai_pending: HashSet<String>,
    /// online covers of local songs by id (`Fetch::LocalArt`), for Discord
    local_art: HashMap<String, String>,
    /// the playing track was reached by the queue moving on by itself (not picked)
    ai_auto: bool,
    /// AI tracks skipped in a row (bounded: a queue of nothing else still plays), toasts shown
    ai_skips: u32,
    ai_toasts: u32,
}

/// At most this many AI-labelled tracks are skipped in a row; then one plays anyway.
const AI_SKIP_MAX: u32 = 30;
/// "Pulada: música feita com IA" is said the first times only.
const AI_TOASTS: u32 = 3;
/// Known answers kept (then forgotten all at once).
const AI_KEEP: usize = 5000;

/// A listen-together room (see PROTOCOL.md "Listen together").
struct Room {
    /// The relay's protocol version from its hello (1 when it does not say: v1/v2 relays).
    relay_v: u64,
    role: Role,
    code: String,
    gen: u64,
    link: Option<Link>,
    members: Value,
    connected: bool,
    last_error: String,
    /// this member's id in the room (the relay's `hello.id`)
    me: String,
    /// room settings (v2): set by the host, shared by the relay
    settings: ytune_core::together::RoomSettings,
    /// the shared room queue (v2), `{id, vid, title?, artist?, thumb?, dur?, from, by}`, play order
    room_queue: Vec<Value>,
    /// suggestions in `host` mode, same entries (with a v1 relay: host only, `{from, vid, title}`)
    suggestions: Vec<Value>,
    /// host: the last state sent (vid, pos, playing, when)
    sent: Option<(String, f64, bool, Instant)>,
    /// guest: the host's last state and the clock offset to the relay
    host: Option<ytune_core::together::HostState>,
    offset: Option<i64>,
    /// guest: its own queue, set aside while following (a hand-over state)
    saved: Option<Value>,
    /// guest: no correction before this (the player is still taking the last one)
    calm_until: Option<Instant>,
    /// guest: the host's upcoming list (v3), `{vid, title?, artist?, thumb?, dur?}`
    host_upcoming: Vec<Value>,
    /// guest: the index of the host's playing track in `host_upcoming`, and the host queue index
    /// of its first item (v4 window; None / 0 from an older host)
    host_cur: Option<usize>,
    host_at: usize,
    /// host: the upcoming message last sent, and since when the current one differs (debounce)
    up_sent: Option<Value>,
    up_changed: Option<Instant>,
    /// the `likes` message last sent, and since when the current one differs (debounce, v5)
    likes_sent: Option<Value>,
    likes_changed: Option<Instant>,
}

/// Most tracks of a playlist / album the host queues for the room at once.
const ROOM_PICK_MAX: usize = 50;

/// The host waits this long for its queue to settle before sharing its upcoming list.
const UPCOMING_DEBOUNCE: Duration = Duration::from_secs(1);

/// A room's likes wait this long for its lists to settle before going to the relay (v5).
const LIKES_DEBOUNCE: Duration = Duration::from_secs(2);
/// How often "Liked music" is read again while in a v5 room, and how many pages of it.
const LIKED_REFRESH: Duration = Duration::from_secs(4 * 60);
const LIKED_PAGES: u32 = 4;

/// Commands a guest cannot use while it follows the host (the host picks what plays).
const GUEST_BLOCKED: &[&str] = &[
    "play_tracks", "radio", "play_list", "play_query", "queue_set", "play_index", "next", "back", "prev", "toggle", "play", "pause", "stop",
    "seek", "shuffle", "repeat", "queue_add", "queue_next", "queue_remove", "queue_move", "queue_clear", "skip_ad", "dislike",
];

/// Most suggestions a host keeps.
const MAX_SUGGESTIONS: usize = 20;

/// "m:ss" for an item's `duration`.
fn fmt_dur(d: f64) -> String {
    if d <= 0.0 {
        return String::new();
    }
    let s = d.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A `player` command's arguments to the player command it stands for.
pub fn player_cmd(a: &Value) -> Result<PCmd, String> {
    let s = |k: &str| a[k].as_str().map(String::from).ok_or_else(|| format!("missing '{k}'"));
    Ok(match a["op"].as_str().unwrap_or("") {
        "load" => PCmd::Load(s("id")?),
        "cmd" => PCmd::Cmd(s("c")?),
        "eval" => PCmd::Eval(s("js")?),
        "reload" => PCmd::Reload(s("id")?),
        "set_ad" => PCmd::SetAd(a["on"].as_bool().ok_or("missing 'on'")?),
        "skip_ad" => PCmd::SkipAd,
        "cookies" => PCmd::Cookies,
        o => return Err(format!("unknown player op '{o}'")),
    })
}

fn log_ev(v: Value) {
    ytune_core::log::log("service", v);
}

fn youtube_only() -> String {
    tr("Só funciona com músicas do YouTube Music")
}

/// Name of a fetch kind for `svc-fetch` (no ids, no query text).
#[cfg(feature = "diag")]
fn fetch_kind(f: &Fetch) -> &'static str {
    match f {
        Fetch::Radio { .. } => "Radio",
        Fetch::List { .. } => "List",
        Fetch::Query { .. } => "Query",
        Fetch::More { .. } => "More",
        Fetch::Rate { .. } => "Rate",
        Fetch::Rating { .. } => "Rating",
        Fetch::Account => "Account",
        Fetch::Badge { .. } => "Badge",
        Fetch::PickList { .. } => "PickList",
        Fetch::Liked { .. } => "Liked",
        Fetch::Ai { .. } => "Ai",
        Fetch::SaveOptions { .. } => "SaveOptions",
        Fetch::Save { .. } => "Save",
        Fetch::LocalArt { .. } => "LocalArt",
    }
}

/// Items in a fetch answer (queue / list / account), for `svc-fetch`.
#[cfg(feature = "diag")]
fn fetch_items(v: &Value) -> Option<usize> {
    v["queue"].as_array().or(v["items"].as_array()).or(v.as_array()).map(|a| a.len())
}

/// Player events the front end never needs.
fn private_event(ev: &str) -> bool {
    matches!(ev, "process-failed" | "tui-ready")
}

/// Track metadata in the `now` part.
fn now_meta(x: Option<&Value>) -> (String, String, String) {
    match x {
        Some(x) => (x["title"].as_str().unwrap_or("").to_string(), song_sub(x), art_thumb(x)),
        None => Default::default(),
    }
}

impl QueueSession {
    pub fn new(tx: Sender<QMsg>, opts: QueueOpts) -> QueueSession {
        let tx2 = tx.clone();
        let tx3 = tx.clone();
        let emit: player::Emit = std::sync::Arc::new(move |v| {
            let _ = tx.send(QMsg::Player(v));
        });
        let cfg = if opts.bare { QueueCfg::default() } else { QueueCfg::load() };
        crate::local::set_online_art(cfg.local_art);
        let known_account = load_account(opts.account_file.as_deref());
        let remembered = if opts.bare { Remembered { volume: -1, shuffle: false, repeat: 0 } } else { Remembered::load() };
        // the same texts whichever binary started the service
        if !cfg.language.is_empty() {
            ytune_core::i18n::set(ytune_core::i18n::resolve(&cfg.language));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
        let mut q = Queue::default();
        q.shuffle = remembered.shuffle;
        q.repeat = remembered.repeat;
        let integ = (!opts.bare).then(|| {
            let mut i = Integrations::new(std::sync::Arc::new(move |e| {
                let _ = tx2.send(QMsg::Integration(e));
            }), ytune_media::Config { dbus_name: "ytune", display_name: "YTune" });
            i.start_discord(cfg.discord, &cfg.discord_bar);
            i.start_scrobbler(cfg.scrobble);
            // Windows: the web view's own media session already feeds the system controls
            i.set_media_owner(!cfg!(windows));
            i.media_config(cfg.media_controls);
            i
        });
        QueueSession {
            opts,
            tx: tx3,
            agent: agent.clone(),
            api: Api::new(agent),
            emit,
            player: None,
            local: None,
            parked: None,
            local_fails: 0,
            ready: false,
            q,
            queue_part: Default::default(),
            want: String::new(),
            ended_for: String::new(),
            started: None,
            ended: false,
            t: 0.0,
            dur: 0.0,
            playing: false,
            ad: false,
            can_skip: false,
            ad_cd: [-1, -1],
            auto_skip: (0, None),
            volume: remembered.volume,
            rating: "none".into(),
            hibernated: false,
            idle: policy::Idle::default(),
            cfg,
            integ,
            tracker: Tracker::new(),
            presence: None,
            presence_off: false,
            out: vec![],
            toast: None,
            ui_seen: false,
            login_open: false,
            logged: None,
            cookies_at: None,
            cookie_trigger: "",
            cookie_fp: 0,
            cookie_gen: 0,
            cookie_peek: false,
            account: String::new(),
            account_photo: String::new(),
            rated: HashMap::new(),
            replies: HashMap::new(),
            reply_seq: 0,
            liked_music: HashSet::new(),
            liked_next: HashSet::new(),
            liked_at: None,
            liked_loading: false,
            known_account,
            stale_check: Instant::now(),
            quit_now: false,
            muted: false,
            ad_pos: [0.0, 0.0],
            page_vol: if remembered.volume >= 0 { page_volume(remembered.volume) } else { -1 },
            vol_synced: false,
            cont: None,
            loading_more: false,
            unshuffled: None,
            banned: HashSet::new(),
            req_gen: 0,
            scrobble_status: Value::Null,
            remembered,
            badge_cache: vec![],
            badge_pending: None,
            restored: false,
            pick_now: false,
            room: None,
            room_gen: 0,
            room_end: String::new(),
            ai: HashMap::new(),
            ai_pending: HashSet::new(),
            local_art: HashMap::new(),
            ai_auto: false,
            ai_skips: 0,
            ai_toasts: 0,
        }
    }

    /// Everything a following service needs to go on exactly here: queue, playing index and
    /// track, position, volume, shuffle / repeat and whether it plays.
    pub fn handover_state(&self) -> Value {
        json!({
            "v": 1,
            "at": discord::now_secs(),
            "items": self.q.items,
            "idx": self.q.idx,
            "want": self.want,
            "t": self.t,
            "dur": self.dur,
            "playing": self.playing && !self.hibernated && !self.want.is_empty() && !self.ended,
            "volume": self.volume,
            "shuffle": self.q.shuffle,
            "repeat": self.q.repeat,
            "cont": self.cont,
            "unshuffled": self.unshuffled,
            "rating": self.rating,
            "parked": self.parked,
        })
    }

    /// Writes the hand-over for the next service (atomic: a temp file renamed over it).
    fn save_handover(&self) {
        let Some(path) = &self.opts.handover else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        let ok = std::fs::write(&tmp, self.handover_state().to_string()).and_then(|_| std::fs::rename(&tmp, path));
        log_ev(json!({ "handover_saved": ok.is_ok(), "want": self.want, "t": self.t.floor() }));
        ytune_core::diag::ev!("svc-handover", { "what": "saved", "ok": ok.is_ok(), "logged": self.logged, "known_account": self.known_account.is_some(), "version": crate::proto::hello_caps(&[])["version"] });
    }

    /// At start: resumes the state a stopping service handed over (if any, and fresh).
    pub fn restore_saved(&mut self) {
        let Some(path) = self.opts.handover.clone() else { return };
        if let Some(v) = take_handover(&path, discord::now_secs().max(0) as u64) {
            self.restore(&v);
        }
    }

    /// Takes over a hand-over state: the same queue, and the same track at the same position,
    /// playing if it played (else paused, the player started on the first play).
    pub fn restore(&mut self, v: &Value) {
        let items: Vec<Value> = v["items"].as_array().cloned().unwrap_or_default();
        if let Some(vol) = v["volume"].as_i64().filter(|v| (0..=100).contains(v)) {
            self.volume = vol;
            self.page_vol = page_volume(vol);
            self.vol_synced = false;
        }
        self.q.shuffle = v["shuffle"] == true;
        self.q.repeat = v["repeat"].as_u64().unwrap_or(0).min(2) as u8;
        self.q.touch();
        self.restored = true;
        self.parked = Some(v["parked"].clone()).filter(|p| p.is_object() && !items.is_empty());
        self.web_unloaded();
        if items.is_empty() {
            log_ev(json!({ "handover_restored": "empty" }));
            return;
        }
        let idx = v["idx"].as_u64().map(|i| i as usize).filter(|i| *i < items.len());
        self.q.set(items, idx.unwrap_or(0));
        self.q.idx = idx;
        self.cont = v["cont"].as_str().map(String::from);
        self.unshuffled = v["unshuffled"].as_array().cloned();
        let Some(i) = idx else { return };
        let id = video_id(&self.q.items[i]).to_string();
        if id.is_empty() || v["want"].as_str().is_some_and(|w| !w.is_empty() && w != id) {
            return;
        }
        self.want = id.clone();
        self.t = v["t"].as_f64().unwrap_or(0.0).max(0.0);
        self.dur = v["dur"].as_f64().unwrap_or(0.0);
        self.rating = v["rating"].as_str().unwrap_or("none").to_string();
        self.ended_for.clear();
        self.ended = false;
        self.started = Some(Instant::now());
        self.track_start();
        let playing = v["playing"] == true;
        log_ev(json!({ "handover_restored": id, "t": self.t.floor(), "playing": playing }));
        ytune_core::diag::ev!("svc-handover", { "what": "restored", "playing": playing, "logged": self.logged, "known_account": self.known_account.is_some(), "version": crate::proto::hello_caps(&[])["version"] });
        if playing {
            let load = if self.t > 1.0 { format!("{id}&t={}s", self.t as u64) } else { id };
            if self.send(PCmd::Load(load)).is_ok() {
                self.sync_next();
                // again on `yt-ready`; sent now too so the page never reports its own default first
                self.push_volume();
            }
        } else {
            // paused: like a hibernated player, it comes back on the same track and position at play
            self.hibernated = true;
        }
    }

    /// Runs an InnerTube request on a worker thread; the answer comes back as `QMsg::Fetched`.
    fn fetch(&self, f: Fetch) {
        let tx = self.tx.clone();
        if self.opts.offline {
            let _ = tx.send(QMsg::Fetched(f, Err("offline".into())));
            return;
        }
        let api = self.api.clone();
        let agent = self.agent.clone();
        #[cfg(feature = "diag")]
        let logged = self.logged;
        let _ = std::thread::Builder::new().name("ytune-fetch".into()).spawn(move || {
            #[cfg(feature = "diag")]
            let (rid, t0) = {
                let id = ytune_core::innertube::diag_next_id();
                ytune_core::innertube::diag_set_parent(id);
                (id, Instant::now())
            };
            let r = match &f {
                Fetch::Badge { url } => ytune_core::covers::fetch(&agent, url, BADGE_PX)
                    .map(|p| json!(discord::badge_pick(ytune_core::color::two_colours(&p.rgba))))
                    .map_err(|e| e.to_string()),
                _ => run_fetch(&api, &f),
            };
            ytune_core::diag::ev!("svc-fetch", {
                "req_id": rid, "kind": fetch_kind(&f), "ok": r.is_ok(),
                "err": r.as_ref().err().map(|e| e.chars().take(80).collect::<String>()),
                "items": r.as_ref().ok().and_then(fetch_items),
                "page": if let Fetch::Liked { page, .. } = &f { Some(*page) } else { None },
                "cont": r.as_ref().ok().map(|v| v["continuation"].is_string() || v["cont"].is_string()),
                "ms": t0.elapsed().as_millis() as u64, "logged": logged,
            });
            let _ = tx.send(QMsg::Fetched(f, r));
        });
    }

    /// Keeps what the player said about the sign-in, for the next run (and for while it is off).
    fn remember_account(&mut self) {
        let Some(logged) = self.logged else { return };
        let now = (logged, if logged { self.account.clone() } else { String::new() });
        if self.known_account.as_ref() == Some(&now) {
            return;
        }
        if let Some(p) = &self.opts.account_file {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, json!({ "logged": now.0, "account": now.1 }).to_string());
        }
        ytune_core::diag::ev!("svc-login-change", {
            "what": "account-file", "old_logged": self.known_account.as_ref().map(|k| k.0), "new_logged": now.0,
            "name_present": !now.1.is_empty(), "had_name": self.known_account.as_ref().is_some_and(|k| !k.1.is_empty()),
            "written": self.opts.account_file.is_some(),
        });
        self.known_account = Some(now);
    }

    /// The sign-in the front ends see: the player's when it was read, else the last known one.
    /// `logged_live` tells which (null: from memory, the cookies are not readable yet).
    fn login_status(&self) -> (Value, String) {
        match (self.logged, &self.known_account) {
            (Some(l), _) => (json!(l), self.account.clone()),
            (None, Some((l, n))) => (json!(*l), n.clone()),
            (None, None) => (Value::Null, String::new()),
        }
    }

    /// Saves volume / shuffle / repeat when they changed.
    fn remember(&mut self) {
        let now = Remembered { volume: self.volume, shuffle: self.q.shuffle, repeat: self.q.repeat };
        if now != self.remembered {
            self.remembered = now;
            if !self.opts.bare {
                self.remembered.save();
            }
        }
    }

    /// A new list replaces the queue; with shuffle on, everything after `idx` is shuffled.
    fn set_list(&mut self, mut items: Vec<Value>, idx: usize, cont: Option<String>) {
        self.unshuffled = None;
        if self.q.shuffle && idx + 1 < items.len() {
            self.unshuffled = Some(items.clone());
            shuffle(&mut items[idx + 1..]);
        }
        self.q.set(items, idx);
        self.cont = cont;
        self.loading_more = false;
    }

    /// Plays a song now; its radio fills the queue when InnerTube answers.
    fn start_radio(&mut self, song: Value) -> Result<(), String> {
        if !song["videoId"].is_string() {
            return Err("missing 'videoId'".into());
        }
        self.req_gen += 1;
        self.set_list(vec![song.clone()], 0, None);
        self.play_at(0)?;
        self.fetch(Fetch::Radio { gen: self.req_gen, song });
        Ok(())
    }

    /// More of the radio once the queue nears its end.
    fn maybe_more(&mut self) {
        let near = self.q.idx.map(|i| i + 4 >= self.q.items.len()).unwrap_or(false);
        if !near || self.loading_more || self.want.is_empty() {
            return;
        }
        if let Some(cont) = self.cont.clone() {
            self.loading_more = true;
            self.fetch(Fetch::More { gen: self.q.gen, vid: self.want.clone(), cont });
        }
    }

    /// Shuffle on: everything after the playing track is shuffled; off: the order comes back.
    fn toggle_shuffle(&mut self, on: bool) {
        if on == self.q.shuffle {
            return;
        }
        self.q.shuffle = on;
        self.q.touch();
        if self.q.items.is_empty() {
            return;
        }
        let idx = self.q.idx.unwrap_or(0);
        let items = self.q.items.clone();
        if on {
            let mut nq = items.clone();
            if idx + 1 < nq.len() {
                shuffle(&mut nq[idx + 1..]);
            }
            self.unshuffled = Some(items);
            self.q.items = nq;
            self.q.touch();
        } else if let Some(orig) = self.unshuffled.take() {
            let have: HashSet<&str> = items.iter().map(video_id).collect();
            let mut nq: Vec<Value> = orig.into_iter().filter(|x| have.contains(video_id(x))).collect();
            let inq: HashSet<String> = nq.iter().map(|x| video_id(x).to_string()).collect();
            nq.extend(items.iter().filter(|x| !inq.contains(video_id(x))).cloned());
            let want = self.want.clone();
            self.q.replace_keep(nq, &want, Some(idx));
        }
    }

    /// `save_queue_options` / `save_queue`: Ok(None) = not one of them; Ok(Some(Ok(v))) = answered
    /// at once; Ok(Some(Err(fetch))) = answered when `fetch` is back (its `req` is set by the caller).
    /// A guest of a room saves its mirrored list's played part, as anyone else.
    fn save_request(&mut self, cmd: &str, a: &Value) -> Result<Option<Result<Value, Fetch>>, String> {
        if cmd != "save_queue_options" && cmd != "save_queue" {
            return Ok(None);
        }
        if self.parked.is_some() {
            return Err(youtube_only());
        }
        let songs = played_part(&self.q.items, self.q.idx);
        let signed_in = self.logged == Some(true);
        if cmd == "save_queue_options" {
            if !signed_in || songs.is_empty() {
                return Ok(Some(Ok(json!({ "signed_in": signed_in, "songs": songs, "playlists": [] }))));
            }
            return Ok(Some(Err(Fetch::SaveOptions { req: 0, songs })));
        }
        if !signed_in {
            return Err("signed_out".into());
        }
        if songs.is_empty() {
            return Err("nothing to save".into());
        }
        let ids: Vec<String> = songs.iter().map(|x| video_id(x).to_string()).collect();
        let target = if let Some(n) = a.get("new").filter(|n| n.is_object()) {
            let title = n["title"].as_str().unwrap_or("").trim().to_string();
            if title.is_empty() {
                return Err("empty title".into());
            }
            SaveTarget::New { title, privacy: Privacy::parse(n["privacy"].as_str().unwrap_or("PRIVATE")) }
        } else {
            let id = a["playlist_id"].as_str().unwrap_or("").to_string();
            if id.is_empty() || id == "LM" || id == "WL" {
                return Err("playlist_id or new required".into());
            }
            SaveTarget::Existing { id, title: a["title"].as_str().unwrap_or("").to_string() }
        };
        Ok(Some(Err(Fetch::Save { req: 0, ids, target, add_duplicates: a["add_duplicates"] == true })))
    }

    /// like / dislike / removelike of the playing track (signed in only); dislike also skips it.
    fn rate(&mut self, action: &str) -> Result<(), String> {
        if self.want.is_empty() {
            return Ok(());
        }
        if self.parked.is_some() {
            return Err(youtube_only());
        }
        if self.logged != Some(true) {
            self.toast = Some(tr(if action == "dislike" {
                "Entre na sua conta do YouTube Music para marcar como não curti."
            } else {
                "Entre na sua conta do YouTube Music para curtir."
            }));
            return Ok(());
        }
        let undo = std::mem::replace(
            &mut self.rating,
            match action {
                "like" => "like",
                "dislike" => "dislike",
                "removelike" => "none",
                _ => return Err(format!("unknown rating '{action}'")),
            }
            .into(),
        );
        if action != "dislike" {
            self.rated.insert(self.want.clone(), action == "like");
        }
        self.fetch(Fetch::Rate { vid: self.want.clone(), action: action.into(), undo });
        if action == "dislike" {
            self.banned.insert(self.want.clone());
            self.next(false)?;
        }
        Ok(())
    }

    /// Next by hand (`auto` = the track ended by itself); at the end with repeat off a fresh radio
    /// from the last track.
    fn next(&mut self, auto: bool) -> Result<(), String> {
        if !auto && self.plays_room_queue() {
            return if self.room_play_next() { Ok(()) } else { Err(tr("A fila da sala está vazia")) };
        }
        match self.q.next_index(auto) {
            Some(j) if auto && Some(j) != self.q.idx && self.ai_skip_due(j) => {
                // a known AI track: moved past without loading it
                self.q.idx = Some(j);
                self.ai_skipped();
                self.next(true)
            }
            Some(j) => {
                let skips = self.ai_skips;
                let r = self.play_at(j);
                if auto {
                    self.ai_auto = true;
                    self.ai_skips = skips;
                }
                r
            }
            // the local queue ended: no radio, YouTube Music is back
            None if self.parked.is_some() => {
                self.unpark();
                Ok(())
            }
            None => match self.q.current().cloned() {
                Some(x) if !self.opts.offline || !auto => {
                    log_ev(json!({ "queue-end": true, "radio": true }));
                    self.start_radio(x)
                }
                _ => {
                    // nothing to start a radio from (or no network in tests): the queue ran out
                    self.ended = true;
                    self.playing = false;
                    Ok(())
                }
            },
        }
    }

    fn on_fetched(&mut self, f: Fetch, r: Result<Value, String>) {
        if let Fetch::SaveOptions { req, songs } = &f {
            if let Some(reply) = self.replies.remove(req) {
                reply(r.map(|pl| json!({ "signed_in": true, "songs": songs, "playlists": pl })));
            }
            return;
        }
        if let Fetch::Save { req, .. } = &f {
            if let Some(reply) = self.replies.remove(req) {
                reply(r);
            }
            return;
        }
        match f {
            Fetch::SaveOptions { .. } | Fetch::Save { .. } => {}
            Fetch::Radio { gen, song } => {
                if gen != self.req_gen {
                    return;
                }
                let Ok(info) = r else { return };
                let mut q = info["queue"].as_array().cloned().unwrap_or_default();
                let same = q.iter().position(|x| x["videoId"] == song["videoId"]).map(|p| q.remove(p));
                let mut first = song.clone();
                if first["title"] == first["videoId"] || first["title"].is_null() {
                    if let Some(s) = same {
                        first = s;
                    }
                }
                if first["thumb"].is_null() {
                    first["thumb"] = q.first().map(|x| x["thumb"].clone()).unwrap_or(Value::Null);
                }
                let mut items = prep(q, std::slice::from_ref(&first), &self.banned, self.cfg.prefer_video);
                items.insert(0, first);
                if let Some(rt) = info["rating"].as_str() {
                    if self.want == video_id(&song) {
                        self.rating = rt.into();
                    }
                }
                // the playing track keeps playing; only the queue around it changes
                let cont = info["continuation"].as_str().map(String::from);
                let still = self.q.items.first().map(|x| video_id(x) == video_id(&song)).unwrap_or(false);
                if !still {
                    return;
                }
                let gen = self.q.gen;
                self.set_list(items, 0, cont);
                // same list, filled in: front ends keep their place
                self.q.gen = gen;
                self.q.touch();
                self.sync_next();
                self.maybe_more();
            }
            Fetch::List { gen, x } => {
                if gen != self.req_gen {
                    return;
                }
                match r {
                    Ok(v) => {
                        let mut q = v["queue"].as_array().cloned().unwrap_or_default();
                        for t in q.iter_mut() {
                            if t["thumb"].is_null() {
                                t["thumb"] = x["thumb"].clone();
                            }
                        }
                        let q = prep(q, &[], &self.banned, self.cfg.prefer_video);
                        if q.is_empty() {
                            self.toast = Some(tr("Nada para tocar aqui"));
                            return;
                        }
                        self.set_list(q, 0, v["cont"].as_str().map(String::from));
                        let _ = self.play_at(0);
                    }
                    Err(e) => self.toast = Some(trf("Não deu para abrir: {}", &[&e])),
                }
            }
            Fetch::PickList { x, how } => match r {
                Ok(v) => {
                    let mut q = v["queue"].as_array().cloned().unwrap_or_default();
                    for t in q.iter_mut().filter(|t| t["thumb"].is_null()) {
                        t["thumb"] = x["thumb"].clone();
                    }
                    let q = prep(q, &[], &self.banned, self.cfg.prefer_video);
                    self.pick_items(&q, &how);
                }
                Err(e) => self.toast = Some(trf("Não deu para abrir: {}", &[&e])),
            },
            Fetch::Query { gen, q } => {
                if gen != self.req_gen {
                    return;
                }
                match r {
                    Ok(song) if song.is_object() => {
                        let _ = self.start_radio(song);
                    }
                    _ => self.toast = Some(format!("{}: {q}", tr("Nada encontrado"))),
                }
            }
            Fetch::More { gen, .. } => {
                if gen != self.q.gen {
                    return;
                }
                self.loading_more = false;
                if let Ok(info) = r {
                    let more = info["queue"].as_array().cloned().unwrap_or_default();
                    let more = prep(more, &self.q.items, &self.banned, self.cfg.prefer_video);
                    if let Some(u) = self.unshuffled.as_mut() {
                        u.extend(more.iter().cloned());
                    }
                    self.q.items.extend(more);
                    self.q.touch();
                    self.cont = info["continuation"].as_str().map(String::from);
                    self.sync_next();
                }
            }
            Fetch::Rate { vid, action, undo } => match r {
                Err(e) => {
                    if action != "dislike" {
                        self.rated.insert(vid.clone(), undo == "like");
                    }
                    if self.want == vid {
                        self.rating = undo;
                    }
                    self.toast = Some(rate_error(&e, action == "dislike"));
                }
                Ok(_) if action == "dislike" => self.toast = Some(tr("Não curti: removida das suas recomendações")),
                Ok(_) => {}
            },
            Fetch::Rating { vid } => {
                if let Ok(info) = r {
                    if let Some(rt) = info["rating"].as_str() {
                        if self.want == vid && !(rt == "none" && self.rating != "none") {
                            self.rating = rt.into();
                        }
                    }
                }
            }
            Fetch::Account => {
                if let Ok(a) = r {
                    self.account = a["name"].as_str().unwrap_or("").to_string();
                    self.account_photo = a["photo"].as_str().unwrap_or("").to_string();
                    self.remember_account();
                }
            }
            Fetch::Liked { page, .. } => {
                let cont = r.as_ref().ok().and_then(|info| info["continuation"].as_str().map(String::from));
                if let Ok(info) = &r {
                    if page == 0 {
                        self.liked_next.clear();
                    }
                    for x in info["queue"].as_array().into_iter().flatten() {
                        if let Some(v) = x["videoId"].as_str() {
                            self.liked_next.insert(v.to_string());
                        }
                    }
                }
                match cont.filter(|_| page + 1 < LIKED_PAGES) {
                    Some(c) => self.fetch(Fetch::Liked { cont: Some(c), page: page + 1 }),
                    None => {
                        if r.is_ok() {
                            self.liked_music = std::mem::take(&mut self.liked_next);
                        }
                        self.liked_loading = false;
                        self.liked_at = Some(Instant::now());
                    }
                }
            }
            Fetch::LocalArt { vid, .. } => {
                if let Some(url) = r.ok().and_then(|v| v.as_str().map(String::from)) {
                    if self.local_art.len() >= AI_KEEP {
                        self.local_art.clear();
                    }
                    self.local_art.insert(vid, url);
                }
            }
            Fetch::Ai { vid } => {
                self.ai_pending.remove(&vid);
                if !self.cfg.ai_scan {
                    return;
                }
                let Some(ai) = r.ok().and_then(|v| v.as_bool()) else { return };
                if self.ai.len() >= AI_KEEP {
                    self.ai.clear();
                }
                self.ai.insert(vid.clone(), ai);
                if vid != self.want {
                    return;
                }
                if !ai {
                    self.ai_skips = 0;
                } else if self.ai_auto && self.ai_skip_on() && self.ai_skips < AI_SKIP_MAX {
                    // the queue moved onto it by itself: on to the next one (its end is handled)
                    self.ended_for = self.want.clone();
                    self.ai_skipped();
                    let _ = self.next(true);
                }
            }
            Fetch::Badge { url } => {
                if self.badge_pending.as_deref() == Some(url.as_str()) {
                    self.badge_pending = None;
                }
                if let Ok(h) = r {
                    self.set_badge_hue_for(&url, h.as_u64().unwrap_or(0));
                }
            }
        }
    }

    /// A badge colour for cover `url` (picked by a front end, or here): remembered, and used
    /// while that cover is the playing one.
    fn set_badge_hue_for(&mut self, url: &str, hue: u64) {
        let hue = hue % discord::BADGE_GRADIENTS.len() as u64;
        if !url.is_empty() {
            self.badge_cache.retain(|(u, _)| u != url);
            self.badge_cache.push((url.to_string(), hue));
            if self.badge_cache.len() > 32 {
                self.badge_cache.remove(0);
            }
        }
        let cover = now_meta(self.q.current()).2;
        if (url.is_empty() || url == cover) && hue != self.cfg.badge_hue {
            self.cfg.badge_hue = hue;
            self.presence = None;
        }
    }

    /// With no front end to read the cover, the service picks the badge colour itself (a small
    /// copy of the playing cover), once per cover.
    fn badge_for_cover(&mut self) {
        if self.cfg.badge[1] != 0 || !self.cfg.discord || self.want.is_empty() || self.parked.is_some() {
            return;
        }
        let cover = now_meta(self.q.current()).2;
        if cover.is_empty() {
            return;
        }
        if let Some(h) = self.badge_cache.iter().find(|(u, _)| *u == cover).map(|(_, h)| *h) {
            if h != self.cfg.badge_hue {
                self.cfg.badge_hue = h;
                self.presence = None;
            }
            return;
        }
        if self.ui_seen || self.opts.offline || self.badge_pending.as_deref() == Some(cover.as_str()) {
            return;
        }
        self.badge_pending = Some(cover.clone());
        self.fetch(Fetch::Badge { url: cover });
    }

    /// `get_cookies`: the session cookies and client context, for a front end's own InnerTube
    /// browsing (kept in memory only, never logged). The first ask starts the player to read them.
    fn cookies_answer(&mut self) -> Value {
        // also when hibernated (a paused queue restored at start): the player comes up on
        // about:blank, reads the cookies on `tui-ready` and loads nothing until a play
        #[cfg(feature = "diag")]
        let before = (self.player.is_some(), self.ready, self.hibernated);
        let branch;
        if self.logged.is_none() {
            if self.player.is_none() {
                branch = "unknown-start-player";
                let _ = self.ensure_player();
            } else if self.ready {
                branch = "unknown-read";
                self.cookie_trigger = "get_cookies";
                let _ = self.send(PCmd::Cookies);
            } else {
                branch = "unknown-wait";
            }
        } else if self.ready && self.player.is_some() && !self.cookie_peek && self.cookies_at.is_none_or(|t| t.elapsed() >= COOKIES_FRESH) {
            // the answer below is this copy; the fresh one comes with the front end's next ask
            branch = "stale-refresh";
            self.cookie_trigger = "get_cookies-refresh";
            let _ = self.send(PCmd::Cookies);
        } else if self.player.is_none() && self.cookies_at.is_none_or(|t| t.elapsed() >= COOKIES_FRESH) {
            // hibernated for a while: Google has rotated the session cookies since, and the old copy
            // reads as signed out. A blank player reads them again and closes; the answer below is
            // still the old copy, `cookies_changed` tells the front ends when the fresh one is in
            branch = "known-no-player-refresh";
            if self.ensure_player().is_ok() {
                self.cookie_peek = true;
            }
        } else if self.player.is_none() {
            // known sign-in but no player, read a moment ago
            branch = "known-no-player";
        } else {
            branch = "fresh";
        }
        let c = self.api.cookies.lock().unwrap().clone();
        let cfg = self.api.cfg.lock().unwrap().clone();
        let mut out = json!({ "cookies": c, "ytcfg": { "clientVersion": cfg.client_version, "visitorData": cfg.visitor_data, "hl": cfg.hl, "gl": cfg.gl }, "gen": self.cookie_gen });
        if self.cookie_peek {
            // this copy is old and a fresh read is running: the front end asks again shortly
            out["refreshing"] = json!(true);
        }
        // diagnostics: the TUI logs this tag next to its apply, so both sides join without clocks
        if ytune_core::diag::on() {
            let rid = ytune_core::innertube::diag_next_id();
            out["diag"] = json!({ "rid": rid, "branch": branch, "logged": self.logged });
            #[cfg(feature = "diag")]
            {
                static DEDUP: ytune_core::diag::Dedup = ytune_core::diag::Dedup::new();
                let logged_now = ytune_core::player::is_logged(&c);
                let key = ytune_core::diag::sample::key_of(&format!("{branch}|{:?}|{logged_now}|{}|{before:?}|{}", self.logged, c.len(), cfg.client_version.is_some()));
                if let Some(rep) = DEDUP.check(key, 600_000) {
                    ytune_core::log::log("svc-get-cookies", json!({
                        "rid": rid, "branch": branch, "logged": self.logged, "ready": before.1, "player": before.0, "hibernated": before.2,
                        "age_s": self.cookies_at.map(|t| t.elapsed().as_secs()), "refresh_sent": branch == "stale-refresh" || branch == "unknown-read",
                        "n": c.len(), "is_logged": logged_now, "has_ytcfg": cfg.client_version.is_some(), "repeats": rep,
                    }));
                }
            }
        }
        let _ = branch;
        out
    }

    pub fn queue(&self) -> &Queue {
        &self.q
    }

    /// The `queue` part: the one built before while the queue (its revision and index) is the same.
    fn queue_part(&self) -> std::sync::Arc<Value> {
        let mut c = self.queue_part.lock().unwrap();
        match c.as_ref() {
            Some((rev, idx, v)) if *rev == self.q.rev && *idx == self.q.idx => v.clone(),
            _ => {
                let v = std::sync::Arc::new(self.q.to_json());
                *c = Some((self.q.rev, self.q.idx, v.clone()));
                v
            }
        }
    }

    pub fn cfg(&self) -> &QueueCfg {
        &self.cfg
    }

    fn ensure_player(&mut self) -> Result<&PlayerHandle, String> {
        if self.player.is_none() {
            // diagnostics: does another process (an old service, the Lite's own player, a login
            // window) hold the same profile while this one opens it?
            ytune_core::diag::ev!("svc-profile", { "what": "open", "held_by_other": ytune_core::player::profile_held(&ytune_core::paths::webview_dir()), "uptime_s": ytune_core::player::uptime_s(), "pid": std::process::id() });
            let h = if self.opts.fake { player::fake::start(self.emit.clone(), None) } else { player::start(ytune_core::paths::webview_dir(), player::gpu_off_setting(), self.emit.clone())? };
            self.ready = false;
            self.player = Some(h);
            ytune_core::diag::ev!("svc-player", { "what": "start", "fake": self.opts.fake, "hibernated": self.hibernated, "want": !self.want.is_empty(), "logged": self.logged });
        }
        Ok(self.player.as_ref().unwrap())
    }

    /// To the player of the current queue: the local songs' one takes the track commands meanwhile.
    fn send(&mut self, c: PCmd) -> Result<(), String> {
        match c {
            PCmd::Load(_) | PCmd::Reload(_) | PCmd::Cmd(_) if self.parked.is_some() => self.send_local(c),
            c => self.send_web(c),
        }
    }

    fn send_local(&mut self, c: PCmd) -> Result<(), String> {
        let c = match c {
            // only a song inside one of the configured `local_dirs`: anything else fails like a broken file
            // (skipped), so a front end cannot have the service open any file it names
            PCmd::Load(_) | PCmd::Reload(_) if !crate::local::inside(self.local_path(), &self.cfg.local_dirs) => {
                ytune_core::log::log("local-refused", json!({ "ext": crate::local::ext(self.local_path()) }));
                self.toast = Some(tr("Arquivo fora da pasta de músicas locais"));
                let _ = self.tx.send(QMsg::Local(json!({ "ev": "yt-error", "p": { "id": self.local_path() } })));
                return Ok(());
            }
            // the player gets the file, the front ends only its id
            PCmd::Load(s) | PCmd::Reload(s) => PCmd::Load(s.replacen(&self.want, self.local_path(), 1)),
            _ if self.local.is_none() => return Ok(()),
            c => c,
        };
        if self.local.is_none() {
            let tx = self.tx.clone();
            let emit: player::Emit = std::sync::Arc::new(move |v| {
                let _ = tx.send(QMsg::Local(v));
            });
            let l = if self.opts.fake { player::fake::start(emit, None) } else { crate::local::start(emit) };
            if self.volume < 0 {
                // no page has told its volume yet (first run): start at a new page's default
                self.volume = 100;
            }
            l.send(PCmd::Cmd(format!("{{op:'setVolume',args:[{}]}}", page_volume(self.volume))));
            if self.muted {
                l.send(PCmd::Cmd("{op:'mute'}".into()));
            }
            self.local = Some(l);
        }
        if !self.local.as_ref().is_some_and(|l| l.send(c)) {
            self.local = None;
            return Err("player not running".into());
        }
        Ok(())
    }

    /// The file of the playing local song.
    fn local_path(&self) -> &str {
        self.q.current().and_then(|x| x["path"].as_str()).unwrap_or("")
    }

    /// Sets the YouTube Music queue aside, paused, for the local songs.
    fn park(&mut self) {
        if self.parked.is_some() {
            return;
        }
        self.bridge("{op:'pauseVideo'}");
        self.set_ad(false, false);
        let mut v = self.handover_state();
        v["playing"] = json!(false);
        // the web player hibernates meanwhile (two browser processes, ~200 MB): its queue comes
        // back paused on the same track and position, loaded again on play
        v["loaded"] = json!(false);
        self.parked = Some(v);
        self.drop_web_player("park");
        self.local_fails = 0;
        self.own_media();
    }

    /// After a cookie read: a jar unlike the last one (another fingerprint) bumps the generation and
    /// tells the front ends to ask `get_cookies` again; the same jar read again says nothing.
    fn note_jar(&mut self, trigger: &str) {
        let fp = ytune_core::player::jar_fingerprint(&self.api.cookies.lock().unwrap());
        let changed = fp != self.cookie_fp;
        if changed {
            self.cookie_fp = fp;
            self.cookie_gen += 1;
            self.out.push(("cookies_changed".into(), json!({ "gen": self.cookie_gen, "logged": self.logged })));
        }
        let _ = trigger;
        ytune_core::diag::ev!("svc-cookies-changed", { "trigger": trigger, "changed": changed, "gen": self.cookie_gen, "n": self.api.cookies.lock().unwrap().len() });
    }

    /// Closes the web player while its queue is parked (the cookies stay in `api`, `logged` as it was).
    fn drop_web_player(&mut self, why: &str) {
        if self.player.take().is_some() {
            let _ = why;
            ytune_core::diag::ev!("svc-player", { "what": "hibernate", "why": why, "logged": self.logged });
        }
        self.ready = false;
        self.web_unloaded();
    }

    /// Stops the local songs and brings the YouTube Music queue back, paused where it was.
    fn unpark(&mut self) {
        let Some(v) = self.parked.take() else { return };
        self.local = None;
        self.hibernated = false;
        self.ended = false;
        (self.t, self.dur) = (0.0, 0.0);
        let loaded = v["loaded"] == true;
        self.restore_own(Some(v));
        if loaded {
            // its page still has the track: play goes on without loading it again
            self.hibernated = false;
            self.sync_next();
        }
        // changed on the local songs meanwhile
        self.push_volume();
        self.bridge(if self.muted { "{op:'mute'}" } else { "{op:'unMute'}" });
        self.own_media();
    }

    /// The web player went away while its queue is parked.
    fn web_unloaded(&mut self) {
        if let Some(p) = self.parked.as_mut() {
            p["loaded"] = json!(false);
        }
    }

    /// Windows: the web view's own media session feeds the system controls, except for local songs.
    fn own_media(&mut self) {
        let local = self.parked.is_some();
        if let Some(i) = self.integ.as_mut() {
            i.set_media_owner(!cfg!(windows) || local);
            i.media_config(self.cfg.media_controls);
        }
    }

    /// Counts the listening of the playing track from here.
    fn track_start(&mut self) {
        match self.q.current().and_then(|x| self.shared(x)) {
            Some(t) => self.tracker.start(t, discord::now_secs()),
            None => self.tracker.stop(),
        }
        self.want_local_art();
    }

    /// What of the playing item may leave the computer (`listen_of`); a local song only with
    /// `local_share` on.
    fn shared(&self, x: &Value) -> Option<ytune_core::scrobble::Track> {
        if is_local(x) && !self.cfg.local_share {
            return None;
        }
        listen_of(&self.want, x)
    }

    /// A tagged local song shown on Discord: its online cover's address, looked up once.
    fn want_local_art(&mut self) {
        let Some(x) = self.q.current() else { return };
        if !is_local(x) || !self.cfg.discord || !self.cfg.local_art || self.want.is_empty() || self.local_art.contains_key(&self.want) || self.shared(x).is_none() {
            return;
        }
        let Some(path) = x["path"].as_str().filter(|p| crate::local::inside(p, &self.cfg.local_dirs)) else { return };
        self.fetch(Fetch::LocalArt { vid: self.want.clone(), path: path.to_string() });
    }

    fn send_web(&mut self, c: PCmd) -> Result<(), String> {
        if !self.ensure_player()?.send(c) {
            ytune_core::diag::ev!("svc-player", { "what": "exit", "logged": self.logged });
            self.player = None;
            return Err("player not running".into());
        }
        Ok(())
    }

    /// Sends the remembered volume (front-end percent) to the page, squared. Nothing while unknown.
    fn push_volume(&mut self) {
        if self.volume < 0 {
            return;
        }
        self.page_vol = page_volume(self.volume);
        self.vol_synced = false;
        let c = format!("{{op:'setVolume',args:[{}]}}", self.page_vol);
        self.bridge(&c);
    }

    /// A volume the page reported (its own linear 0-100). Until it has taken the volume set here its
    /// reports are its startup default and are ignored; after that a change made on the page itself
    /// (a front end's player link) is followed.
    fn page_reported_volume(&mut self, v: f64) {
        let close = (v - self.page_vol as f64).abs() <= 1.0;
        if !self.vol_synced {
            if self.volume >= 0 && !close {
                return;
            }
            self.vol_synced = true;
            if self.volume >= 0 {
                return;
            }
        } else if close {
            return;
        }
        self.page_vol = v.round() as i64;
        self.volume = ui_volume(v);
    }

    fn bridge(&mut self, c: &str) {
        if self.player.is_some() || self.parked.is_some() {
            let _ = self.send(PCmd::Cmd(c.to_string()));
        }
    }

    /// Plays items[i] from the start.
    /// Asks once whether `vid` is labelled "made with AI".
    fn want_ai(&mut self, vid: &str) {
        if !self.cfg.ai_scan || vid.is_empty() || is_local_id(vid) || self.ai.contains_key(vid) || !self.ai_pending.insert(vid.to_string()) {
            return;
        }
        self.fetch(Fetch::Ai { vid: vid.to_string() });
    }

    /// AI tracks are skipped here (a guest follows the host's player instead).
    fn ai_skip_on(&self) -> bool {
        self.cfg.ai_scan && self.cfg.skip_ai && !self.following()
    }

    /// items[j], reached by the queue moving on, is a known AI track to skip.
    fn ai_skip_due(&self, j: usize) -> bool {
        self.ai_skip_on()
            && self.ai_skips < AI_SKIP_MAX
            && self.q.items.get(j).is_some_and(|x| x["ai"] == true || self.ai.get(video_id(x)) == Some(&true))
    }

    fn ai_skipped(&mut self) {
        self.ai_skips += 1;
        log_ev(json!({ "ai-skip": self.want, "n": self.ai_skips }));
        if self.ai_toasts < AI_TOASTS {
            self.ai_toasts += 1;
            self.toast = Some(tr("Pulada: música feita com IA"));
        }
    }

    /// Video ids known to be labelled "made with AI" (front ends badge these rows).
    fn ai_ids(&self) -> Vec<&str> {
        if !self.cfg.ai_scan {
            return Vec::new();
        }
        let mut v: Vec<&str> = self.ai.iter().filter(|(_, a)| **a).map(|(k, _)| k.as_str()).collect();
        v.sort_unstable();
        v
    }

    fn play_at(&mut self, i: usize) -> Result<(), String> {
        self.play_at_from(i, 0.0)
    }

    /// Plays items[i] from `start` seconds in.
    fn play_at_from(&mut self, i: usize, start: f64) -> Result<(), String> {
        let x = self.q.items.get(i).cloned().ok_or("no such track")?;
        let id = video_id(&x).to_string();
        if id.is_empty() {
            return Err("item without videoId".into());
        }
        self.q.idx = Some(i);
        self.want = id.clone();
        self.ai_auto = false;
        self.ai_skips = 0;
        self.want_ai(&id);
        if self.ai_skip_on() {
            // the next one too, so a known AI track is passed over before it loads
            if let Some(n) = self.q.next_index(true).and_then(|j| self.q.items.get(j)).map(|x| video_id(x).to_string()) {
                self.want_ai(&n);
            }
        }
        self.ended_for.clear();
        self.ended = false;
        self.started = Some(Instant::now());
        self.t = start.max(0.0);
        self.dur = ytune_core::item::parse_dur(x["duration"].as_str().unwrap_or(""));
        self.rating = x["rating"].as_str().unwrap_or("none").to_string();
        self.hibernated = false;
        self.idle.reset();
        self.track_start();
        if self.logged == Some(true) && self.parked.is_none() {
            self.fetch(Fetch::Rating { vid: id.clone() });
        }
        self.send(PCmd::Load(if start > 1.0 { format!("{id}&t={}s", start as u64) } else { id }))?;
        self.sync_next();
        self.maybe_more();
        Ok(())
    }

    /// Tells the bridge which track comes next, so it switches right at the end (before YouTube
    /// Music's own autoplay); at the very end the current one, like the desktop app.
    fn sync_next(&mut self) {
        // a guest's queue shows the host's next tracks, but its player never moves on by itself
        let j = if self.following() { self.q.idx } else { self.q.next_index(true).or(self.q.idx) };
        let id = j.and_then(|j| self.q.items.get(j)).map(|x| video_id(x).to_string()).unwrap_or_default();
        self.bridge(&format!("{{op:'setNext',id:{}}}", serde_json::to_string(&id).unwrap()));
    }

    /// The track ended by itself.
    fn advance(&mut self) {
        // a guest waits for the host's next track
        if self.following() {
            return;
        }
        // a host in "requests" mode plays the room queue, not its own
        if self.plays_room_queue() {
            if !self.room_play_next() {
                self.ended = true;
                self.playing = false;
            }
            return;
        }
        let _ = self.next(true);
    }

    /// The account changed: the page plays the current track again with the new session.
    fn reload_want(&mut self) {
        if self.want.is_empty() || self.hibernated || self.player.is_none() || self.parked.is_some() {
            return;
        }
        let id = if self.t > 1.0 { format!("{}&t={}s", self.want, self.t as u64) } else { self.want.clone() };
        let _ = self.send(PCmd::Reload(id));
    }

    /// Recreates the player after hibernation, on the same track and position.
    fn wake(&mut self) -> Result<(), String> {
        if !self.hibernated {
            return Ok(());
        }
        self.hibernated = false;
        self.idle.reset();
        ytune_core::diag::ev!("svc-player", { "what": "wake", "want": !self.want.is_empty(), "logged": self.logged });
        if self.want.is_empty() {
            return Ok(());
        }
        let id = if self.t > 1.0 { format!("{}&t={}s", self.want, self.t as u64) } else { self.want.clone() };
        self.send(PCmd::Load(id))?;
        self.sync_next();
        Ok(())
    }

    fn set_playing(&mut self, on: bool) -> Result<(), String> {
        if self.want.is_empty() {
            return Ok(());
        }
        if on && self.hibernated {
            return self.wake();
        }
        if on && self.ended {
            let i = self.q.idx.unwrap_or(0);
            return self.play_at(i);
        }
        self.bridge(if on { "{op:'playVideo'}" } else { "{op:'pauseVideo'}" });
        Ok(())
    }

    fn items_arg(a: &Value, k: &str) -> Result<Vec<Value>, String> {
        a[k].as_array().cloned().ok_or_else(|| format!("missing '{k}'"))
    }

    fn idx_arg(a: &Value, k: &str) -> Result<usize, String> {
        a[k].as_u64().map(|v| v as usize).ok_or_else(|| format!("missing '{k}'"))
    }

    fn item_arg(a: &Value) -> Result<Value, String> {
        let x = a["x"].clone();
        if x["videoId"].is_string() {
            Ok(x)
        } else {
            Err("missing 'x'".into())
        }
    }

    /// An item with something to play (a song, a playlist or a page).
    fn list_arg(a: &Value, k: &str) -> Result<Value, String> {
        let x = a[k].clone();
        if x["videoId"].is_string() || x["playlistId"].is_string() || x["browseId"].is_string() {
            Ok(x)
        } else {
            Err(format!("missing '{k}'"))
        }
    }

    fn player_op(&mut self, a: &Value) -> Result<Value, String> {
        match a["op"].as_str().unwrap_or("") {
            "close" => return Ok(Value::Null),
            "delete_cookies" => {
                let (tx, rx) = std::sync::mpsc::channel();
                self.send(PCmd::DeleteCookies(tx))?;
                return rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?.map(|_| Value::Null);
            }
            _ => {}
        }
        let c = player_cmd(a)?;
        match &c {
            // the queue picks the track here: a raw load is a front end's own (e.g. login check)
            PCmd::Load(_) | PCmd::Reload(_) => {}
            // a page command on a hibernating player would only start an empty page
            PCmd::Cmd(_) | PCmd::Eval(_) | PCmd::SetAd(_) | PCmd::SkipAd if self.player.is_none() => return Ok(Value::Null),
            _ => {}
        }
        self.send_web(c)?;
        Ok(Value::Null)
    }

    fn run_cmd(&mut self, cmd: &str, a: &Value) -> Result<Value, String> {
        // a room (its guests, the relay) only plays YouTube Music
        let files = is_local(&a["x"]) || is_local(&a["song"]) || a["tracks"].as_array().is_some_and(|l| l.iter().any(is_local));
        if files && self.room.is_some() {
            return Err(tr("Saia da sala para tocar músicas locais"));
        }
        match cmd {
            "radio" | "play_list" if files => return Err(youtube_only()),
            "radio" | "play_list" | "play_query" | "together_create" | "together_join" => self.unpark(),
            _ => {}
        }
        // in a room, the host's (and a DJ's) song or list click asks first: play now (everyone
        // follows), play next or add to the queue; the front end answers `together_host_pick`
        if matches!(cmd, "play_tracks" | "play_list") && !self.pick_now && (self.hosting() || self.is_dj()) {
            return Err("room_pick_needed".into());
        }
        if self.following() && GUEST_BLOCKED.contains(&cmd) {
            // a DJ's playback and queue commands go to the host, which runs them
            if let Some(r) = self.dj_forward(cmd, a) {
                r?;
                return Ok(self.parts().snapshot());
            }
            return Err(tr("Ouvindo junto: quem escolhe as músicas é o anfitrião"));
        }
        if let Some(r) = self.together_cmd(cmd, a) {
            r?;
            return Ok(self.parts().snapshot());
        }
        match cmd {
            "status" => {}
            "queue" => return Ok(self.q.to_json()),
            "player" => return self.player_op(a),
            "get_cookies" => return Ok(self.cookies_answer()),
            "play_tracks" => {
                let mut tracks: Vec<Value> = Self::items_arg(a, "tracks")?.into_iter().filter(|x| x["videoId"].is_string()).collect();
                if tracks.is_empty() {
                    return Err("no tracks".into());
                }
                let mut i = (a["i"].as_u64().unwrap_or(0) as usize).min(tracks.len() - 1);
                // local songs and YouTube Music never share a queue: the picked one's kind stays
                let local = is_local(&tracks[i]);
                i = tracks[..i].iter().filter(|x| is_local(x) == local).count();
                tracks.retain(|x| is_local(x) == local);
                if local {
                    self.park();
                } else {
                    self.unpark();
                }
                if a["shuffled"] == true {
                    // "shuffle play": the whole list shuffled, from its top
                    shuffle(&mut tracks);
                    i = 0;
                }
                self.req_gen += 1;
                self.set_list(tracks, i, None);
                let i = self.q.idx.unwrap_or(0);
                self.play_at(i)?;
            }
            "radio" => {
                let song = Self::list_arg(a, "song")?;
                self.start_radio(song)?;
            }
            "play_list" => {
                let x = Self::list_arg(a, "x")?;
                self.req_gen += 1;
                self.toast = Some(trf("Abrindo {}…", &[x["title"].as_str().unwrap_or("")]));
                self.fetch(Fetch::List { gen: self.req_gen, x });
            }
            "play_query" => {
                let q = a["q"].as_str().unwrap_or("").trim().to_string();
                if q.is_empty() {
                    return Err("missing 'q'".into());
                }
                self.req_gen += 1;
                self.fetch(Fetch::Query { gen: self.req_gen, q });
            }
            "queue_set" => {
                // the front end edited the queue (more tracks, reorder, shuffle): no restart
                let tracks = Self::items_arg(a, "tracks")?;
                if files && (self.parked.is_none() || !tracks.iter().all(is_local)) {
                    return Err(youtube_only());
                }
                if !files {
                    self.unpark();
                }
                let hint = a["idx"].as_u64().map(|i| i as usize);
                let want = self.want.clone();
                self.q.replace_keep(tracks, &want, hint);
                if let Some(s) = a["shuffle"].as_bool() {
                    self.q.shuffle = s;
                    self.q.touch();
                }
                if a["new"] == true {
                    self.q.gen += 1;
                    self.q.touch();
                    // a front end's own list: its radio continuation is its business
                    self.req_gen += 1;
                    self.cont = None;
                    self.unshuffled = None;
                }
                self.sync_next();
            }
            "play_index" => {
                let i = Self::idx_arg(a, "i")?;
                self.play_at(i)?;
            }
            "next" => self.next(false)?,
            "back" => {
                if let Some(j) = self.q.prev_index() {
                    self.play_at(j)?;
                }
            }
            "prev" => {
                if self.t > 3.0 {
                    self.bridge("{op:'seek',t:0}");
                } else if let Some(j) = self.q.prev_index() {
                    self.play_at(j)?;
                }
            }
            "toggle" => {
                let on = !self.playing || self.hibernated;
                self.set_playing(on)?;
            }
            "play" => self.set_playing(true)?,
            "pause" => self.set_playing(false)?,
            "stop" => {
                self.set_playing(false)?;
                self.bridge("{op:'seek',t:0}");
            }
            "seek" => {
                if self.want.is_empty() {
                    return Err("nothing is playing".into());
                }
                let t = a["t"].as_f64().or_else(|| a["rel"].as_f64().map(|d| self.t + d)).ok_or("missing 't'")?.max(0.0);
                self.t = t;
                if self.hibernated {
                    self.wake()?;
                } else {
                    self.bridge(&format!("{{op:'seek',t:{}}}", t.floor()));
                }
            }
            "vol" => {
                let v = a["v"].as_f64().or_else(|| a["rel"].as_f64().map(|d| self.volume.max(0) as f64 + d)).ok_or("missing 'v'")?;
                self.volume = v.round().clamp(0.0, 100.0) as i64;
                self.push_volume();
            }
            "mute" => {
                self.muted = a["on"].as_bool().unwrap_or(!self.muted);
                self.bridge(if self.muted { "{op:'mute'}" } else { "{op:'unMute'}" });
            }
            "shuffle" => {
                let on = a["on"].as_bool().unwrap_or(!self.q.shuffle);
                self.toggle_shuffle(on);
                self.sync_next();
            }
            "repeat" => {
                self.q.repeat = match a["r"].as_u64() {
                    Some(r) => r.min(2) as u8,
                    None => (self.q.repeat + 1) % 3,
                };
                self.q.touch();
                self.sync_next();
            }
            "queue_add" | "queue_next" => {
                let x = Self::item_arg(a)?;
                match (is_local(&x), self.parked.is_some()) {
                    // each kind only goes into its own queue
                    (true, false) => return self.run_cmd("play_tracks", &json!({ "tracks": [x] })),
                    (false, true) if self.parked_add(&x, cmd == "queue_next") => return Ok(self.parts().snapshot()),
                    (false, true) => self.unpark(),
                    _ => {}
                }
                let was_empty = self.q.idx.is_none();
                self.q.add(x, cmd == "queue_next");
                if let Some(u) = self.unshuffled.as_mut() {
                    u.push(a["x"].clone());
                }
                if was_empty {
                    let i = self.q.idx.unwrap_or(0);
                    self.play_at(i)?;
                } else {
                    self.sync_next();
                }
            }
            "queue_remove" => {
                if !self.q.remove(Self::idx_arg(a, "i")?) {
                    return Err("cannot remove that track".into());
                }
                self.sync_next();
            }
            "queue_move" => {
                if !self.q.move_item(Self::idx_arg(a, "from")?, Self::idx_arg(a, "to")?) {
                    return Err("cannot move that track".into());
                }
                self.sync_next();
            }
            "queue_clear" if self.parked.is_some() => self.unpark(),
            "queue_clear" => {
                self.q.clear();
                self.cont = None;
                self.unshuffled = None;
                self.req_gen += 1;
                self.want.clear();
                self.tracker.stop();
                self.bridge("{op:'pauseVideo'}");
            }
            "skip_ad" => {
                // YouTube's own Skip, only when YouTube offers it
                if self.ad && self.can_skip && self.player.is_some() {
                    self.send(PCmd::SkipAd)?;
                } else if self.ad {
                    self.toast = Some(tr("O YouTube ainda não ofereceu o Pular"));
                } else {
                    self.toast = Some(tr("Nenhum anúncio tocando"));
                }
            }
            "rating" if self.parked.is_some() => {}
            "rating" => {
                // the front end rated the track itself (likes through its own InnerTube)
                let prev = std::mem::replace(&mut self.rating, a["r"].as_str().unwrap_or("none").to_string());
                // a like, or an unlike of the track: what the room hears (v5)
                if !self.want.is_empty() && (self.rating == "like" || prev == "like") {
                    self.rated.insert(self.want.clone(), self.rating == "like");
                }
            }
            "like" => self.rate("like")?,
            "unlike" => self.rate("removelike")?,
            "dislike" => self.rate("dislike")?,
            "rate" => self.rate(a["action"].as_str().unwrap_or("like"))?,
            "reload" => {
                if !self.want.is_empty() && !self.hibernated {
                    let id = if self.t > 1.0 { format!("{}&t={}s", self.want, self.t as u64) } else { self.want.clone() };
                    self.send(PCmd::Reload(id))?;
                }
            }
            // older TUI clients after saving tui.toml; settings now come with `config`
            "reload_config" => {}
            // the badge colour a front end picked from the cover it shows (not persisted)
            "badge" => self.set_badge_hue_for(a["url"].as_str().unwrap_or(""), a["hue"].as_u64().unwrap_or(0)),
            "login" => {
                // the sign-in window opens next to the player, on the same profile: the front end
                // never opens a second web view while the service owns it
                if self.login_open {
                    return Ok(self.parts().snapshot());
                }
                if self.parked.is_none() {
                    self.hibernated = false;
                }
                self.idle.reset();
                self.send(PCmd::Login)?;
            }
            "logout" => {
                let (tx, rx) = std::sync::mpsc::channel();
                self.send(PCmd::DeleteCookies(tx))?;
                rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())??;
                ytune_core::diag::ev!("svc-login-change", { "what": "logged", "reason": "logout", "old": self.logged, "new": false, "account_cleared": true, "api_jar_cleared": true });
                self.logged = Some(false);
                self.account.clear();
                self.remember_account();
                self.api.cookies.lock().unwrap().clear();
                self.note_jar("logout");
                self.reload_want();
            }
            "config" => {
                let before = self.cfg.clone();
                self.cfg.apply(a)?;
                if self.cfg != before {
                    self.config_changed(&before);
                }
                // every front end shows the same music folders
                if self.cfg.local_dirs != before.local_dirs {
                    ytune_core::diag::ev!("svc-local-dirs", { "before": before.local_dirs.len(), "after": self.cfg.local_dirs.len(), "set": self.cfg.local_dirs_set });
                    self.out.push(("config".into(), self.cfg.to_json()));
                }
                return Ok(self.cfg.to_json());
            }
            "scrobble" => {
                let op = ScrobbleOp::from_remote(a)?;
                if let Some(i) = self.integ.as_mut() {
                    i.scrobble(op);
                }
            }
            o => return Err(format!("unknown command '{o}'")),
        }
        Ok(self.parts().snapshot())
    }

    fn config_changed(&mut self, before: &QueueCfg) {
        if !self.opts.bare {
            self.cfg.save();
        }
        if before.ai_scan && !self.cfg.ai_scan {
            // off: forget what was found, so nothing is badged or skipped
            self.ai.clear();
            self.ai_pending.clear();
            self.ai_skips = 0;
        } else if !before.ai_scan && self.cfg.ai_scan && !self.want.is_empty() {
            let w = self.want.clone();
            self.want_ai(&w);
        }
        if before.idle_minutes != self.cfg.idle_minutes {
            self.idle.reset();
        }
        crate::local::set_online_art(self.cfg.local_art);
        if before.local_share != self.cfg.local_share || (!before.local_art && self.cfg.local_art) || (!before.discord && self.cfg.discord) {
            // the playing local song joins (or leaves) the integrations now
            self.track_start();
        }
        if before.language != self.cfg.language {
            ytune_core::i18n::set(ytune_core::i18n::resolve(&self.cfg.language));
        }
        if let Some(i) = self.integ.as_mut() {
            if before.discord != self.cfg.discord || before.discord_bar != self.cfg.discord_bar {
                i.discord_config(self.cfg.discord, &self.cfg.discord_bar);
            }
            if before.scrobble != self.cfg.scrobble {
                i.scrobble(ScrobbleOp::Enable(self.cfg.scrobble));
            }
            if before.media_controls != self.cfg.media_controls {
                i.media_config(self.cfg.media_controls);
            }
        }
        // the badge is part of the presence
        self.presence = None;
    }

    /// Adds a YouTube Music track to its parked queue; false when that one is empty.
    fn parked_add(&mut self, x: &Value, next: bool) -> bool {
        let Some(p) = self.parked.as_mut() else { return false };
        let idx = p["idx"].as_u64().map(|i| i as usize);
        let (Some(items), Some(i)) = (p["items"].as_array_mut(), idx) else { return false };
        let at = if next { (i + 1).min(items.len()) } else { items.len() };
        items.insert(at, x.clone());
        if let Some(u) = p["unshuffled"].as_array_mut() {
            u.push(x.clone());
        }
        true
    }

    /// The web player's events while local songs play: only the ones about the session count.
    fn on_parked_player(&mut self, v: Value) {
        match v["ev"].as_str().unwrap_or("") {
            // it was told to pause (or a front end's player link started it): one sound at a time
            "yt-time" | "yt-state" if v["p"]["s"] == 1 => {
                if self.player.is_some() {
                    let _ = self.send_web(PCmd::Cmd("{op:'pauseVideo'}".into()));
                }
            }
            "yt-time" | "yt-state" | "yt-ad" | "yt-ad-stale" | "yt-error" | "yt-foreign" => {}
            "yt-ready" => {
                self.ready = true;
                let _ = self.send(PCmd::Cookies);
            }
            "process-failed" => {
                self.player = None;
                self.ready = false;
                self.web_unloaded();
            }
            // started meanwhile for the session only (sign-in, a front end's get_cookies): once the
            // cookies are read and no sign-in window is open it goes away again
            "tui-cookies" => {
                self.on_player(v);
                if !self.login_open {
                    self.drop_web_player("parked-cookies");
                }
            }
            _ => self.on_player(v),
        }
    }

    fn on_local(&mut self, mut v: Value) {
        if self.parked.is_none() {
            return;
        }
        match v["ev"].as_str().unwrap_or("") {
            "tui-player-error" => {
                self.playing = false;
                self.toast = Some(trf("Player indisponível: {}", &[v["p"]["e"].as_str().unwrap_or("?")]));
                return;
            }
            ev @ ("yt-time" | "yt-state" | "yt-error") => {
                // a late report of the song before this one
                if v["p"]["id"].as_str() != Some(self.local_path()) {
                    return;
                }
                if ev == "yt-error" {
                    self.toast = Some(tr("Faixa indisponível, pulando…"));
                    self.local_fails += 1;
                    if self.local_fails < self.q.items.len() {
                        let _ = self.next(false);
                    } else {
                        // none of them plays (the disk is gone)
                        self.unpark();
                    }
                    return;
                }
                if v["p"]["s"] == 1 {
                    self.local_fails = 0;
                }
                v["p"]["id"] = json!(self.want);
            }
            _ => return,
        }
        self.on_player(v);
    }

    fn on_player(&mut self, v: Value) {
        let ev = v["ev"].as_str().unwrap_or("").to_string();
        let p = &v["p"];
        let fresh = self.started.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        let on_want = p["id"].as_str() == Some(self.want.as_str());
        match ev.as_str() {
            "tui-ready" => {
                self.ready = true;
                // the web view is up (about:blank before any track): the session cookies can be
                // read now, a front end may be browsing anonymously until they come
                ytune_core::diag::ev!("svc-player", { "what": "ready-blank", "logged": self.logged });
                if self.logged.is_none() || self.cookie_peek {
                    self.cookie_trigger = if self.cookie_peek { "hibernated-refresh" } else { "tui-ready" };
                    let _ = self.send(PCmd::Cookies);
                }
            }
            "tui-login" => match p["state"].as_str() {
                Some("open") => self.login_open = true,
                Some("closed") => {
                    self.login_open = false;
                    // read the session the window left (the front ends get the cookies too)
                    self.cookie_trigger = "login-closed";
                    let _ = self.send(PCmd::Cookies);
                    self.reload_want();
                }
                _ => self.login_open = false,
            },
            "tui-cookies" => {
                let trigger = std::mem::take(&mut self.cookie_trigger);
                let _ = trigger;
                let peek = std::mem::take(&mut self.cookie_peek);
                if p["ok"] != true {
                    // a failed read changes nothing (it used to leave no trace)
                    ytune_core::diag::ev!("svc-cookies-read", { "trigger": trigger, "ok": false, "err": p["e"].as_str().or(p["error"].as_str()).map(|e| e.chars().take(80).collect::<String>()), "was": self.logged });
                }
                if p["ok"] == true {
                    let c: ytune_core::player::Cookies = serde_json::from_value(p["cookies"].clone()).unwrap_or_default();
                    let logged = ytune_core::player::is_logged(&c);
                    let was = self.logged;
                    {
                        let prev = self.api.cookies.lock().unwrap();
                        let lost = ytune_core::player::login_cookies_lost(&prev, &c);
                        if !lost.is_empty() {
                            ytune_core::diag::ev!("svc-login-cookies-lost", {
                                "trigger": trigger, "lost": lost, "prev_n": prev.len(), "n": c.len(),
                                "uptime_s": ytune_core::player::uptime_s(), "prev_age_s": self.cookies_at.map(|t| t.elapsed().as_secs()),
                                "profile_locked": ytune_core::player::profile_held(&ytune_core::paths::webview_dir()),
                            });
                        }
                    }
                    ytune_core::diag::ev!("svc-cookies-read", {
                        "trigger": trigger, "ok": true, "jar": ytune_core::diag::redact::cookie_summary(&c), "was": was,
                        "prev_age_s": self.cookies_at.map(|t| t.elapsed().as_secs()), "player": self.player.is_some(), "ready": self.ready,
                    });
                    if was != Some(logged) {
                        ytune_core::diag::ev!("svc-login-change", { "what": "logged", "reason": "cookie-read", "trigger": trigger, "old": was, "new": logged, "account_cleared": !logged, "api_jar_cleared": !logged });
                    }
                    self.logged = Some(logged);
                    self.cookies_at = Some(Instant::now());
                    *self.api.cookies.lock().unwrap() = if logged { c } else { Default::default() };
                    ytune_core::diag::ev!("svc-set-cookies", { "is_logged": logged, "n": self.api.cookies.lock().unwrap().len(), "emptied": !logged });
                    self.note_jar(trigger);
                    if !logged {
                        self.account.clear();
                        self.remember_account();
                    } else if was != Some(true) {
                        // signed in already known: keep the remembered name until the new one comes
                        if self.account.is_empty() {
                            if let Some((true, n)) = &self.known_account {
                                self.account = n.clone();
                            }
                        }
                        self.remember_account();
                        self.fetch(Fetch::Account);
                    }
                }
                if peek && self.hibernated && self.parked.is_none() && !self.login_open {
                    // the parked queue's own handler drops it already
                    ytune_core::diag::ev!("svc-player", { "what": "cookie-peek-close", "logged": self.logged });
                    self.drop_web_player("cookie-peek");
                }
            }
            "yt-cfg" => {
                self.api.cfg.lock().unwrap().merge(p);
            }
            "process-failed" => {
                // the browser process died: rebuild the web view on the same track
                ytune_core::diag::ev!("svc-player", { "what": "process-failed", "kind": p["kind"], "recreate": self.player.is_some(), "logged": self.logged });
                if let Some(h) = &self.player {
                    self.ready = false;
                    h.send(PCmd::Recreate(self.want.clone()));
                }
            }
            "yt-ready" => {
                self.ready = true;
                ytune_core::diag::ev!("svc-player", { "what": "ready-page", "logged": self.logged });
                // who is signed in on the profile (front ends browse with these cookies)
                self.cookie_trigger = "yt-ready";
                let _ = self.send(PCmd::Cookies);
                self.push_volume();
                // a track picked while the page was still loading
                if !self.want.is_empty() && !on_want && !self.hibernated {
                    let _ = self.send(PCmd::Load(self.want.clone()));
                    self.sync_next();
                }
            }
            "yt-foreign" => {
                // YouTube Music started its own pick (autoplay): the queue takes over right away
                if !self.want.is_empty() && !on_want {
                    let _ = self.send(PCmd::Load(self.want.clone()));
                }
            }
            "yt-time" => {
                let ad = p["ad"] == true;
                if !ad && on_want {
                    self.t = p["t"].as_f64().unwrap_or(0.0);
                    let d = p["d"].as_f64().unwrap_or(0.0);
                    if d > 0.0 {
                        self.dur = d;
                    }
                }
                if let Some(v) = p["v"].as_f64() {
                    self.page_reported_volume(v);
                }
                if let Some(m) = p["m"].as_bool() {
                    self.muted = m;
                }
                if ad {
                    self.ad_pos = [p["at"].as_f64().unwrap_or(0.0).max(0.0), p["ad_d"].as_f64().unwrap_or(0.0)];
                }
                self.playing = p["s"] == 1;
                let playing = self.playing && on_want && !ad;
                let evs = self.tracker.tick(self.t, self.dur, playing, ad, Instant::now());
                if let Some(i) = self.integ.as_mut() {
                    for e in evs {
                        i.scrobble(ScrobbleOp::Ev(e));
                    }
                }
                if !ad && self.ad {
                    // a missed "ad over" edge must not leave the queue in ad mode
                    self.set_ad(false, false);
                }
                // track over while the ad flag was up (its end edge was ignored then)
                if !ad && p["s"] == 0 && on_want && self.ended_for != self.want && !fresh {
                    self.ended_for = self.want.clone();
                    self.advance();
                }
            }
            "yt-state" => {
                self.playing = p["s"] == 1;
                if p["s"] == 0 && !self.ad && on_want && self.ended_for != self.want && !fresh {
                    self.ended_for = self.want.clone();
                    self.advance();
                }
            }
            "yt-ad" => {
                let ad = p["ad"] == true;
                self.ad_cd = [p["cd"].as_i64().unwrap_or(-1), p["left"].as_i64().unwrap_or(-1)];
                self.set_ad(ad, ad && p["skip"] == true);
            }
            "yt-ad-stale" => self.set_ad(false, false),
            "yt-error" => {
                if on_want {
                    self.toast = Some(ytune_core::i18n::tr("Faixa indisponível, pulando…"));
                }
            }
            "yt-media" => match p.as_str() {
                Some("next") => {
                    let _ = self.run_cmd("next", &json!({}));
                }
                Some("prev") => {
                    let _ = self.run_cmd("prev", &json!({}));
                }
                _ => {}
            },
            _ => {}
        }
        if !ev.is_empty() && !private_event(&ev) {
            self.out.push(("player".into(), v));
        }
    }

    fn set_ad(&mut self, ad: bool, skip: bool) {
        if ad != self.ad {
            log_ev(json!({ "ad": ad, "can_skip": skip, "video": self.want }));
        }
        if !ad {
            self.auto_skip = (0, None);
            self.ad_cd = [-1, -1];
            self.ad_pos = [0.0, 0.0];
        }
        self.ad = ad;
        self.can_skip = skip;
        if let Some(h) = &self.player {
            h.send(PCmd::SetAd(ad));
        }
        // "Pular anúncios": YouTube's own Skip once offered, at most 3 tries 1.5 s apart
        if ad && skip && self.cfg.auto_skip_ads && !self.following() {
            let (n, last) = self.auto_skip;
            if n < 3 && last.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
                self.auto_skip = (n + 1, Some(Instant::now()));
                let _ = self.send(PCmd::SkipAd);
            }
        }
    }

    fn on_integration(&mut self, e: IntegrationEv) {
        match e {
            IntegrationEv::Media(c) => {
                use ytune_media::MediaCmd as M;
                let (cmd, a) = match c {
                    M::Toggle => ("toggle", json!({})),
                    M::Play => ("play", json!({})),
                    M::Pause => ("pause", json!({})),
                    M::Stop => ("stop", json!({})),
                    M::Next => ("next", json!({})),
                    M::Prev => ("prev", json!({})),
                    M::SetPosition(d) => ("seek", json!({ "t": d.as_secs_f64() })),
                    M::Raise | M::Quit => return,
                };
                let _ = self.run_cmd(cmd, &a);
            }
            IntegrationEv::Scrobble(v) => {
                // after any change the front ends also get the new status (user, pending)
                let changed = v["k"] != "status";
                if !changed {
                    self.scrobble_status = json!({ "lb": v["lb"], "pending": v["pending"] });
                } else if v["k"] == "lb_ok" && !self.cfg.scrobble {
                    // connecting is the opt-in: scrobbling turns on
                    let before = self.cfg.clone();
                    self.cfg.scrobble = true;
                    self.config_changed(&before);
                }
                self.out.push(("scrobble".into(), v));
                if changed {
                    if let Some(i) = self.integ.as_mut() {
                        i.scrobble(ScrobbleOp::Refresh);
                    }
                }
            }
        }
    }

    fn presence_now(&self) -> Option<Presence> {
        let x = self.q.current()?;
        if self.want.is_empty() {
            return None;
        }
        let track = self.shared(x)?;
        Some(Presence {
            video_id: track.video_id,
            title: track.title,
            artist: song_sub(x),
            thumb: if self.parked.is_some() { self.local_art.get(&self.want).filter(|_| self.cfg.local_art).cloned().unwrap_or_default() } else { art_thumb(x) },
            playing: self.playing && !self.ad,
            start: discord::now_secs() - self.t.max(0.0) as i64,
            d: self.dur,
            liked: self.rating == "like",
            badge: self.cfg.badge_url(),
        })
    }
}

/// Listen together (PROTOCOL.md "Listen together"): the room this service is in, as host or guest.
impl QueueSession {
    /// A guest following its host: the host picks what plays.
    fn following(&self) -> bool {
        self.room.as_ref().is_some_and(|r| r.role == Role::Guest)
    }

    fn together_part(&self) -> Value {
        match &self.room {
            None => json!({ "role": "none", "code": "", "me": "", "members": [], "connected": false, "last_error": "", "suggestions": [],
                "settings": ytune_core::together::RoomSettings::default().to_json(), "room_queue": [], "can_send": false, "status": self.room_end,
                "my_role": "none", "can_control": false, "host_upcoming": [], "host_cur": null, "host_at": 0 }),
            Some(r) => {
                let my_role = ytune_core::together::my_role(r.role.as_str(), &r.me, &r.members);
                json!({ "role": r.role.as_str(), "code": r.code, "me": r.me, "members": r.members, "connected": r.connected, "last_error": r.last_error,
                    "suggestions": r.suggestions, "settings": r.settings.to_json(), "room_queue": r.room_queue,
                    "can_send": r.connected && r.settings.can_send(my_role != "guest"), "status": "",
                    "my_role": my_role, "can_control": my_role == "host" || (my_role == "dj" && r.connected),
                    "host_upcoming": if r.role == Role::Guest { r.host_upcoming.clone() } else { vec![] },
                    "host_cur": if r.role == Role::Guest { json!(r.host_cur) } else { Value::Null },
                    "host_at": if r.role == Role::Guest { r.host_at } else { 0 } })
            }
        }
    }

    fn open_room(&mut self, role: Role, code: Option<String>, name: &str) {
        self.room_gen += 1;
        let gen = self.room_gen;
        let tx = self.tx.clone();
        let link = Link::start(&crate::together::relay_for(&self.cfg.together_relay), role, code.clone(), name, std::sync::Arc::new(move |e| {
            let _ = tx.send(QMsg::Together(gen, e));
        }));
        self.room_end.clear();
        self.room = Some(Room {
            relay_v: 1,
            role,
            code: code.unwrap_or_default(),
            gen,
            link: Some(link),
            members: json!([]),
            connected: false,
            last_error: String::new(),
            me: String::new(),
            settings: Default::default(),
            room_queue: vec![],
            suggestions: vec![],
            sent: None,
            host: None,
            offset: None,
            saved: None,
            calm_until: None,
            host_upcoming: vec![],
            host_cur: None,
            host_at: 0,
            up_sent: None,
            up_changed: None,
            likes_sent: None,
            likes_changed: None,
        });
        log_ev(json!({ "together": role.as_str() }));
    }

    /// Leaves the room (closing the link); a guest gets its own queue back. `status`: why, shown
    /// in the `together` part until the next room.
    fn close_room(&mut self, status: String) {
        let Some(mut r) = self.room.take() else { return };
        r.link = None;
        self.room_end = status;
        if r.role == Role::Guest {
            self.restore_own(r.saved.take());
        }
        log_ev(json!({ "together_end": self.room_end }));
    }

    /// The guest's own queue back, as it was when it joined (paused if it was paused).
    fn restore_own(&mut self, saved: Option<Value>) {
        let restored = self.restored;
        self.bridge("{op:'pauseVideo'}");
        self.playing = false;
        self.q.clear();
        self.want.clear();
        self.cont = None;
        self.unshuffled = None;
        self.tracker.stop();
        if let Some(mut v) = saved {
            // the volume set while listening together stays
            v["volume"] = Value::Null;
            self.restore(&v);
        }
        self.restored = restored;
    }

    /// The `together_*` commands; None for any other command.
    fn together_cmd(&mut self, cmd: &str, a: &Value) -> Option<Result<(), String>> {
        let name = || a["name"].as_str().unwrap_or("").trim().chars().take(32).collect::<String>();
        Some(match cmd {
            "together_create" => {
                if self.room.is_some() {
                    return Some(Err(tr("Você já está numa sessão de ouvir junto")));
                }
                self.open_room(Role::Host, None, &name());
                Ok(())
            }
            "together_join" => {
                if self.room.is_some() {
                    return Some(Err(tr("Você já está numa sessão de ouvir junto")));
                }
                let code = a["code"].as_str().unwrap_or("").trim().to_uppercase();
                if !ytune_core::together::valid_code(&code) {
                    return Some(Err(tr("Código de sala inválido")));
                }
                let saved = self.handover_state();
                self.open_room(Role::Guest, Some(code), &name());
                if let Some(r) = self.room.as_mut() {
                    r.saved = Some(saved);
                }
                Ok(())
            }
            "together_leave" => {
                self.close_room(String::new());
                Ok(())
            }
            // v1 name of together_send
            "together_send" | "together_suggest" => self.together_send(a),
            "together_settings" => {
                let Some(r) = self.room.as_mut().filter(|r| r.role == Role::Host) else { return Some(Err(tr("Só o anfitrião muda as regras da sala"))) };
                let s = match r.settings.merged(a) {
                    Ok(s) => s,
                    Err(e) => return Some(Err(e)),
                };
                if !r.connected {
                    return Some(Err(tr("Sem conexão com a sala")));
                }
                r.settings = s;
                if let Some(l) = &r.link {
                    let mut m = s.to_json();
                    m["t"] = json!("room");
                    l.send(&m);
                }
                log_ev(json!({ "together_settings": s.to_json() }));
                Ok(())
            }
            "together_dj" => {
                let Some(r) = self.room.as_ref().filter(|r| r.role == Role::Host) else { return Some(Err(tr("Só o anfitrião escolhe quem é DJ"))) };
                let id = a["id"].as_str().unwrap_or("");
                let on = a["on"].as_bool().unwrap_or(true);
                let known = r.members.as_array().is_some_and(|l| l.iter().any(|m| m["id"] == id && m["host"] != true));
                if !known {
                    return Some(Err(tr("Essa pessoa não está na sala")));
                }
                if !r.connected {
                    return Some(Err(tr("Sem conexão com a sala")));
                }
                if let Some(l) = &r.link {
                    l.send(&json!({ "t": "role", "id": id, "dj": on }));
                }
                log_ev(json!({ "together_dj": on }));
                Ok(())
            }
            "together_host_pick" => self.host_pick(a),
            "together_jump" => self.together_jump(a),
            "together_queue_op" if self.is_dj() => {
                let m = match ytune_core::together::ctl_msg("queue_op", a) {
                    Ok(m) => m,
                    Err(e) => return Some(Err(e)),
                };
                self.send_ctl(m)
            }
            "together_queue_op" => {
                let Some(r) = self.room.as_mut().filter(|r| r.role == Role::Host) else { return Some(Err(tr("Só o anfitrião mexe na fila da sala"))) };
                let op = a["op"].as_str().unwrap_or("");
                let id = a["id"].as_str().unwrap_or("");
                if op == "pop" {
                    return Some(Err("unknown queue op 'pop'".into()));
                }
                if !r.connected {
                    return Some(Err(tr("Sem conexão com a sala")));
                }
                match ytune_core::together::apply_queue_op(&mut r.room_queue, op, id, a["to"].as_i64()) {
                    Err(e) => Err(e),
                    Ok(false) if op != "clear" => Err("no such entry".into()),
                    Ok(_) => {
                        if let Some(l) = &r.link {
                            l.send(&json!({ "t": "queue_op", "op": op, "id": id, "to": a["to"] }));
                        }
                        Ok(())
                    }
                }
            }
            "together_accept" | "together_dismiss" => {
                let key = |s: &Value| if a["id"].is_string() { s["id"] == a["id"] } else { s["vid"] == a["vid"] };
                let Some(r) = self.room.as_mut().filter(|r| r.role == Role::Host) else { return Some(Err(tr("Só o anfitrião aceita sugestões"))) };
                let Some(i) = r.suggestions.iter().position(key) else { return Some(Err("no such suggestion".into())) };
                let s = r.suggestions.remove(i);
                if let (Some(id), Some(l)) = (s["id"].as_str(), &r.link) {
                    l.send(&json!({ "t": "sugg_op", "op": if cmd == "together_accept" { "accept" } else { "dismiss" }, "id": id }));
                }
                if cmd == "together_dismiss" {
                    return Some(Ok(()));
                }
                let Some(x) = ytune_core::together::entry_item(&s) else { return Some(Err("missing 'vid'".into())) };
                self.run_cmd("queue_next", &json!({ "x": x })).map(|_| ())
            }
            _ => return None,
        })
    }

    fn on_together(&mut self, gen: u64, e: TEv) {
        let Some(r) = self.room.as_mut().filter(|r| r.gen == gen) else { return };
        match e {
            TEv::Created(code) => r.code = code,
            TEv::Up(v) => {
                r.me = v["id"].as_str().unwrap_or("").to_string();
                r.relay_v = v["v"].as_u64().unwrap_or(1);
                // a new socket starts without likes on the relay
                r.likes_sent = None;
                r.likes_changed = None;
                if r.role == Role::Host {
                    // the relay keeps the settings on the host's socket: a (re)connection restates them
                    // (a new host socket also starts with empty room lists)
                    r.room_queue.clear();
                    r.suggestions.clear();
                    r.up_sent = None;
                    r.up_changed = None;
                    if let Some(l) = &r.link {
                        let mut m = r.settings.to_json();
                        m["t"] = json!("room");
                        l.send(&m);
                    }
                }
                r.connected = true;
                r.last_error.clear();
                // the host (re)sends its state at once; a guest waits for the relay's
                r.sent = None;
            }
            TEv::Offset(o) => r.offset = Some(o),
            TEv::Down { error, retry_in } => {
                r.connected = false;
                r.last_error = trf("Conexão perdida ({}); tentando de novo em {} s", &[&error, &retry_in.to_string()]);
            }
            TEv::Msg(v) => match v["t"].as_str().unwrap_or("") {
                "members" => r.members = v["list"].clone(),
                "host_away" if r.role == Role::Guest => {
                    // nothing to follow until the host is back (its last state would just go stale)
                    r.host = None;
                    r.last_error = tr("O anfitrião caiu; esperando ele voltar");
                }
                "host_back" if r.role == Role::Guest => r.last_error.clear(),
                "state" if r.role == Role::Guest => {
                    if let Some(h) = ytune_core::together::HostState::from_msg(&v) {
                        r.host = Some(h);
                        // a fresh host state is followed at once
                        r.calm_until = None;
                    }
                }
                "room" => r.settings = ytune_core::together::RoomSettings::default().merged(&v).unwrap_or_default(),
                "queue" => r.room_queue = v["list"].as_array().cloned().unwrap_or_default(),
                "suggestions" => r.suggestions = v["list"].as_array().cloned().unwrap_or_default(),
                "upcoming" if r.role == Role::Guest => {
                    r.host_upcoming = v["list"].as_array().cloned().unwrap_or_default();
                    r.host_cur = v["cur"].as_u64().map(|c| c as usize).filter(|&c| c < r.host_upcoming.len());
                    r.host_at = if r.host_cur.is_some() { v["at"].as_u64().unwrap_or(0) as usize } else { 0 };
                    self.guest_show_upcoming();
                }
                "ctl" if r.role == Role::Host => {
                    // only from a member that is DJ now (the relay checks it too)
                    let by = v["by"].as_str().unwrap_or("");
                    let dj = r.members.as_array().is_some_and(|l| l.iter().any(|m| m["id"] == by && m["dj"] == true));
                    if dj {
                        self.run_ctl(&v);
                    }
                }
                "refused" => {
                    self.toast = Some(match v["why"].as_str().unwrap_or("") {
                        "sends off" => tr("A sala não está aceitando músicas"),
                        "queue full" => tr("A fila da sala está cheia"),
                        "suggestions full" => tr("A lista de sugestões está cheia"),
                        "too many pending" => tr("Você já tem muitas músicas esperando na sala"),
                        "not dj" => tr("Você não é mais DJ desta sala"),
                        w => trf("A sala recusou a música: {}", &[w]),
                    });
                }
                "suggest" if r.role == Role::Host => {
                    let Some(item) = ytune_core::together::entry_item(&v) else { return };
                    let from = v["from"].as_str().unwrap_or("").to_string();
                    let title = item["title"].as_str().unwrap_or("").to_string();
                    if v["auto"] == true {
                        // auto_play: straight to the end of the host's own queue
                        let _ = self.run_cmd("queue_add", &json!({ "x": item }));
                        self.toast = Some(trf("{} adicionou: {}", &[&from, &title]));
                        return;
                    }
                    if v["id"].is_null() {
                        // a v1 relay: the host keeps the list itself
                        let vid = item["videoId"].clone();
                        r.suggestions.retain(|s| s["vid"] != vid);
                        r.suggestions.push(json!({ "from": from, "vid": vid, "title": v["title"] }));
                        if r.suggestions.len() > MAX_SUGGESTIONS {
                            r.suggestions.remove(0);
                        }
                    }
                    self.toast = Some(trf("{} sugeriu: {}", &[&from, &title]));
                }
                _ => {}
            },
            TEv::Ended(why) => {
                let status = match why.as_str() {
                    "host left" => tr("O anfitrião encerrou a sessão de ouvir junto"),
                    "no such room" => tr("Sala não encontrada"),
                    "room is full" => tr("A sala está cheia"),
                    "room already has a host" => tr("Essa sala já tem um anfitrião"),
                    _ => trf("A sessão de ouvir junto terminou: {}", &[&why]),
                };
                self.toast = Some(status.clone());
                self.close_room(status);
            }
        }
    }

    /// The host of a room (either mode).
    fn hosting(&self) -> bool {
        self.room.as_ref().is_some_and(|r| r.role == Role::Host)
    }

    /// The host of a room in "requests" mode: its player plays the room queue.
    fn plays_room_queue(&self) -> bool {
        self.room.as_ref().is_some_and(|r| r.role == Role::Host && r.settings.plays_room_queue())
    }

    /// Host in "requests" mode: takes the head of the room queue (`queue_op pop`) and plays it.
    /// False when the queue is empty or the room is not connected.
    fn room_play_next(&mut self) -> bool {
        let Some(r) = self.room.as_mut().filter(|r| r.role == Role::Host && r.connected && r.settings.plays_room_queue()) else { return false };
        while !r.room_queue.is_empty() {
            let e = r.room_queue.remove(0);
            if let Some(l) = &r.link {
                l.send(&json!({ "t": "queue_op", "op": "pop", "id": e["id"] }));
            }
            let Some(x) = ytune_core::together::entry_item(&e) else { continue };
            log_ev(json!({ "together_play": x["videoId"], "from": e["from"] }));
            self.req_gen += 1;
            self.set_list(vec![x], 0, None);
            return self.play_at(0).is_ok();
        }
        false
    }

    /// Host in "requests" mode with nothing playing (nothing loaded, or the last song ended):
    /// the next room song starts as soon as one is sent.
    fn room_idle_start(&mut self) {
        if self.plays_room_queue() && (self.want.is_empty() || self.ended) && !self.ad {
            let _ = self.room_play_next();
        }
    }

    /// `together_send`: a song for the room. Host mode: a guest's send is a suggestion (or goes
    /// straight to the host's queue with auto_play), the host's goes to its own queue. Requests
    /// mode: it enters the room queue in arrival order.
    fn together_send(&mut self, a: &Value) -> Result<(), String> {
        let m = ytune_core::together::send_msg(a)?;
        let dj = self.is_dj();
        let Some(r) = self.room.as_ref() else { return Err(tr("Entre numa sala de ouvir junto para enviar músicas")) };
        let host = r.role == Role::Host;
        if dj && !r.settings.plays_room_queue() {
            // a DJ adds straight to the host's queue (the host runs it)
            self.send_ctl(ytune_core::together::ctl_msg("add", a)?)?;
            self.toast = Some(tr("Música adicionada à fila do anfitrião"));
            return Ok(());
        }
        if !r.settings.can_send(host || dj) {
            return Err(tr("A sala não está aceitando músicas"));
        }
        if host && !r.settings.plays_room_queue() {
            let mut x = ytune_core::together::entry_item(&m).ok_or("missing 'vid'")?;
            // who added it, for the room's view of the host's queue (v5)
            if let Some((by, from)) = self.my_sender() {
                ytune_core::together::stamp(&mut x, &by, &from);
            }
            self.run_cmd("queue_add", &json!({ "x": x }))?;
            self.toast = Some(tr("Música adicionada à sua fila"));
            return Ok(());
        }
        if !r.connected {
            return Err(tr("Sem conexão com a sala"));
        }
        if let Some(l) = &r.link {
            l.send(&m);
        }
        self.toast = Some(if r.settings.plays_room_queue() {
            tr("Música enviada para a fila da sala")
        } else if r.settings.auto_play {
            tr("Música enviada ao anfitrião")
        } else {
            tr("Sugestão enviada ao anfitrião")
        });
        Ok(())
    }

    /// Host: sends the playing state on real changes only (track, play/pause, a jump), and once
    /// on every (re)connection. Never on the clock alone: guests extrapolate.
    fn host_send_state(&mut self, force: bool) {
        let playing = self.playing && !self.ad && !self.hibernated && !self.ended;
        let (title, artist, cover) = now_meta(self.q.current().filter(|_| !self.want.is_empty()));
        let (want, t, dur) = (self.want.clone(), self.t, self.dur);
        let Some(r) = self.room.as_mut().filter(|r| r.role == Role::Host && r.connected) else { return };
        if want.len() != 11 {
            return;
        }
        let changed = match &r.sent {
            None => true,
            Some((vid, pos, was, at)) => {
                let expect = pos + if *was { at.elapsed().as_secs_f64() } else { 0.0 };
                *vid != want || *was != playing || (t - expect).abs() > ytune_core::together::DRIFT_SECS + 0.5
            }
        };
        if !(changed || force) {
            return;
        }
        let mut m = json!({ "t": "state", "vid": want, "pos": (t * 10.0).round() / 10.0, "playing": playing, "title": title, "artist": artist });
        let thumb = ytune_core::together::relay_thumb(&cover);
        if !thumb.is_empty() {
            m["thumb"] = json!(thumb);
        }
        if dur > 0.0 {
            m["dur"] = json!(dur);
        }
        if let Some(l) = &r.link {
            l.send(&m);
        }
        r.sent = Some((want, t, playing, Instant::now()));
    }

    /// Guest: one step towards the host (load its track, mirror play/pause, seek when more than
    /// 2 s off). Never during an ad: it catches up when the ad ends.
    fn guest_follow(&mut self) {
        use ytune_core::together::{follow, now_ms, Follow, Mine};
        let Some(r) = self.room.as_ref().filter(|r| r.role == Role::Guest) else { return };
        let Some(h) = r.host.clone() else { return };
        if r.calm_until.is_some_and(|c| Instant::now() < c) {
            return;
        }
        let est = h.estimate(now_ms() + r.offset.unwrap_or(0));
        // the host's track has (by estimate) ended and no newer state came: its next track is on the
        // way, or the host dropped. Seeking to the end would only replay the end over and over
        if h.dur > 0.0 && est >= h.dur - 1.5 {
            return;
        }
        let me = Mine { want: self.want.clone(), t: self.t, playing: self.playing && !self.hibernated, ad: self.ad };
        let (step, calm) = match follow(&me, &h, est) {
            Follow::Stay => return,
            Follow::Load(vid, at) => {
                let x = json!({ "videoId": vid, "title": h.title, "artist": h.artist, "thumb": h.thumb, "duration": fmt_dur(h.dur) });
                let (items, i) = Self::guest_items(&r.host_upcoming, r.host_cur, x, &vid);
                self.req_gen += 1;
                // the host's order as is (never the guest's own shuffle)
                self.unshuffled = None;
                self.q.set(items, i);
                self.cont = None;
                self.loading_more = false;
                let _ = self.play_at_from(i, at);
                if !h.playing {
                    self.bridge("{op:'pauseVideo'}");
                }
                ("load", 4000)
            }
            Follow::Seek(t) => {
                self.t = t;
                self.bridge(&format!("{{op:'seek',t:{}}}", t.floor()));
                ("seek", 2000)
            }
            Follow::Play => {
                let _ = self.set_playing(true);
                ("play", 1500)
            }
            Follow::Pause => {
                let _ = self.set_playing(false);
                ("pause", 1500)
            }
        };
        log_ev(json!({ "together_follow": step, "est": est.floor() }));
        if let Some(r) = self.room.as_mut() {
            r.calm_until = Some(Instant::now() + Duration::from_millis(calm));
        }
    }
}

/// Listen together v3: the host's upcoming list, the temporary DJ and the host's pick.
impl QueueSession {
    /// A guest the host made DJ for this session.
    fn is_dj(&self) -> bool {
        self.room.as_ref().is_some_and(|r| r.role == Role::Guest && ytune_core::together::my_role("guest", &r.me, &r.members) == "dj")
    }

    /// Sends a DJ's `ctl` to the relay (which forwards it to the host).
    fn send_ctl(&mut self, m: Value) -> Result<(), String> {
        let Some(r) = self.room.as_ref() else { return Err(tr("Sem conexão com a sala")) };
        if !r.connected {
            return Err(tr("Sem conexão com a sala"));
        }
        if let Some(l) = &r.link {
            l.send(&m);
        }
        Ok(())
    }

    /// A DJ's blocked playback / queue command as a `ctl` for the host; None when it stays blocked.
    fn dj_forward(&mut self, cmd: &str, a: &Value) -> Option<Result<(), String>> {
        use ytune_core::together::ctl_msg;
        if !self.is_dj() {
            return None;
        }
        let host_playing = self.room.as_ref().and_then(|r| r.host.as_ref()).is_some_and(|h| h.playing);
        let m = match cmd {
            "next" => ctl_msg("next", a),
            "prev" | "back" => ctl_msg("prev", a),
            "play" | "pause" => ctl_msg(cmd, a),
            // v6 relay (an older one drops it)
            "seek" => ctl_msg("seek", a),
            "toggle" => ctl_msg(if host_playing { "pause" } else { "play" }, a),
            // a row of the host's queue window (the guest's queue mirrors it)
            "play_index" => {
                let i = a["i"].as_u64().unwrap_or(u64::MAX) as usize;
                let Some(x) = self.q.items.get(i) else { return Some(Err("no such track".into())) };
                let args = json!({ "vid": video_id(x) });
                return Some(self.together_jump(&args));
            }
            "queue_add" | "queue_next" => {
                let Some(args) = ytune_core::together::send_args(&a["x"]) else { return Some(Err("missing 'x'".into())) };
                // in "requests" mode a DJ's song goes straight to the room queue
                if self.room.as_ref().is_some_and(|r| r.settings.plays_room_queue()) {
                    return Some(self.together_send(&args));
                }
                ctl_msg("add", &args)
            }
            _ => return None,
        };
        Some(m.and_then(|m| self.send_ctl(m)))
    }

    /// This member's `(id, name)` in the room (its name from the members list).
    fn my_sender(&self) -> Option<(String, String)> {
        let r = self.room.as_ref().filter(|r| !r.me.is_empty())?;
        let name = r.members.as_array().and_then(|l| l.iter().find(|m| m["id"] == r.me.as_str())).and_then(|m| m["name"].as_str()).unwrap_or("");
        Some((r.me.clone(), name.to_string()))
    }

    /// Host: runs a DJ's `ctl` as if its own front end asked (the host stays the source of truth).
    fn run_ctl(&mut self, v: &Value) {
        let from = v["from"].as_str().unwrap_or("").to_string();
        let r = match v["op"].as_str().unwrap_or("") {
            op @ ("next" | "prev" | "play" | "pause") => self.run_cmd(op, &json!({})).map(|_| ()),
            "add" => {
                let Some(mut x) = ytune_core::together::entry_item(v) else { return };
                ytune_core::together::stamp(&mut x, v["by"].as_str().unwrap_or(""), &from);
                let title = x["title"].as_str().unwrap_or("").to_string();
                let r = if self.plays_room_queue() {
                    ytune_core::together::send_args(&x).ok_or_else(|| "missing 'vid'".to_string()).and_then(|a| self.together_send(&a))
                } else {
                    // a DJ's "play next" (v6 relay)
                    self.run_cmd(if v["next"] == true { "queue_next" } else { "queue_add" }, &json!({ "x": x })).map(|_| ())
                };
                if r.is_ok() {
                    self.toast = Some(trf("{} adicionou: {}", &[&from, &title]));
                }
                r
            }
            "queue_op" => self.run_cmd("together_queue_op", &json!({ "op": v["qop"], "id": v["id"], "to": v["to"] })).map(|_| ()),
            "jump" => self.host_jump(v),
            // v6: a DJ moves the host's track
            "seek" => match v["pos"].as_f64().filter(|p| p.is_finite() && *p >= 0.0) {
                Some(p) => self.run_cmd("seek", &json!({ "t": p })).map(|_| ()),
                None => return,
            },
            _ => return,
        };
        log_ev(json!({ "together_ctl": v["op"], "ok": r.is_ok() }));
    }

    /// The host's upcoming entries as queue items, after `vid` when it is among them (after the
    /// window's current track `cur` when that is `vid`).
    fn upcoming_items(up: &[Value], cur: Option<usize>, vid: &str) -> Vec<Value> {
        let from = match cur.filter(|&c| up.get(c).is_some_and(|e| e["vid"] == vid)) {
            Some(c) => c + 1,
            None => up.iter().position(|e| e["vid"] == vid).map(|p| p + 1).unwrap_or(0),
        };
        up[from..].iter().filter_map(ytune_core::together::entry_item).collect()
    }

    /// Guest: its queue as the host's (v4 window: the played tracks, `x` the current one, the next
    /// ones; else `x` and the host's next tracks) and the index of `x` in it.
    fn guest_items(up: &[Value], cur: Option<usize>, x: Value, vid: &str) -> (Vec<Value>, usize) {
        if let Some(c) = cur.filter(|&c| up.get(c).is_some_and(|e| e["vid"] == vid)) {
            let mut items: Vec<Value> = up[..c].iter().filter_map(ytune_core::together::entry_item).collect();
            let i = items.len();
            items.push(x);
            items.extend(up[c + 1..].iter().filter_map(ytune_core::together::entry_item));
            return (items, i);
        }
        let mut items = vec![x];
        items.extend(Self::upcoming_items(up, cur, vid));
        (items, 0)
    }

    /// Guest: its queue shows the host's queue window (read-only; a DJ's click plays a track).
    fn guest_show_upcoming(&mut self) {
        let Some(r) = self.room.as_ref().filter(|r| r.role == Role::Guest) else { return };
        let Some(cur) = self.q.current().cloned() else { return };
        let vid = video_id(&cur).to_string();
        if vid.is_empty() || vid != self.want {
            return;
        }
        let (items, i) = Self::guest_items(&r.host_upcoming, r.host_cur, cur, &vid);
        let gen = self.q.gen;
        self.q.set(items, i);
        // same list, filled in: front ends keep their place
        self.q.gen = gen;
        self.q.touch();
    }

    /// Host: shares its queue window when it changed (a track added, moved or removed, a radio
    /// continuation, the current track advancing) and settled for `UPCOMING_DEBOUNCE`. A v4 relay
    /// gets the window (played tracks, the current one `cur`, the next ones; `at` = the host queue
    /// index of its first item), a v3 relay only the next tracks. In "requests" mode the room queue
    /// is what comes next: the list is empty.
    fn host_send_upcoming(&mut self) {
        use ytune_core::together::{upcoming_list, upcoming_window, RELAY_V_JUMP};
        let v4 = self.room.as_ref().is_some_and(|r| r.relay_v >= RELAY_V_JUMP);
        let msg = if self.plays_room_queue() {
            json!({ "t": "upcoming", "list": [] })
        } else if v4 {
            let (list, cur, at) = upcoming_window(&self.q.items, self.q.idx);
            match cur {
                Some(c) => json!({ "t": "upcoming", "list": list, "cur": c, "at": at }),
                None => json!({ "t": "upcoming", "list": list }),
            }
        } else {
            json!({ "t": "upcoming", "list": upcoming_list(&self.q.items, self.q.idx) })
        };
        // an older relay closes the socket on a message over 2 KB: only a v3 relay gets the list
        let Some(r) = self.room.as_mut().filter(|r| r.role == Role::Host && r.connected && r.relay_v >= 3) else { return };
        if r.up_sent.as_ref() == Some(&msg) {
            r.up_changed = None;
            return;
        }
        let since = *r.up_changed.get_or_insert_with(Instant::now);
        if since.elapsed() < UPCOMING_DEBOUNCE {
            return;
        }
        if let Some(l) = &r.link {
            l.send(&msg);
        }
        r.up_sent = Some(msg);
        r.up_changed = None;
    }

    /// Whether this account liked `vid`: a like / unlike made this run, the playing track's
    /// rating, the rating InnerTube gave a queue item, else the "Liked music" pages read.
    fn liked(&self, vid: &str) -> bool {
        if let Some(l) = self.rated.get(vid) {
            return *l;
        }
        if vid == self.want && !self.want.is_empty() && self.rating != "none" {
            return self.rating == "like";
        }
        if let Some(rt) = self.q.items.iter().find(|x| x["videoId"] == vid).and_then(|x| x["rating"].as_str()) {
            if rt == "like" {
                return true;
            }
        }
        self.liked_music.contains(vid)
    }

    /// The room's shared lists (v5): the host's window (the guest's copy of it) and the room queue.
    fn room_list_vids(&self) -> Vec<String> {
        let Some(r) = self.room.as_ref() else { return vec![] };
        let win: Vec<Value> = if r.role == Role::Host { ytune_core::together::upcoming_window(&self.q.items, self.q.idx).0 } else { r.host_upcoming.clone() };
        let vids: Vec<&str> = win.iter().map(|x| x["vid"].as_str().or(x["videoId"].as_str()).unwrap_or("")).chain(r.room_queue.iter().map(|e| e["vid"].as_str().unwrap_or(""))).collect();
        ytune_core::together::room_vids(vids)
    }

    /// v5 relays: tells the room which of its listed songs this account liked (none when the
    /// setting is off) and the account photo; sent when it changes, settled for `LIKES_DEBOUNCE`.
    /// "Liked music" is read again every `LIKED_REFRESH` while in such a room.
    fn room_send_likes(&mut self) {
        use ytune_core::together::{likes_msg, my_room_likes, RELAY_V_LIKES};
        if !self.room.as_ref().is_some_and(|r| r.connected && r.relay_v >= RELAY_V_LIKES) {
            return;
        }
        let share = self.cfg.room_likes && self.logged != Some(false);
        if share && !self.liked_loading && self.liked_at.is_none_or(|t| t.elapsed() >= LIKED_REFRESH) {
            self.liked_loading = true;
            self.fetch(Fetch::Liked { cont: None, page: 0 });
        }
        let mine = if share { my_room_likes(&self.room_list_vids(), |v| self.liked(v)) } else { vec![] };
        let photo = if self.logged == Some(false) { String::new() } else { self.account_photo.clone() };
        let msg = likes_msg(&mine, &photo);
        let Some(r) = self.room.as_mut() else { return };
        if r.likes_sent.as_ref() == Some(&msg) {
            r.likes_changed = None;
            return;
        }
        // the first one goes at once; changes wait for the lists to settle
        let since = *r.likes_changed.get_or_insert_with(Instant::now);
        if r.likes_sent.is_some() && since.elapsed() < LIKES_DEBOUNCE {
            return;
        }
        if let Some(l) = &r.link {
            l.send(&msg);
        }
        r.likes_sent = Some(msg);
        r.likes_changed = None;
    }

    /// `together_jump {vid, id?}` (v4): play a listed track now. The host runs it; a DJ asks the
    /// host through the relay (a v4 relay only); a plain guest cannot.
    fn together_jump(&mut self, a: &Value) -> Result<(), String> {
        let args = ytune_core::together::jump_msg(a, "")?;
        if self.is_dj() {
            if !self.room.as_ref().is_some_and(|r| r.relay_v >= ytune_core::together::RELAY_V_JUMP) {
                return Err(tr("O servidor da sala ainda não aceita isso"));
            }
            return self.send_ctl(ytune_core::together::jump_msg(&args, "ctl")?);
        }
        if !self.room.as_ref().is_some_and(|r| r.role == Role::Host) {
            return Err(tr("Só o anfitrião ou um DJ escolhe o que toca"));
        }
        self.host_jump(&args)
    }

    /// Host: plays `{vid, id?}` now. "requests" mode: that room queue entry (by `id`, else the
    /// first with `vid`), taken out of the room queue. "host" mode: that track of its own queue,
    /// the first one after the current track, else anywhere.
    fn host_jump(&mut self, v: &Value) -> Result<(), String> {
        let vid = v["vid"].as_str().unwrap_or("");
        if self.plays_room_queue() {
            let Some(r) = self.room.as_mut() else { return Err("no room".into()) };
            if !r.connected {
                return Err(tr("Sem conexão com a sala"));
            }
            let i = match v["id"].as_str().filter(|i| !i.is_empty()) {
                Some(id) => r.room_queue.iter().position(|e| e["id"] == id),
                None => r.room_queue.iter().position(|e| e["vid"] == vid),
            };
            let Some(i) = i else { return Err("no such entry".into()) };
            let e = r.room_queue.remove(i);
            if let Some(l) = &r.link {
                l.send(&json!({ "t": "queue_op", "op": "remove", "id": e["id"] }));
            }
            let Some(x) = ytune_core::together::entry_item(&e) else { return Err("missing 'vid'".into()) };
            log_ev(json!({ "together_play": x["videoId"], "from": e["from"] }));
            self.req_gen += 1;
            self.set_list(vec![x], 0, None);
            return self.play_at(0);
        }
        let after = self.q.idx.map(|i| i + 1).unwrap_or(0);
        let hit = |i: &usize| video_id(&self.q.items[*i]) == vid;
        let i = (after..self.q.items.len()).find(hit).or_else(|| (0..self.q.items.len()).find(hit));
        let Some(i) = i else { return Err("no such track".into()) };
        self.play_at(i)
    }

    /// One picked song (`together_host_pick` "next" / "queue"): the room queue in "requests" mode;
    /// in "host" mode the host's own queue (stamped), or for a DJ a `ctl add` (`next`: play next).
    fn pick_song(&mut self, x: &Value, next: bool) -> Result<(), String> {
        let Some(mut args) = ytune_core::together::send_args(x) else { return Err("missing 'vid'".into()) };
        let requests = self.room.as_ref().is_some_and(|r| r.settings.plays_room_queue());
        if requests {
            return self.together_send(&args);
        }
        if self.hosting() {
            let mut x = x.clone();
            if let Some((by, from)) = self.my_sender() {
                ytune_core::together::stamp(&mut x, &by, &from);
            }
            return self.run_cmd(if next { "queue_next" } else { "queue_add" }, &json!({ "x": x })).map(|_| ());
        }
        if !self.is_dj() {
            return Err(tr("Só o anfitrião ou um DJ escolhe o que toca"));
        }
        if next {
            args["next"] = true.into();
        }
        self.send_ctl(ytune_core::together::ctl_msg("add", &args)?)
    }

    /// A DJ's "play now": the song goes in (the host's queue, or the room queue) and the host
    /// jumps to it (a DJ cannot load a list on the host: its tracks are added, the first plays).
    fn dj_play_now(&mut self, x: &Value) -> Result<(), String> {
        let vid = video_id(x).to_string();
        self.pick_song(x, false)?;
        self.together_jump(&json!({ "vid": vid }))
    }

    /// A picked list's tracks (at most `ROOM_PICK_MAX`), `how` the pick: "next" keeps the list's
    /// order right after the current track (the host's own queue; a DJ's go at the end), "now"
    /// (a DJ) adds them and jumps to the first.
    fn pick_items(&mut self, items: &[Value], how: &str) {
        let items: Vec<Value> = items.iter().filter(|x| ytune_core::together::send_args(x).is_some()).take(ROOM_PICK_MAX).cloned().collect();
        let requests = self.room.as_ref().is_some_and(|r| r.settings.plays_room_queue());
        let next = how == "next" && self.hosting() && !requests;
        let mut n = 0;
        let mut err = None;
        let order: Vec<&Value> = if next { items.iter().rev().collect() } else { items.iter().collect() };
        for x in order {
            match self.pick_song(x, next) {
                Ok(()) => n += 1,
                Err(e) => err = Some(e),
            }
        }
        if how == "now" && n > 0 {
            if let Some(first) = items.first() {
                if let Err(e) = self.together_jump(&json!({ "vid": video_id(first) })) {
                    err = Some(e);
                }
            }
        }
        let ns = n.to_string();
        self.toast = Some(match (n, err) {
            (0, Some(e)) => e,
            (0, None) => tr("Nada para tocar aqui"),
            _ if requests => trf("{} músicas enviadas para a fila da sala", &[&ns]),
            _ if self.hosting() => trf("{} músicas adicionadas à fila", &[&ns]),
            _ => trf("{} músicas enviadas ao anfitrião", &[&ns]),
        });
    }

    /// `together_host_pick {x, how, cmd?, args?}`: what the host or a DJ clicked in a room.
    /// "now" plays it at once (the host replays `cmd` / `args`, the click's own command, when
    /// given; a DJ adds it and asks the host to jump to it), "next" plays it after the current
    /// track ("host" mode; the room queue keeps arrival order), "queue" adds the song (or the
    /// list's tracks) to the queue: the room queue in "requests" mode, else the host's.
    fn host_pick(&mut self, a: &Value) -> Result<(), String> {
        let dj = self.is_dj();
        if !self.hosting() && !dj {
            return Err(tr("Só o anfitrião ou um DJ escolhe o que toca"));
        }
        let x = Self::list_arg(a, "x")?;
        let song = ytune_core::together::send_args(&x).is_some();
        let how = a["how"].as_str().unwrap_or("");
        if !matches!(how, "now" | "next" | "queue") {
            return Err("'how' must be \"now\", \"next\" or \"queue\"".into());
        }
        let requests = self.room.as_ref().is_some_and(|r| r.settings.plays_room_queue());
        if how == "now" && !dj {
            self.pick_now = true;
            // "requests" mode plays just the picked song (the room queue goes on after it)
            let orig = a["cmd"].as_str().filter(|c| matches!(*c, "play_tracks" | "play_list" | "radio")).filter(|_| a["args"].is_object() && !requests);
            let r = match orig {
                Some(c) => self.run_cmd(c, &a["args"]),
                None if song => self.run_cmd("play_tracks", &json!({ "tracks": [x] })),
                None => self.run_cmd("play_list", &json!({ "x": x })),
            };
            self.pick_now = false;
            return r.map(|_| ());
        }
        if requests && !self.room.as_ref().is_some_and(|r| r.connected) {
            return Err(tr("Sem conexão com a sala"));
        }
        if song {
            return if how == "now" { self.dj_play_now(&x) } else { self.pick_song(&x, how == "next") };
        }
        self.toast = Some(trf("Abrindo {}…", &[x["title"].as_str().unwrap_or("")]));
        self.fetch(Fetch::PickList { x, how: how.to_string() });
        Ok(())
    }
}

impl QueueSession {
    fn handing_over(&mut self) {
        self.save_handover();
        self.out.push(("restarting".into(), json!({ "handover": self.opts.handover.is_some() })));
    }
}

impl Session for QueueSession {
    type Msg = QMsg;

    fn handle(&mut self, cmd: &str, a: &Value) -> (Result<Value, String>, bool) {
        match cmd {
            "hello" => (Ok(proto::hello_caps(Self::caps())), false),
            // `restart` (and `shutdown {save: true}`, an updater / installer replacing the service):
            // the playback state goes to the next service, the clients are told to wait for it
            "restart" => {
                self.handing_over();
                (Ok(Value::Null), true)
            }
            "shutdown" => {
                if a["save"] == true {
                    self.handing_over();
                }
                (Ok(Value::Null), true)
            }
            // the host's own additions while in a room carry who added them (v5)
            "queue_add" | "queue_next" if self.room.as_ref().is_some_and(|r| r.role == Role::Host) => {
                let mut a = a.clone();
                if let Some((by, from)) = self.my_sender() {
                    ytune_core::together::stamp(&mut a["x"], &by, &from);
                }
                let r = self.run_cmd(cmd, &a);
                self.remember();
                (r, false)
            }
            _ => {
                let r = self.run_cmd(cmd, a);
                self.remember();
                (r, false)
            }
        }
    }

    fn handle_deferred(&mut self, cmd: &str, a: &Value, reply: crate::server::Reply) -> Option<crate::server::Reply> {
        match self.save_request(cmd, a) {
            Err(e) => {
                reply(Err(e));
                None
            }
            Ok(None) => Some(reply),
            Ok(Some(Ok(v))) => {
                reply(Ok(v));
                None
            }
            Ok(Some(Err(f))) => {
                self.reply_seq += 1;
                let req = self.reply_seq;
                let f = match f {
                    Fetch::SaveOptions { songs, .. } => Fetch::SaveOptions { req, songs },
                    Fetch::Save { ids, target, add_duplicates, .. } => Fetch::Save { req, ids, target, add_duplicates },
                    o => o,
                };
                self.replies.insert(req, reply);
                self.fetch(f);
                None
            }
        }
    }

    fn message(&mut self, m: QMsg) {
        match m {
            QMsg::Player(v) if self.parked.is_some() => self.on_parked_player(v),
            QMsg::Player(v) => self.on_player(v),
            QMsg::Local(v) => self.on_local(v),
            QMsg::Integration(e) => self.on_integration(e),
            QMsg::Fetched(f, r) => self.on_fetched(f, r),
            QMsg::Together(gen, e) => self.on_together(gen, e),
        }
        self.remember();
    }

    fn tick(&mut self) {
        // an open sign-in window needs the player (it lives next to it)
        let active = (self.playing && !self.want.is_empty()) || self.ad || self.login_open;
        let hib = policy::hibernate_after(self.cfg.idle_minutes);
        for a in self.idle.step(active, Instant::now(), hib) {
            match a {
                IdleAction::ClearPresence => self.presence_off = true,
                IdleAction::Hibernate => {
                    if self.player.is_some() || self.local.is_some() {
                        ytune_core::log::log("service", json!({ "hibernate": true }));
                        ytune_core::diag::ev!("svc-player", { "what": "hibernate", "logged": self.logged, "cookies_age_s": self.cookies_at.map(|t| t.elapsed().as_secs()), "idle_minutes": self.cfg.idle_minutes });
                        self.player = None;
                        self.local = None;
                        self.web_unloaded();
                        self.ready = false;
                        self.hibernated = true;
                    }
                }
            }
        }
        if active {
            self.presence_off = false;
        }
        #[cfg(feature = "diag")]
        if ytune_core::diag::on() && ytune_core::diag::every!(600_000) {
            let (logged_shown, _) = self.login_status();
            ytune_core::log::log("diag-heartbeat", json!({
                "logged": self.logged, "logged_shown": logged_shown, "account_present": !self.account.is_empty(),
                "known_account": self.known_account.as_ref().map(|k| k.0), "cookies_age_s": self.cookies_at.map(|t| t.elapsed().as_secs()),
                "jar_n": self.api.cookies.lock().unwrap().len(), "jar_gen": ytune_core::innertube::diag_jar_gen(),
                "hibernated": self.hibernated, "player": self.player.is_some(), "ready": self.ready, "playing": self.playing,
                "liked_music": self.liked_music.len(), "queue": self.q.items.len(), "login_open": self.login_open,
                "masked": ytune_core::diag::redact::HITS.load(std::sync::atomic::Ordering::Relaxed),
            }));
        }
        self.room_idle_start();
        self.host_send_state(false);
        self.host_send_upcoming();
        self.room_send_likes();
        self.guest_follow();
        // a package upgrade replaced the binary under a running service (Linux .deb): stop while
        // nothing plays, handing the state over, so the next start runs the new version
        if !active && self.player.is_none() && self.stale_check.elapsed() >= STALE_CHECK_EVERY {
            self.stale_check = Instant::now();
            if crate::exe_replaced() {
                ytune_core::log::log("service", json!({ "binary_replaced": true }));
                self.handing_over();
                self.quit_now = true;
            }
        }
    }

    fn wants_quit(&mut self) -> bool {
        self.quit_now
    }

    fn sync(&mut self) {
        if self.integ.is_none() {
            return;
        }
        self.badge_for_cover();
        let p = if self.presence_off { None } else { self.presence_now() };
        let same = match (&p, &self.presence) {
            (Some(p), Some(o)) => {
                o.video_id == p.video_id && o.title == p.title && o.thumb == p.thumb && o.playing == p.playing && o.liked == p.liked && o.badge == p.badge
                    && (o.d - p.d).abs() < 1.5 && (!p.playing || (o.start - p.start).abs() <= 2)
            }
            (None, None) => true,
            _ => false,
        };
        let i = self.integ.as_mut().unwrap();
        if !same {
            if let Some(p) = &p {
                i.presence(p.clone());
            } else {
                i.presence(Presence::default());
            }
            self.presence = p;
        }
        let info = self.q.current().filter(|_| !self.want.is_empty()).map(|x| ytune_media::MediaInfo {
            track_id: self.want.clone(),
            title: x["title"].as_str().unwrap_or("").to_string(),
            artist: song_sub(x),
            album: x["album"]["name"].as_str().or(x["album"].as_str()).map(String::from),
            // a local song's cover is inside its file
            cover_url: if self.parked.is_some() { String::new() } else { art_thumb(x) },
            duration: self.dur,
            playing: self.playing && !self.ad,
            position: self.t,
        });
        if let Some(i) = self.integ.as_mut() {
            i.media_sync(info.as_ref());
        }
    }

    fn parts(&self) -> proto::Parts {
        let player = match (&self.player, self.ready) {
            _ if self.hibernated => "hibernating",
            // local songs: theirs is the player that counts (the web one is closed meanwhile)
            _ if self.parked.is_some() && self.local.is_some() => "ready",
            (None, _) => "off",
            (Some(_), false) => "starting",
            (Some(_), true) => "ready",
        };
        let (title, artist, cover) = now_meta(self.q.current().filter(|_| !self.want.is_empty()));
        let (logged, account) = self.login_status();
        proto::Parts {
            now: json!({ "want": self.want, "idx": self.q.idx, "title": title, "artist": artist, "cover": cover, "rating": self.rating,
                "ad": self.ad, "can_skip": self.can_skip, "ad_cd": self.ad_cd, "ad_pos": [self.ad_pos[0].round(), self.ad_pos[1].round()],
                "volume": self.volume.max(0), "muted": self.muted, "ai": self.cfg.ai_scan && self.ai.get(&self.want) == Some(&true), "ai_ids": self.ai_ids() }),
            time: json!({ "t": self.t, "dur": self.dur, "playing": self.playing }),
            queue: self.queue_part(),
            session: json!({ "player": player, "reason": "", "host": "queue", "ended": self.ended, "idle_minutes": self.cfg.idle_minutes,
                "login_open": self.login_open, "logged": logged, "logged_live": self.logged, "account": account, "scrobble": self.scrobble_status,
                "restored": self.restored, "together": self.together_part() }),
        }
    }

    fn take_toast(&mut self) -> Option<String> {
        self.toast.take()
    }

    fn ui_connected(&mut self, on: bool) {
        // a front end arrived: send it the scrobble status (the first one went out before it)
        if on && !self.ui_seen {
            if let Some(i) = self.integ.as_mut() {
                i.scrobble(ScrobbleOp::Refresh);
            }
        }
        self.ui_seen = on;
    }

    fn take_events(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.out)
    }

    fn shutdown(&mut self) {
        // closes the room (guests of a host get `closed`)
        self.room = None;
        self.player = None;
        self.local = None;
        if let Some(i) = self.integ.as_mut() {
            i.presence(Presence::default());
        }
    }

    fn caps() -> &'static [&'static str] {
        proto::CAPS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Value {
        json!({ "videoId": id, "title": format!("Song {id}"), "artist": "Artist", "duration": "3:00" })
    }

    fn session() -> (QueueSession, std::sync::mpsc::Receiver<QMsg>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (QueueSession::new(tx, QueueOpts { fake: true, bare: true, offline: true, handover: None, account_file: None }), rx)
    }

    /// Feeds what the fake player said back into the session until `until` holds.
    fn pump(s: &mut QueueSession, rx: &std::sync::mpsc::Receiver<QMsg>, until: &dyn Fn(&QueueSession) -> bool) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            if let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
                s.message(m);
            }
            s.tick();
            if until(s) {
                return true;
            }
        }
        false
    }

    /// The track ends by itself.
    fn ends(s: &mut QueueSession) {
        s.started = None;
        let id = s.want.clone();
        s.on_player(json!({ "ev": "yt-state", "p": { "s": 0, "id": id } }));
    }

    #[test]
    fn skips_ai_tracks_the_queue_moves_to() {
        let (mut s, _rx) = session();
        s.cfg.ai_scan = true;
        s.cfg.skip_ai = true;
        let ids = ["a0000000000", "b0000000000", "c0000000000", "d0000000000"];
        s.handle("play_tracks", &json!({ "tracks": ids.iter().map(|i| song(i)).collect::<Vec<_>>(), "i": 0 })).0.unwrap();
        // b is known to be AI before it comes up: passed over without loading
        s.on_fetched(Fetch::Ai { vid: ids[1].into() }, Ok(json!(true)));
        assert_eq!(s.parts().now["ai"], false);
        assert_eq!(s.parts().now["ai_ids"], json!([ids[1]]));
        ends(&mut s);
        assert_eq!(s.parts().now["want"], ids[2]);
        assert_eq!(s.take_toast().as_deref(), Some("Pulada: música feita com IA"));
        // c turns out to be AI once it loaded by itself: on to d
        s.on_fetched(Fetch::Ai { vid: ids[2].into() }, Ok(json!(true)));
        assert_eq!(s.parts().now["want"], ids[3]);
        // a picked AI track plays
        s.handle("play_index", &json!({ "i": 1 })).0.unwrap();
        assert_eq!(s.parts().now["want"], ids[1]);
        assert_eq!(s.parts().now["ai"], true);
        s.on_fetched(Fetch::Ai { vid: ids[1].into() }, Ok(json!(true)));
        assert_eq!(s.parts().now["want"], ids[1], "picked, not skipped");
    }

    #[test]
    fn ai_skip_off_or_all_ai_never_loops() {
        let (mut s, _rx) = session();
        s.cfg.ai_scan = true;
        let ids = ["a0000000000", "b0000000000"];
        s.handle("play_tracks", &json!({ "tracks": ids.iter().map(|i| song(i)).collect::<Vec<_>>(), "i": 0 })).0.unwrap();
        s.on_fetched(Fetch::Ai { vid: ids[1].into() }, Ok(json!(true)));
        ends(&mut s);
        assert_eq!(s.parts().now["want"], ids[1], "setting off: plays, only badged");
        assert_eq!(s.parts().now["ai"], true);
        // everything AI with repeat all: bounded, then one plays anyway
        s.cfg.skip_ai = true;
        s.handle("repeat", &json!({ "r": 1 })).0.unwrap();
        s.on_fetched(Fetch::Ai { vid: ids[0].into() }, Ok(json!(true)));
        ends(&mut s);
        assert!(s.ai_skips <= AI_SKIP_MAX);
        assert!(!s.parts().now["want"].as_str().unwrap().is_empty());
        let mut toasts = 0;
        while s.take_toast().is_some() {
            toasts += 1;
        }
        assert!(toasts <= 1, "one toast slot");
        assert!(s.ai_toasts <= AI_TOASTS);
    }

    #[test]
    fn skip_ai_config_key() {
        let mut c = QueueCfg::default();
        assert!(!c.skip_ai, "off by default");
        c.apply(&json!({ "skip_ai": true })).unwrap();
        assert!(c.skip_ai);
        assert_eq!(c.to_json()["skip_ai"], true);
        assert!(c.apply(&json!({ "skip_ai": 1 })).is_err());
        assert!(!c.ai_scan, "alpha scan off by default");
        c.apply(&json!({ "ai_scan": true })).unwrap();
        assert!(c.ai_scan);
        assert_eq!(c.to_json()["ai_scan"], true);
        let mut back = QueueCfg::default();
        back.apply(&c.to_json()).unwrap();
        assert_eq!(back, c, "round trip");
        assert!(c.apply(&json!({ "ai_scan": "yes" })).is_err());
    }

    #[test]
    fn ai_scan_off_asks_nothing_and_skips_nothing() {
        let (mut s, rx) = session();
        s.cfg.skip_ai = true;
        let ids = ["a0000000000", "b0000000000", "c0000000000"];
        let tracks: Vec<Value> = ids.iter().map(|i| { let mut x = song(i); x["ai"] = json!(true); x }).collect();
        s.handle("play_tracks", &json!({ "tracks": tracks, "i": 0 })).0.unwrap();
        assert!(s.ai_pending.is_empty(), "no request queued");
        // a late answer (or a stray one) changes nothing
        s.on_fetched(Fetch::Ai { vid: ids[1].into() }, Ok(json!(true)));
        assert_eq!(s.parts().now["ai_ids"], json!([]));
        ends(&mut s);
        assert_eq!(s.parts().now["want"], ids[1], "not skipped while the scan is off");
        assert_eq!(s.parts().now["ai"], false);
        let asked = rx.try_iter().filter(|m| matches!(m, QMsg::Fetched(Fetch::Ai { .. }, _))).count();
        assert_eq!(asked, 0, "no ai_made fetch issued");
        // on: checks; off again: forgets
        s.handle("config", &json!({ "ai_scan": true })).0.unwrap();
        assert!(s.ai_pending.contains(ids[1]));
        s.on_fetched(Fetch::Ai { vid: ids[1].into() }, Ok(json!(true)));
        assert_eq!(s.parts().now["ai"], true);
        s.handle("config", &json!({ "ai_scan": false })).0.unwrap();
        assert!(s.ai.is_empty());
        assert_eq!(s.parts().now["ai_ids"], json!([]));
    }

    #[test]
    fn the_queue_part_is_built_again_only_when_the_queue_changed() {
        let (mut s, _rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 0 })).0.unwrap();
        let a = s.parts().queue;
        assert!(std::sync::Arc::ptr_eq(&a, &s.parts().queue), "unchanged: the same part, no copy");
        s.handle("play_index", &json!({ "i": 1 })).0.unwrap();
        let b = s.parts().queue;
        assert!(!std::sync::Arc::ptr_eq(&a, &b) && b["idx"] == 1);
        s.handle("repeat", &json!({ "r": 1 })).0.unwrap();
        let c = s.parts().queue;
        assert!(!std::sync::Arc::ptr_eq(&b, &c) && c["repeat"] == 1);
        s.handle("shuffle", &json!({ "on": true })).0.unwrap();
        assert!(!std::sync::Arc::ptr_eq(&c, &s.parts().queue));
        let d = s.parts().queue;
        s.handle("queue_add", &json!({ "x": song("c0000000000") })).0.unwrap();
        assert_eq!(s.parts().queue["items"].as_array().unwrap().len(), 3);
        assert!(!std::sync::Arc::ptr_eq(&d, &s.parts().queue));
    }

    #[test]
    fn owns_the_queue_and_advances() {
        let (mut s, rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 0 })).0.unwrap();
        assert_eq!(s.parts().now["want"], "a0000000000");
        assert!(pump(&mut s, &rx, &|s| s.playing));
        // the track ends by itself: the service moves on, no front end involved
        s.started = None;
        s.on_player(json!({ "ev": "yt-state", "p": { "s": 0, "id": "a0000000000" } }));
        assert_eq!(s.parts().now["want"], "b0000000000");
        assert_eq!(s.parts().queue["idx"], 1);
        // the last one ends with repeat off: the queue reports it ran out
        s.started = None;
        s.on_player(json!({ "ev": "yt-state", "p": { "s": 0, "id": "b0000000000" } }));
        assert_eq!(s.parts().session["ended"], true);
        // a front end edit keeps the playing track
        s.handle("queue_set", &json!({ "tracks": [song("c0000000000"), song("b0000000000")], "idx": 1 })).0.unwrap();
        assert_eq!(s.parts().queue["idx"], 1);
        s.handle("queue_move", &json!({ "from": 1, "to": 0 })).0.unwrap();
        assert_eq!(s.parts().queue["idx"], 0);
        assert!(s.handle("queue_remove", &json!({ "i": 0 })).0.is_err(), "never the playing one");
        s.handle("repeat", &json!({ "r": 2 })).0.unwrap();
        assert_eq!(s.parts().queue["repeat"], 2);
        assert!(s.handle("nope", &json!({})).0.is_err());
    }

    /// The test's music folder (`local_dirs`), with the songs a and b (the fake player plays them).
    fn music_dir() -> String {
        let d = std::env::temp_dir().join(format!("ytune-secret-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["a", "b"] {
            std::fs::write(d.join(format!("{n}.m4a")), b"x").unwrap();
        }
        d.to_str().unwrap().to_string()
    }

    fn file_path(n: &str) -> String {
        std::path::Path::new(&music_dir()).join(format!("{n}.m4a")).to_str().unwrap().to_string()
    }

    fn file(n: &str, tagged: bool) -> Value {
        let p = file_path(n);
        json!({ "kind": "song", "videoId": format!("local-{n}"), "path": p, "thumb": format!("local:{p}"),
            "title": n, "artist": "Me & You", "tagged": tagged, "duration": "3:00" })
    }

    /// A session that plays local songs from `music_dir`.
    fn local_ok_session() -> (QueueSession, std::sync::mpsc::Receiver<QMsg>) {
        let (mut s, rx) = session();
        s.cfg.local_dirs = vec![music_dir()];
        (s, rx)
    }

    /// YouTube Music plays yt-a at 60 s, then local songs a and b (b without tags).
    fn local_session() -> (QueueSession, std::sync::mpsc::Receiver<QMsg>) {
        let (mut s, rx) = local_ok_session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ready && s.playing));
        s.t = 60.0;
        s.handle("play_tracks", &json!({ "tracks": [file("a", true), song("c0000000000"), file("b", false)], "i": 0 })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.playing && s.t > 0.0 && s.t < 60.0));
        (s, rx)
    }

    #[test]
    fn local_songs_play_here_and_youtube_music_comes_back() {
        let (mut s, rx) = local_session();
        let p = s.parts();
        assert_eq!((p.now["want"].as_str(), p.queue["items"].as_array().unwrap().len()), (Some("local-a"), 2), "one kind per queue");
        assert!(p.now["volume"].as_i64() > Some(0), "a first run shows the volume it plays at");
        // the same commands (media keys, `ytune pause`) reach it, not the web player
        s.handle("pause", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| !s.playing));
        s.handle("toggle", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.playing));
        // each kind only goes into its own queue
        s.handle("queue_add", &json!({ "x": song("d0000000000") })).0.unwrap();
        assert_eq!(s.q.items.len(), 2);
        // YouTube Music only
        assert!(s.handle("like", &json!({})).0.is_err() && s.save_request("save_queue_options", &json!({})).is_err());
        // the web player says something: neither the track nor the queue move
        s.message(QMsg::Player(json!({ "ev": "yt-state", "p": { "s": 0, "id": "a0000000000" } })));
        s.message(QMsg::Player(json!({ "ev": "yt-foreign", "p": { "id": "zzzzzzzzzzz" } })));
        assert_eq!(s.want, "local-a");
        // the end of the local queue: no radio; the other queue, paused at the same second
        s.handle("vol", &json!({ "v": 30 })).0.unwrap();
        ends(&mut s);
        assert_eq!(s.want, "local-b");
        ends(&mut s);
        assert_eq!((s.want.as_str(), s.t, s.playing, s.q.items.len(), s.volume), ("a0000000000", 60.0, false, 3, 30));
        assert!(s.parked.is_none() && s.local.is_none());
        s.handle("play", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.playing));
    }

    #[test]
    fn picking_youtube_music_or_a_room_ends_the_local_songs() {
        let (mut s, _rx) = local_session();
        s.handle("queue_set", &json!({ "tracks": [song("e0000000000")], "new": true })).0.unwrap();
        assert!(s.parked.is_none(), "another front end's list");
        s.handle("play_tracks", &json!({ "tracks": [file("a", true)] })).0.unwrap();
        s.handle("radio", &json!({ "song": song("f0000000000") })).0.unwrap();
        assert_eq!((s.want.as_str(), s.local.is_none()), ("f0000000000", true));
        s.handle("play_tracks", &json!({ "tracks": [file("a", true)] })).0.unwrap();
        s.open_room(Role::Host, None, "x");
        s.unpark();
        for (c, a) in [("play_tracks", json!({ "tracks": [file("a", true)] })), ("queue_add", json!({ "x": file("a", true) })), ("queue_set", json!({ "tracks": [file("a", true)] }))] {
            assert!(s.handle(c, &a).0.is_err(), "{c} in a room");
        }
        assert_eq!(s.want, "f0000000000");
    }

    #[test]
    fn parked_web_player_hibernates_and_comes_back() {
        let (mut s, rx) = local_session();
        // the local songs play with no web player (and no web view process) behind them
        assert!(s.player.is_none() && !s.ready && s.local.is_some());
        assert_eq!(s.parts().session["player"], "ready", "the local songs' player");
        // a late event of the closed page does not start it again
        s.message(QMsg::Player(json!({ "ev": "yt-time", "p": { "s": 1, "id": "a0000000000" } })));
        assert!(s.player.is_none());
        // the queue ends: YouTube Music is back paused, same track and second, loaded on play
        s.handle("queue_clear", &json!({})).0.unwrap();
        assert_eq!((s.want.as_str(), s.t, s.playing, s.hibernated), ("a0000000000", 60.0, false, true));
        assert_eq!(s.parts().session["player"], "hibernating");
        s.handle("play", &json!({})).0.unwrap();
        assert!(s.player.is_some());
        assert!(pump(&mut s, &rx, &|s| s.playing && s.ready));
    }

    #[test]
    fn local_dirs_are_shared_add_remove_and_seed() {
        let mut c = QueueCfg::default();
        // a TUI's older list seeds a service no front end has set
        c.apply(&json!({ "local_dirs_seed": ["/a", " ", "/a", "/b"] })).unwrap();
        assert_eq!((c.local_dirs.clone(), c.local_dirs_set), (vec!["/a".to_string(), "/b".to_string()], true));
        // once set, a seed changes nothing (a folder removed elsewhere does not come back)
        c.apply(&json!({ "local_dirs_remove": "/a" })).unwrap();
        c.apply(&json!({ "local_dirs_seed": ["/a"] })).unwrap();
        assert_eq!(c.local_dirs, ["/b"]);
        c.apply(&json!({ "local_dirs_add": " /c " })).unwrap();
        c.apply(&json!({ "local_dirs_add": "/c" })).unwrap();
        assert_eq!(c.local_dirs, ["/b", "/c"]);
        assert!(c.apply(&json!({ "local_dirs_add": "" })).is_err() && c.apply(&json!({ "local_dirs_remove": 1 })).is_err());
        // an empty seed does not count as set
        let mut d = QueueCfg::default();
        d.apply(&json!({ "local_dirs_seed": [] })).unwrap();
        assert!(!d.local_dirs_set);
        assert!(d.apply(&json!({ "local_dirs_seed": "x" })).is_err());
        // the flag is saved with the list
        assert_eq!(c.to_json()["local_dirs_set"], true);
        let (mut s, _rx) = session();
        // a change reaches every front end as a `config` event; the same list again does not
        s.handle("config", &json!({ "local_dirs_add": "/m" })).0.unwrap();
        let ev = s.take_events();
        assert!(ev.iter().any(|(n, v)| n == "config" && v["local_dirs"] == json!(["/m"])));
        s.handle("config", &json!({ "local_dirs_add": "/m" })).0.unwrap();
        assert!(s.take_events().iter().all(|(n, _)| n != "config"));
    }

    #[test]
    fn local_songs_only_from_the_music_folder() {
        let (mut s, rx) = session();
        // no local_dirs: nothing plays, the song is skipped and YouTube Music stays as it was
        s.handle("play_tracks", &json!({ "tracks": [file("a", true)] })).0.unwrap();
        assert_eq!(s.take_toast().as_deref(), Some("Arquivo fora da pasta de músicas locais"));
        assert!(pump(&mut s, &rx, &|s| s.parked.is_none()));
        assert!(s.local.is_none(), "no file was opened");
        // a path outside local_dirs (here through ..) is refused the same way
        let sub: String = std::path::Path::new(&music_dir()).join("sub").to_str().unwrap().into();
        std::fs::create_dir_all(&sub).unwrap();
        s.cfg.local_dirs = vec![sub.clone()];
        let mut x = file("a", true);
        x["path"] = json!(format!("{sub}/../a.m4a"));
        s.handle("play_tracks", &json!({ "tracks": [x] })).0.unwrap();
        assert!(s.take_toast().is_some() && s.local.is_none());
        // inside it: plays
        s.cfg.local_dirs = vec![music_dir()];
        s.handle("play_tracks", &json!({ "tracks": [file("a", true)] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.playing && s.local.is_some()));
        // the service learns the folder from a front end's config
        assert!(s.cfg.apply(&json!({ "local_dir": "~/Music" })).is_ok() && s.cfg.local_dirs == ["~/Music"]);
        assert!(s.cfg.apply(&json!({ "local_dir": 3 })).is_err());
        assert!(s.cfg.apply(&json!({ "local_dirs": ["~/Music", " /mnt/a ", "", "~/Music"] })).is_ok());
        assert_eq!(s.cfg.local_dirs, ["~/Music", "/mnt/a"]);
        assert!(s.cfg.apply(&json!({ "local_dirs": [1] })).is_err() && s.cfg.local_dirs.len() == 2, "a bad list changes nothing");
        assert!(s.cfg.apply(&json!({ "local_dir": "" })).is_ok() && s.cfg.local_dirs.is_empty());
        assert_eq!(s.cfg.to_json()["local_dirs"], json!([]));
    }

    #[test]
    fn local_songs_only_tell_their_tags() {
        let (mut s, _rx) = local_session();
        let p = s.presence_now().unwrap();
        assert_eq!((p.title.as_str(), p.artist.as_str(), p.video_id.as_str(), p.thumb.as_str()), ("a", "Me & You", "", ""));
        let now = Instant::now();
        let mut evs = vec![];
        for i in 0..100 {
            evs.extend(s.tracker.tick(i as f64, 180.0, true, false, now + Duration::from_secs(i)));
        }
        assert_eq!(evs.len(), 1, "it was announced when it started, now it is a listen");
        assert!(matches!(&evs[0], ytune_core::scrobble::TrackerEv::Scrobble(l) if l.track.title == "a" && l.track.artist == "Me & You"));
        assert!(!format!("{evs:?}{p:?}").contains("secret") && !format!("{evs:?}{p:?}").contains("local-"));
        // its online cover, once found, is what Discord shows (only https addresses)
        s.on_fetched(Fetch::LocalArt { vid: "local-a".into(), path: String::new() }, Ok(json!("https://coverartarchive.org/release-group/x/front-500")));
        assert_eq!(s.presence_now().unwrap().thumb, "https://coverartarchive.org/release-group/x/front-500");
        let before = s.cfg.clone();
        s.cfg.local_art = false;
        s.config_changed(&before);
        assert_eq!(s.presence_now().unwrap().thumb, "", "the logo while online covers are off");
        // "send local songs to integrations" off: nothing of it leaves
        let before = s.cfg.clone();
        s.cfg.local_share = false;
        s.config_changed(&before);
        assert!(s.presence_now().is_none());
        assert!(s.tracker.tick(150.0, 180.0, true, false, now + Duration::from_secs(200)).is_empty());
        assert!(s.cfg.apply(&json!({ "local_share": true, "local_art": true })).is_ok() && s.cfg.local_share && s.cfg.local_art);
        assert!(s.cfg.apply(&json!({ "local_share": 1 })).is_err());
        // no title or artist in the file: nothing leaves
        s.handle("next", &json!({})).0.unwrap();
        assert!(s.presence_now().is_none());
        assert!(s.tracker.tick(100.0, 180.0, true, false, now).is_empty());
    }

    #[test]
    fn local_songs_survive_a_restart_and_a_missing_disk() {
        let (mut s, rx) = local_session();
        s.t = 42.0;
        let v = s.handover_state();
        let (mut n, rx2) = local_ok_session();
        n.restore(&v);
        assert!(pump(&mut n, &rx2, &|s| s.playing));
        assert!(n.want == "local-a" && n.local.is_some() && n.player.is_none());
        n.unpark();
        assert_eq!((n.want.as_str(), n.t, n.hibernated), ("a0000000000", 60.0, true), "its page is gone: loaded again on play");
        // none of the files can be read: every one is tried once, then YouTube Music is back
        s.handle("repeat", &json!({ "r": 1 })).0.unwrap();
        for n in ["a", "b"] {
            assert_eq!(s.want, format!("local-{n}"));
            s.message(QMsg::Local(json!({ "ev": "yt-error", "p": { "id": file_path(n) } })));
        }
        assert!(s.parked.is_none() && s.want == "a0000000000");
        drop(rx);
    }

    #[test]
    fn config_and_hibernation() {
        let (mut s, rx) = session();
        let c = s.handle("config", &json!({ "idle_minutes": 0, "discord": false, "badge": [1, 3], "auto_skip_ads": false })).0.unwrap();
        assert_eq!(c["idle_minutes"], 0);
        assert_eq!(c["discord"], false);
        assert_eq!(c["badge"], json!([1, 3]));
        assert!(s.handle("config", &json!({ "idle_minutes": 5000 })).0.is_err());
        assert_eq!(s.cfg().idle_minutes, 0, "a bad value changes nothing");
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ready && s.playing));
        // hibernating drops the player; play brings it back on the same track
        s.player = None;
        s.hibernated = true;
        s.t = 42.0;
        assert_eq!(s.parts().session["player"], "hibernating");
        s.handle("toggle", &json!({})).0.unwrap();
        assert!(s.player.is_some());
        assert!(pump(&mut s, &rx, &|s| s.parts().session["player"] == "ready"));
        assert_eq!(s.parts().now["want"], "a0000000000");
    }

    #[test]
    fn get_cookies_on_a_fresh_hibernated_service_reads_them_without_playing() {
        // `ytune off`, then a front end alone: the saved queue comes back paused (hibernated),
        // nothing plays, and its first get_cookies must still get the session read
        let (mut s, rx) = session();
        s.restore(&json!({ "items": [song("a0000000000")], "idx": 0, "t": 12.0, "playing": false }));
        assert!(s.hibernated && s.player.is_none());
        let a = s.handle("get_cookies", &json!({})).0.unwrap();
        assert!(a["cookies"].is_object());
        assert!(s.player.is_some(), "the first ask starts the player");
        assert!(pump(&mut s, &rx, &|s| s.logged.is_some()), "cookies read on tui-ready, no other client");
        assert!(!s.playing, "and nothing plays");
        assert!(s.hibernated, "the track waits for the first play");
    }

    fn changed_events(s: &QueueSession) -> Vec<u64> {
        s.out.iter().filter(|(e, _)| e == "cookies_changed").map(|(_, v)| v["gen"].as_u64().unwrap()).collect()
    }

    #[test]
    fn a_changed_jar_is_announced_once() {
        let (mut s, rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ready && s.logged.is_some()));
        assert!(changed_events(&s).is_empty(), "an empty jar read at start is no change");
        s.handle("login", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.parts().session["logged"] == true));
        assert_eq!(changed_events(&s), vec![1], "the signed-in jar bumps the generation");
        assert_eq!(s.handle("get_cookies", &json!({})).0.unwrap()["gen"], 1);
        s.out.clear();
        // the same jar read again (a refresh, yt-ready): nothing to tell
        s.cookie_trigger = "test";
        let _ = s.send(PCmd::Cookies);
        assert!(pump(&mut s, &rx, &|s| s.cookie_trigger.is_empty()));
        assert!(changed_events(&s).is_empty());
        s.handle("logout", &json!({})).0.unwrap();
        assert_eq!(changed_events(&s), vec![2], "signing out empties it: a change");
    }

    #[test]
    fn hibernated_with_old_cookies_peeks_on_a_blank_player() {
        let (mut s, rx) = session();
        s.restore(&json!({ "items": [song("a0000000000")], "idx": 0, "t": 12.0, "playing": false }));
        assert!(s.hibernated && s.player.is_none());
        // signed in long ago: the copy kept from before hibernating
        s.logged = Some(true);
        s.api.cookies.lock().unwrap().insert("SAPISID".into(), "old".into());
        s.cookie_fp = ytune_core::player::jar_fingerprint(&s.api.cookies.lock().unwrap());
        s.cookies_at = Some(Instant::now() - COOKIES_FRESH - Duration::from_secs(1));
        let a = s.handle("get_cookies", &json!({})).0.unwrap();
        assert_eq!(a["refreshing"], true, "the old copy, a fresh read is running");
        assert!(s.player.is_some() && s.cookie_peek);
        // asked again before the read: still refreshing, no second player
        assert_eq!(s.handle("get_cookies", &json!({})).0.unwrap()["refreshing"], true);
        assert!(pump(&mut s, &rx, &|s| !s.cookie_peek));
        assert!(s.player.is_none(), "closed again after the read");
        assert!(s.hibernated && !s.playing);
        assert_eq!(changed_events(&s), vec![1], "the front ends hear of the fresh jar");
        // read a moment ago: no new peek
        let a = s.handle("get_cookies", &json!({})).0.unwrap();
        assert!(a.get("refreshing").is_none() && s.player.is_none());
    }

    #[test]
    fn login_and_logout_on_the_service_player() {
        let (mut s, rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ready));
        // the fake sign-in window opens and closes at once, signed in
        s.handle("login", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.parts().session["logged"] == true));
        assert_eq!(s.parts().session["login_open"], false);
        assert!(s.out.iter().any(|(_, v)| v["ev"] == "tui-login"), "the front end sees the window state");
        assert!(s.out.iter().any(|(_, v)| v["ev"] == "tui-cookies"), "and the new cookies");
        s.handle("logout", &json!({})).0.unwrap();
        assert_eq!(s.parts().session["logged"], false);
        s.handle("player", &json!({ "op": "cookies" })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.out.iter().any(|(_, v)| v["ev"] == "tui-cookies" && v["p"]["cookies"].as_object().is_some_and(|c| c.is_empty()))));
    }

    #[test]
    fn sign_in_is_known_without_the_player() {
        let dir = std::env::temp_dir().join(format!("ytune-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join(ACCOUNT_FILE);
        let open = || {
            let (tx, rx) = std::sync::mpsc::channel();
            (QueueSession::new(tx, QueueOpts { fake: true, bare: true, offline: true, handover: None, account_file: Some(file.clone()) }), rx)
        };
        // nothing known yet: unknown, not "signed out"
        let (s, _rx) = open();
        assert!(s.parts().session["logged"].is_null());
        drop(s);
        // the player reads the cookies: signed in, remembered with the account name
        let (mut s, rx) = open();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ready));
        s.handle("login", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.parts().session["logged"] == true));
        s.account = "Someone".into();
        s.remember_account();
        drop(s);
        // next run, player never started: still signed in, with the name
        let (s, _rx) = open();
        assert!(s.player.is_none());
        let p = s.parts();
        assert_eq!(p.session["logged"], true);
        assert_eq!(p.session["account"], "Someone");
        assert!(p.session["logged_live"].is_null(), "from memory: the cookies are not read yet");
        drop(s);
        // signing out is remembered too
        let (mut s, rx) = open();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ready));
        s.handle("logout", &json!({})).0.unwrap();
        drop(s);
        let (s, _rx) = open();
        assert_eq!(s.parts().session["logged"], false);
        assert_eq!(s.parts().session["account"], "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ads_skip_only_when_offered() {
        let (mut s, rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("AD000000000")] })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.ad));
        assert!(!s.can_skip);
        // auto skip (on by default) presses YouTube's Skip once it is offered, and the ad ends
        assert!(pump(&mut s, &rx, &|s| s.out.iter().any(|(_, v)| v["ev"] == "tui-skip" && v["p"]["found"] == true)));
        assert!(pump(&mut s, &rx, &|s| !s.ad && s.playing));
    }

    #[test]
    fn builds_radios_and_lists_itself() {
        let (mut s, rx) = session();
        s.handle("radio", &json!({ "song": song("r0000000000") })).0.unwrap();
        assert_eq!(s.parts().now["want"], "r0000000000");
        // the radio answers (as InnerTube would): the seed stays first and keeps playing
        let gen = s.req_gen;
        let qgen = s.q.gen;
        let mut dup = song("r0000000000");
        dup["title"] = json!("Seed");
        s.on_fetched(Fetch::Radio { gen, song: song("r0000000000") }, Ok(json!({ "queue": [dup, song("s0000000000"), song("s0000000000"), song("t0000000000")], "continuation": "C1" })));
        let ids: Vec<&str> = s.q.items.iter().map(video_id).collect();
        assert_eq!(ids, ["r0000000000", "s0000000000", "t0000000000"], "duplicates out");
        assert_eq!(s.q.gen, qgen, "the same list, filled in");
        assert_eq!(s.cont.as_deref(), Some("C1"));
        // near the end: more of it is asked for, and appended once it comes
        assert!(s.loading_more);
        s.on_fetched(Fetch::More { gen: s.q.gen, vid: "r0000000000".into(), cont: "C1".into() }, Ok(json!({ "queue": [song("t0000000000"), song("u0000000000")] })));
        assert_eq!(s.q.items.len(), 4);
        assert!(!s.loading_more && s.cont.is_none());
        // a late answer for an older request changes nothing
        s.on_fetched(Fetch::List { gen: gen - 1, x: json!({}) }, Ok(json!({ "queue": [song("x0000000000")] })));
        assert_eq!(s.q.items.len(), 4);
        // a list replaces the queue and plays its first track
        s.handle("play_list", &json!({ "x": { "playlistId": "PL1", "title": "Mix" } })).0.unwrap();
        assert!(s.toast.take().is_some_and(|t| t.contains("Mix")));
        s.on_fetched(Fetch::List { gen: s.req_gen, x: json!({ "thumb": "th" }) }, Ok(json!({ "queue": [song("l0000000000"), song("l1111111111")], "cont": null })));
        assert_eq!(s.parts().now["want"], "l0000000000");
        assert_eq!(s.q.items[0]["thumb"], "th", "the list's cover where a track has none");
        // nothing found: a notice
        s.handle("play_query", &json!({ "q": "nothing" })).0.unwrap();
        s.on_fetched(Fetch::Query { gen: s.req_gen, q: "nothing".into() }, Ok(Value::Null));
        assert!(s.toast.take().is_some());
        assert!(pump(&mut s, &rx, &|s| s.ready));
    }

    #[test]
    fn next_at_the_end_starts_a_radio() {
        let (mut s, _rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 1 })).0.unwrap();
        let gen = s.q.gen;
        s.handle("next", &json!({})).0.unwrap();
        assert_eq!(s.parts().now["want"], "b0000000000", "a fresh radio from the last track");
        assert!(s.q.gen > gen);
        assert_eq!(s.parts().session["ended"], false);
    }

    #[test]
    fn shuffle_and_shuffled_play() {
        let (mut s, _rx) = session();
        let ids: Vec<String> = (0..20).map(|i| format!("a{i:010}")).collect();
        let tracks: Vec<Value> = ids.iter().map(|i| song(i)).collect();
        s.handle("play_tracks", &json!({ "tracks": tracks, "i": 0 })).0.unwrap();
        s.handle("shuffle", &json!({})).0.unwrap();
        assert!(s.q.shuffle);
        assert_eq!(video_id(&s.q.items[0]), ids[0], "the playing track stays");
        s.handle("shuffle", &json!({ "on": false })).0.unwrap();
        let back: Vec<&str> = s.q.items.iter().map(video_id).collect();
        assert_eq!(back, ids.iter().map(|s| s.as_str()).collect::<Vec<_>>(), "order restored");
        s.handle("play_tracks", &json!({ "tracks": tracks, "i": 5, "shuffled": true })).0.unwrap();
        assert_eq!(s.q.idx, Some(0), "shuffle play starts at the top");
        assert_eq!(s.q.items.len(), 20);
    }

    #[test]
    fn likes_need_a_session_and_dislike_skips() {
        let (mut s, _rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000")] })).0.unwrap();
        s.handle("like", &json!({})).0.unwrap();
        assert!(s.toast.take().is_some(), "sign in first");
        assert_eq!(s.rating, "none");
        s.logged = Some(true);
        s.handle("like", &json!({})).0.unwrap();
        assert_eq!(s.parts().now["rating"], "like");
        // offline here: the request fails and the rating goes back, with a notice
        s.on_fetched(Fetch::Rate { vid: "a0000000000".into(), action: "like".into(), undo: "none".into() }, Err("HTTP 403".into()));
        assert_eq!(s.rating, "none");
        assert!(s.toast.take().is_some());
        s.handle("dislike", &json!({})).0.unwrap();
        assert_eq!(s.parts().now["want"], "b0000000000", "skipped");
        assert!(s.banned.contains("a0000000000"));
        assert!(s.handle("rate", &json!({ "action": "nope" })).0.is_err());
    }

    /// A playlist API in memory: playlists by id, every call recorded.
    #[derive(Default)]
    struct MockLists {
        lists: std::cell::RefCell<HashMap<String, Vec<String>>>,
        calls: std::cell::RefCell<Vec<String>>,
        /// how many ids `playlist_video_ids` reads (a long playlist read only in part)
        read_cap: usize,
    }

    impl PlaylistApi for MockLists {
        fn add_to_playlist_options(&self, _v: &[String]) -> Result<Vec<playlist::PlaylistOption>, String> {
            self.calls.borrow_mut().push("options".into());
            Ok(self.lists.borrow().keys().map(|k| playlist::PlaylistOption { id: k.clone(), title: k.clone(), ..Default::default() }).collect())
        }
        fn add_to_playlist(&self, p: &str, v: &[String], skip: bool) -> Result<playlist::AddResult, String> {
            self.calls.borrow_mut().push(format!("add {p} {} {skip}", v.join(",")));
            let mut l = self.lists.borrow_mut();
            let pl = l.get_mut(p).ok_or("no such playlist")?;
            if !skip && v.iter().any(|x| pl.contains(x)) {
                return Ok(playlist::AddResult::Duplicates);
            }
            pl.extend(v.iter().cloned());
            Ok(playlist::AddResult::Added)
        }
        fn create_playlist(&self, t: &str, pr: Privacy, v: &[String]) -> Result<String, String> {
            self.calls.borrow_mut().push(format!("create {t} {}", pr.as_str()));
            self.lists.borrow_mut().insert("PLnew".into(), v.to_vec());
            Ok("PLnew".into())
        }
        fn playlist_video_ids(&self, p: &str, _pages: usize) -> Result<Vec<String>, String> {
            let l = self.lists.borrow();
            let v = l.get(p).cloned().unwrap_or_default();
            Ok(if self.read_cap > 0 { v.into_iter().take(self.read_cap).collect() } else { v })
        }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn existing(id: &str) -> SaveTarget {
        SaveTarget::Existing { id: id.into(), title: "Mix".into() }
    }

    #[test]
    fn save_skips_songs_already_in_the_playlist() {
        let m = MockLists::default();
        m.lists.borrow_mut().insert("PL1".into(), ids(&["a"]));
        let r = run_save(&m, &ids(&["a", "b", "c"]), &existing("PL1"), false).unwrap();
        assert_eq!((r["status"].as_str(), r["added"].as_u64(), r["skipped"].as_u64()), (Some("saved"), Some(2), Some(1)));
        assert_eq!(m.lists.borrow()["PL1"], ids(&["a", "b", "c"]));
        assert_eq!(*m.calls.borrow(), ["add PL1 b,c false"], "only the new ones, checked");
        // all there: nothing is sent
        let r = run_save(&m, &ids(&["a", "c"]), &existing("PL1"), false).unwrap();
        assert_eq!(r["status"], "all_present");
        assert_eq!(r["skipped"], 2);
        assert_eq!(m.calls.borrow().len(), 1);
    }

    #[test]
    fn save_retries_when_youtube_still_finds_duplicates() {
        // a long playlist read only in part: YouTube answers the duplicates dialog, the filtered
        // list is sent again with DEDUPE_OPTION_SKIP
        let m = MockLists { read_cap: 1, ..Default::default() };
        m.lists.borrow_mut().insert("PL1".into(), ids(&["x", "b"]));
        let r = run_save(&m, &ids(&["a", "b"]), &existing("PL1"), false).unwrap();
        assert_eq!(r["status"], "saved");
        assert_eq!(*m.calls.borrow(), ["add PL1 a,b false", "add PL1 a,b true"]);
    }

    #[test]
    fn save_anyway_and_new_playlist() {
        let m = MockLists::default();
        m.lists.borrow_mut().insert("PL1".into(), ids(&["a"]));
        let r = run_save(&m, &ids(&["a", "b"]), &existing("PL1"), true).unwrap();
        assert_eq!(r["added"], 2);
        assert_eq!(*m.calls.borrow(), ["add PL1 a,b true"]);
        let r = run_save(&m, &ids(&["a"]), &SaveTarget::New { title: "Road".into(), privacy: Privacy::default() }, false).unwrap();
        assert_eq!((r["status"].as_str(), r["playlist_id"].as_str(), r["title"].as_str()), (Some("created"), Some("PLnew"), Some("Road")));
        assert_eq!(m.calls.borrow()[1], "create Road PRIVATE");
        assert!(m.add_to_playlist_options(&[]).unwrap().len() == 2);
    }

    #[test]
    fn played_part_is_up_to_the_current_track_once_each() {
        let items = vec![song("a0000000000"), song("b0000000000"), song("a0000000000"), song("c0000000000"), song("d0000000000")];
        let p = played_part(&items, Some(3));
        let v: Vec<&str> = p.iter().map(video_id).collect();
        assert_eq!(v, ["a0000000000", "b0000000000", "c0000000000"]);
        assert_eq!(p[0]["artist"], "Artist");
        assert!(played_part(&items, None).is_empty());
    }

    /// Runs a deferred command; the answer, if it came at once.
    fn deferred(s: &mut QueueSession, cmd: &str, a: Value) -> (Option<Result<Value, String>>, std::sync::mpsc::Receiver<Result<Value, String>>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let back = s.handle_deferred(cmd, &a, Box::new(move |r| {
            let _ = tx.send(r);
        }));
        assert!(back.is_none(), "{cmd} is answered by the session");
        (rx.try_recv().ok(), rx)
    }

    /// The next save fetch the session started (player messages skipped).
    fn save_fetch(rx: &std::sync::mpsc::Receiver<QMsg>) -> (Fetch, Result<Value, String>) {
        loop {
            if let QMsg::Fetched(f @ (Fetch::SaveOptions { .. } | Fetch::Save { .. }), r) = rx.recv_timeout(Duration::from_secs(5)).expect("a save fetch") {
                return (f, r);
            }
        }
    }

    #[test]
    fn save_commands_answer_when_the_fetch_is_back() {
        let (mut s, rx) = session();
        // other commands go to `handle`
        assert!(s.handle_deferred("next", &json!({}), Box::new(|_| {})).is_some());
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000"), song("c0000000000")], "i": 1 })).0.unwrap();
        // signed out: no request, the dialog explains
        let (r, _) = deferred(&mut s, "save_queue_options", json!({}));
        let r = r.unwrap().unwrap();
        assert_eq!(r["signed_in"], false);
        assert_eq!(r["songs"].as_array().unwrap().len(), 2);
        assert_eq!(deferred(&mut s, "save_queue", json!({ "playlist_id": "PL1" })).0.unwrap().unwrap_err(), "signed_out");
        s.logged = Some(true);
        let (r, reply) = deferred(&mut s, "save_queue_options", json!({}));
        assert!(r.is_none(), "waits for the playlists");
        // offline session: the fetch fails at once, the reply carries it
        let (f, res) = save_fetch(&rx);
        assert!(matches!(f, Fetch::SaveOptions { .. }));
        assert!(res.is_err());
        // what a working API answers instead
        s.on_fetched(f, Ok(json!([{ "id": "PL1", "title": "Mix", "count_text": "", "thumb": null }])));
        let ans = reply.try_recv().unwrap().unwrap();
        assert_eq!(ans["playlists"][0]["id"], "PL1");
        assert_eq!(ans["songs"][1]["videoId"], "b0000000000");
        // save: target and duplicates mode reach the fetch
        let (r, reply) = deferred(&mut s, "save_queue", json!({ "new": { "title": " Road ", "privacy": "unlisted" } }));
        assert!(r.is_none());
        let (f, _) = save_fetch(&rx);
        let Fetch::Save { ids, target, add_duplicates, .. } = &f else { panic!() };
        assert_eq!(ids, &["a0000000000", "b0000000000"]);
        assert_eq!(target, &SaveTarget::New { title: "Road".into(), privacy: Privacy::Unlisted });
        assert!(!add_duplicates);
        s.on_fetched(f, Ok(json!({ "status": "created" })));
        assert_eq!(reply.try_recv().unwrap().unwrap()["status"], "created");
        for bad in [json!({}), json!({ "playlist_id": "LM" }), json!({ "new": { "title": "  " } })] {
            assert!(deferred(&mut s, "save_queue", bad).0.unwrap().is_err());
        }
    }

    #[test]
    fn badge_colour_follows_the_playing_cover() {
        let (mut s, _rx) = session();
        let mut a = song("a0000000000");
        a["thumb"] = json!("https://t/a");
        s.handle("play_tracks", &json!({ "tracks": [a] })).0.unwrap();
        s.handle("badge", &json!({ "url": "https://t/other", "hue": 3 })).0.unwrap();
        assert_eq!(s.cfg.badge_hue, 0, "another cover: kept, not used");
        s.handle("badge", &json!({ "url": "https://t/a", "hue": 4 })).0.unwrap();
        assert_eq!(s.cfg.badge_hue, 4);
        assert!(s.badge_cache.iter().any(|(u, h)| u == "https://t/other" && *h == 3));
    }

    #[test]
    fn hands_its_state_over() {
        let (mut s, rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000"), song("b0000000000")], "i": 1 })).0.unwrap();
        s.handle("vol", &json!({ "v": 30 })).0.unwrap();
        s.handle("repeat", &json!({ "r": 1 })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.playing));
        s.handle("seek", &json!({ "t": 42 })).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| s.t >= 42.0));
        let h = s.handover_state();
        assert_eq!((h["idx"].clone(), h["want"].clone(), h["playing"].clone(), h["volume"].clone(), h["repeat"].clone()), (json!(1), json!("b0000000000"), json!(true), json!(30), json!(1)));
        // the next service goes on playing the same track from the same second
        let (mut n, nrx) = session();
        n.restore(&h);
        assert_eq!(n.parts().now["want"], "b0000000000");
        assert_eq!(n.parts().queue["idx"], 1);
        assert_eq!(n.parts().queue["items"].as_array().unwrap().len(), 2);
        assert_eq!((n.volume, n.q.repeat), (30, 1));
        assert_eq!(n.parts().session["restored"], true);
        assert!(pump(&mut n, &nrx, &|n| n.playing && n.t >= 42.0), "resumed at the same position: t={}", n.t);
        // paused: restored paused (no player until play), same position
        s.handle("pause", &json!({})).0.unwrap();
        assert!(pump(&mut s, &rx, &|s| !s.playing));
        let h = s.handover_state();
        assert_eq!(h["playing"], false);
        let (mut p, prx) = session();
        p.restore(&h);
        assert!(p.player.is_none() && !p.playing);
        assert_eq!(p.parts().session["player"], "hibernating");
        assert!(p.t >= 42.0);
        p.handle("play", &json!({})).0.unwrap();
        assert!(pump(&mut p, &prx, &|p| p.playing && p.t >= 42.0), "play resumes where it was");
    }

    #[test]
    fn handover_is_read_once_and_only_fresh() {
        let dir = std::env::temp_dir().join(format!("ytune-handover-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join(HANDOVER_FILE);
        std::fs::write(&f, json!({ "at": 1000, "items": [] }).to_string()).unwrap();
        assert!(take_handover(&f, 1000 + HANDOVER_FRESH_SECS + 1).is_none(), "too old");
        assert!(!f.exists(), "removed anyway");
        std::fs::write(&f, json!({ "at": 1000, "items": [] }).to_string()).unwrap();
        assert!(take_handover(&f, 1010).is_some());
        assert!(take_handover(&f, 1010).is_none(), "only once");
        std::fs::write(&f, json!({ "at": 5000 }).to_string()).unwrap();
        assert!(take_handover(&f, 1000).is_none(), "from the future");
        std::fs::write(&f, "garbage").unwrap();
        assert!(take_handover(&f, 1000).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn volume_scale_round_trips() {
        for v in [0, 1, 25, 33, 50, 99, 100] {
            assert!((ui_volume(page_volume(v) as f64) - v).abs() <= 1, "{v}");
        }
        let (mut s, _rx) = session();
        s.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        s.handle("vol", &json!({ "v": 50 })).0.unwrap();
        assert_eq!((s.volume, s.page_vol), (50, 25));
        // the page reports what it was set to: the front ends keep seeing 50
        s.on_player(json!({ "ev": "yt-time", "p": { "t": 1.0, "d": 180.0, "s": 1, "v": 25.0, "id": "a0000000000" } }));
        assert_eq!(s.parts().now["volume"], 50);
        // later, a front end's player link moves the page itself: followed, in front-end percent
        s.on_player(json!({ "ev": "yt-time", "p": { "t": 2.0, "d": 180.0, "s": 1, "v": 16.0, "id": "a0000000000" } }));
        assert_eq!(s.parts().now["volume"], 40);
    }

    #[test]
    fn fresh_page_default_never_overwrites_the_volume() {
        // a hand-over restored 40%: the new page first reports its own default (0 or 100)
        let (mut s, _rx) = session();
        s.restore(&json!({ "volume": 40, "items": [] }));
        for v in [0.0, 100.0] {
            s.on_player(json!({ "ev": "yt-time", "p": { "t": 0.0, "d": 0.0, "s": -1, "v": v, "id": "" } }));
            assert_eq!(s.parts().now["volume"], 40, "page default {v}");
        }
        // it took the squared value: synced, still 40 for every front end
        s.on_player(json!({ "ev": "yt-time", "p": { "t": 0.0, "d": 0.0, "s": 1, "v": 16.0, "id": "" } }));
        assert_eq!(s.parts().now["volume"], 40);
        let h = s.handover_state();
        assert_eq!(h["volume"], 40, "hand-over keeps the exact percent");
    }

    // ---- listen together (against an in-process relay) ----

    use crate::together::mock::{MockRelay, SKEW_MS};

    fn room_session(relay: &MockRelay) -> (QueueSession, std::sync::mpsc::Receiver<QMsg>) {
        let (mut s, rx) = session();
        s.cfg.together_relay = relay.url.clone();
        (s, rx)
    }

    /// Pumps both sessions until `until` holds (20 s at most).
    fn pump2(a: &mut QueueSession, ar: &std::sync::mpsc::Receiver<QMsg>, b: &mut QueueSession, br: &std::sync::mpsc::Receiver<QMsg>, until: &dyn Fn(&QueueSession, &QueueSession) -> bool) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(20) {
            while let Ok(m) = ar.try_recv() {
                a.message(m);
            }
            while let Ok(m) = br.try_recv() {
                b.message(m);
            }
            a.tick();
            b.tick();
            if until(a, b) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn tog(s: &QueueSession) -> Value {
        s.parts().session["together"].clone()
    }

    /// A host playing `ids` and a guest that joined its room (its own queue was `own`).
    fn host_and_guest(relay: &MockRelay, ids: &[&str], own: &str) -> (QueueSession, std::sync::mpsc::Receiver<QMsg>, QueueSession, std::sync::mpsc::Receiver<QMsg>) {
        let (mut h, hr) = room_session(relay);
        let (mut g, gr) = room_session(relay);
        let tracks: Vec<Value> = ids.iter().map(|i| song(i)).collect();
        h.handle("play_tracks", &json!({ "tracks": tracks })).0.unwrap();
        g.handle("play_tracks", &json!({ "tracks": [song(own)] })).0.unwrap();
        h.handle("together_create", &json!({ "name": "Host" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| tog(h)["connected"] == true && h.playing), "host in its room");
        let code = tog(&h)["code"].as_str().unwrap().to_string();
        assert!(ytune_core::together::valid_code(&code), "{code}");
        assert!(g.handle("together_join", &json!({ "code": "nope!!", "name": "Guest" })).0.is_err());
        g.handle("together_join", &json!({ "code": code.to_lowercase(), "name": "Guest" })).0.unwrap();
        (h, hr, g, gr)
    }

    /// The member `name`'s likes in a session's `together` part (v5).
    fn likes_of(s: &QueueSession, name: &str) -> Vec<String> {
        let m = tog(s)["members"].as_array().cloned().unwrap_or_default();
        m.iter().find(|m| m["name"] == name).map(|m| vids_of(&m["likes"])).unwrap_or_default()
    }

    fn vids_of(l: &Value) -> Vec<String> {
        l.as_array().map(|l| l.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
    }

    #[test]
    fn together_v5_room_likes() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000", "c0000000000"], "g0000000000");
        // the host's queue item says it is liked (InnerTube's rating); its photo is shared too
        h.q.items[1]["rating"] = json!("like");
        h.q.touch();
        // both signed in (the fake player's own cookies say signed out)
        h.logged = Some(true);
        g.logged = Some(true);
        h.account_photo = "https://lh3.googleusercontent.com/a/host=s88".into();
        g.account_photo = "https://evil.example/x.png".into();
        // a liked song outside the room's lists is never shared
        h.liked_music.insert("z0000000000".into());
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| likes_of(g, "Host") == ["b0000000000"] && likes_of(h, "Host") == ["b0000000000"]), "the host's like reaches the room");
        let host = tog(&g)["members"].as_array().unwrap().iter().find(|m| m["name"] == "Host").cloned().unwrap();
        assert_eq!(host["photo"], "https://lh3.googleusercontent.com/a/host=s88");
        let sent: Vec<String> = relay.log().iter().filter(|(_, m)| m.contains("\"likes\"")).map(|(_, m)| m.clone()).collect();
        assert!(sent.iter().all(|m| !m.contains("z0000000000") && !m.contains("evil.example")), "{sent:?}");
        // the guest likes the playing song: the room sees it
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000"));
        g.handle("rating", &json!({ "r": "like" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| likes_of(h, "Guest") == ["a0000000000"]), "a like is shared");
        let v = ytune_core::together::RoomView::from_part(&tog(&h));
        assert_eq!(v.likers("a0000000000").iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Guest"]);
        // the setting off: an empty list
        g.handle("config", &json!({ "room_likes": false })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| likes_of(h, "Guest").is_empty()), "sharing stopped");
        assert!(likes_of(&g, "Host") == ["b0000000000"], "others still show");
    }

    #[test]
    fn together_guest_follows_the_host() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| g.want == "a0000000000" && g.playing && tog(h)["members"].as_array().is_some_and(|m| m.len() == 2)), "guest loads the host's track");
        assert_eq!(tog(&g)["role"], "guest");
        // the clock offset to the relay was measured once
        let off = g.room.as_ref().unwrap().offset.expect("sync answered");
        assert!((off - SKEW_MS).abs() < 500, "offset {off}");
        // the guest picks nothing itself while following
        assert!(g.handle("next", &json!({})).0.is_err());
        assert!(g.handle("vol", &json!({ "v": 20 })).0.is_ok(), "its own volume is its own");
        // host seeks: the guest jumps there
        h.handle("seek", &json!({ "t": 90 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.t >= 89.0 && g.t < 95.0), "guest at {}", g.t);
        // host pauses: the guest pauses
        h.handle("pause", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| !g.playing));
        h.handle("play", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.playing));
        // host's next track: the guest loads it
        h.handle("next", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "b0000000000" && g.playing));
        // steady playback: the host sends nothing on the clock alone, and its heartbeat is the exact ping
        let before = relay.log().iter().filter(|(host, m)| *host && m.contains("\"state\"")).count();
        let t0 = Instant::now();
        assert!(!pump2(&mut h, &hr, &mut g, &gr, &|_, _| t0.elapsed() > Duration::from_secs(3)) || true);
        let log = relay.log();
        let after = log.iter().filter(|(host, m)| *host && m.contains("\"state\"")).count();
        assert_eq!(before, after, "no state on time ticks");
        assert!(log.iter().any(|(host, m)| *host && m == r#"{"t":"ping"}"#), "heartbeat");
        assert!(log.iter().all(|(_, m)| !m.contains("ping") || m == r#"{"t":"ping"}"#));
        // a suggestion reaches the host, who queues it next
        g.handle("together_suggest", &json!({ "vid": "s0000000000", "title": "Sug" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| tog(h)["suggestions"].as_array().is_some_and(|s| s.len() == 1)));
        assert_eq!(tog(&h)["suggestions"][0]["from"], "Guest");
        h.handle("together_accept", &json!({ "vid": "s0000000000" })).0.unwrap();
        let ids: Vec<&str> = h.q.items.iter().map(video_id).collect();
        assert_eq!(ids, ["a0000000000", "b0000000000", "s0000000000"]);
        assert!(tog(&h)["suggestions"].as_array().unwrap().is_empty());
        // the guest leaves: its own queue is back
        g.handle("together_leave", &json!({})).0.unwrap();
        assert_eq!(tog(&g)["role"], "none");
        assert_eq!(g.parts().now["want"], "g0000000000");
        assert_eq!(video_id(&g.q.items[0]), "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.playing), "it was playing: it plays again");
        assert!(g.handle("next", &json!({})).0.is_ok(), "free again");
    }

    #[test]
    fn together_host_leaving_ends_the_guest_session() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000"], "g0000000000");
        g.handle("pause", &json!({})).0.unwrap_err();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000"));
        h.handle("together_leave", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.room.is_none()), "closed reaches the guest");
        assert!(!tog(&g)["status"].as_str().unwrap().is_empty(), "with a clear status");
        assert!(g.toast.is_some());
        assert_eq!(g.parts().now["want"], "g0000000000", "own queue back");
        // a guest cannot join a room with no host
        let (mut x, xr) = room_session(&relay);
        x.handle("together_join", &json!({ "code": "ZZZZZZ" })).0.unwrap();
        assert!(pump(&mut x, &xr, &|x| x.room.is_none()));
        assert_eq!(tog(&x)["status"], tr("Sala não encontrada"));
    }

    #[test]
    fn together_guest_never_skips_ads_and_catches_up() {
        let relay = MockRelay::start();
        // "AD..." ids play a 4 s ad first in the fake player; Skip is offered after 2 s
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["AD000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "AD000000000" && g.ad));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| !g.ad), "the ad plays out");
        assert!(!g.out.iter().any(|(_, v)| v["ev"] == "tui-skip"), "the guest never pressed Skip");
        // after the ad it catches up with the host (who skipped its own ad when offered)
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| g.playing && (g.t - h.t).abs() <= 2.5 && h.t > 3.0), "guest {} host {}", g.t, h.t);
    }

    #[test]
    fn together_guest_reconnects() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000" && tog(g)["connected"] == true));
        relay.drop_guests();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["connected"] == false), "loss noticed");
        assert!(!tog(&g)["last_error"].as_str().unwrap().is_empty());
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["connected"] == true && relay.guests() == 1), "back in the room");
        assert_eq!(tog(&g)["role"], "guest");
        h.handle("seek", &json!({ "t": 120 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.t >= 119.0), "still following");
    }

    /// The track playing on `s` ends by itself.
    fn end_track(s: &mut QueueSession) {
        s.started = None;
        let w = s.want.clone();
        s.on_player(json!({ "ev": "yt-state", "p": { "s": 0, "id": w } }));
    }

    fn vids(list: &Value) -> Vec<String> {
        list.as_array().map(|l| l.iter().map(|e| e["vid"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default()
    }

    #[test]
    fn together_v2_settings_sends_and_auto_play() {
        assert!(QueueSession::caps().contains(&"together_v2"));
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["connected"] == true && tog(g)["can_send"] == true));
        assert_eq!(tog(&g)["settings"], json!({ "mode": "host", "accept_sends": true, "auto_play": false }));
        // host-only commands
        assert!(g.handle("together_settings", &json!({ "accept_sends": false })).0.is_err());
        assert!(g.handle("together_queue_op", &json!({ "op": "clear" })).0.is_err());
        assert!(h.handle("together_settings", &json!({ "mode": "party" })).0.is_err());
        // sends off: broadcast to everyone, the guest's send button goes away
        h.handle("together_settings", &json!({ "accept_sends": false })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["accept_sends"] == false));
        assert_eq!(tog(&g)["can_send"], false);
        assert_eq!(tog(&h)["can_send"], true, "the host may always send");
        let err = g.handle("together_send", &json!({ "vid": "s0000000000", "title": "S" })).0.unwrap_err();
        assert_eq!(err, tr("A sala não está aceitando músicas"));
        // a stale guest is refused by the relay too, with a translated toast
        g.room.as_mut().unwrap().settings.accept_sends = true;
        g.toast = None;
        g.handle("together_send", &json!({ "vid": "s0000000000" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.toast.as_deref() == Some(tr("A sala não está aceitando músicas").as_str())));
        assert!(tog(&h)["suggestions"].as_array().unwrap().is_empty());
        // auto_play: a guest's song goes straight to the end of the host's queue
        h.handle("together_settings", &json!({ "accept_sends": true, "auto_play": true })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["auto_play"] == true && tog(g)["can_send"] == true));
        g.handle("together_send", &json!({ "vid": "t0000000000", "title": "Auto", "artist": "X", "dur": 200 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| h.q.items.len() == 2));
        assert_eq!(video_id(&h.q.items[1]), "t0000000000");
        assert_eq!(h.q.items[1]["duration"], "3:20");
        assert!(tog(&h)["suggestions"].as_array().unwrap().is_empty());
        // without auto_play: a suggestion everyone sees, with its sender; the host accepts it
        h.handle("together_settings", &json!({ "auto_play": false })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["auto_play"] == false));
        g.handle("together_send", &json!({ "vid": "u0000000000", "title": "Sug" })).0.unwrap();
        g.handle("together_suggest", &json!({ "vid": "v0000000000", "title": "Old" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| vids(&tog(g)["suggestions"]).len() == 2 && vids(&tog(h)["suggestions"]).len() == 2));
        assert_eq!(tog(&g)["suggestions"][0]["from"], "Guest");
        assert_eq!(tog(&g)["suggestions"][0]["by"], tog(&g)["me"]);
        let id = tog(&h)["suggestions"][0]["id"].clone();
        h.handle("together_accept", &json!({ "id": id })).0.unwrap();
        assert_eq!(video_id(&h.q.items[1]), "u0000000000", "played next");
        h.handle("together_dismiss", &json!({ "vid": "v0000000000" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["suggestions"]).is_empty()), "gone for everyone");
        // the host's own send in host mode goes to its own queue
        h.handle("together_send", &json!({ "vid": "w0000000000" })).0.unwrap();
        assert_eq!(video_id(h.q.items.last().unwrap()), "w0000000000");
        // out of a room there is nothing to send to
        g.handle("together_leave", &json!({})).0.unwrap();
        assert_eq!(tog(&g)["can_send"], false);
        assert!(g.handle("together_send", &json!({ "vid": "x0000000000" })).0.is_err());
    }

    #[test]
    fn together_v2_requests_mode_plays_arrival_order() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000" && tog(g)["can_send"] == true));
        h.handle("together_settings", &json!({ "mode": "requests" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "requests"));
        // two senders, in arrival order
        g.handle("together_send", &json!({ "vid": "r1000000000", "title": "One" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| vids(&tog(h)["room_queue"]).len() == 1));
        h.handle("together_send", &json!({ "vid": "r2000000000", "title": "Two" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| vids(&tog(h)["room_queue"]).len() == 2 && vids(&tog(g)["room_queue"]).len() == 2));
        assert_eq!(vids(&tog(&g)["room_queue"]), ["r1000000000", "r2000000000"]);
        assert_eq!(tog(&g)["room_queue"][0]["from"], "Guest");
        assert_eq!(tog(&g)["room_queue"][1]["from"], "Host");
        assert!(g.handle("together_queue_op", &json!({ "op": "remove", "id": tog(&g)["room_queue"][0]["id"] })).0.is_err(), "host only");
        // the host's own track plays out, then the room queue takes over (the guest follows)
        assert_eq!(h.want, "a0000000000");
        end_track(&mut h);
        assert_eq!(h.want, "r1000000000", "head of the room queue, not the host's own next");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "r1000000000" && vids(&tog(g)["room_queue"]) == ["r2000000000"]));
        // host edits: move and remove
        g.handle("together_send", &json!({ "vid": "r3000000000" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| vids(&tog(h)["room_queue"]).len() == 2));
        let id3 = tog(&h)["room_queue"][1]["id"].clone();
        let id2 = tog(&h)["room_queue"][0]["id"].clone();
        h.handle("together_queue_op", &json!({ "op": "move", "id": id3, "to": 0 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]) == ["r3000000000", "r2000000000"]));
        h.handle("together_queue_op", &json!({ "op": "remove", "id": id2 })).0.unwrap();
        assert!(h.handle("together_queue_op", &json!({ "op": "remove", "id": "nope" })).0.is_err());
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]) == ["r3000000000"]));
        // `next` by hand takes the next room song too
        h.handle("next", &json!({})).0.unwrap();
        assert_eq!(h.want, "r3000000000");
        assert!(h.handle("next", &json!({})).0.is_err(), "room queue empty");
        // queue ran out: nothing plays until someone sends, then it starts by itself
        end_track(&mut h);
        assert!(h.ended);
        g.handle("together_send", &json!({ "vid": "r4000000000" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "r4000000000" && g.want == "r4000000000"));
        // clear
        g.handle("together_send", &json!({ "vid": "r5000000000" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| vids(&tog(h)["room_queue"]).len() == 1));
        h.handle("together_queue_op", &json!({ "op": "clear" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]).is_empty()));
        // back to host mode: the host's own queue again
        h.handle("together_settings", &json!({ "mode": "host" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "host"));
        let sent = relay.log().iter().filter(|(host, m)| *host && m.contains("\"pop\"")).count();
        assert_eq!(sent, 3, "one pop per room song played (r1, r3, r4)");
    }

    fn qitem(s: &QueueSession, v: &str) -> Value {
        s.q.items.iter().find(|x| video_id(x) == v).cloned().unwrap()
    }

    fn qvids(s: &QueueSession) -> Vec<String> {
        s.q.items.iter().map(|x| video_id(x).to_string()).collect()
    }

    #[test]
    fn together_v3_guest_sees_the_host_upcoming() {
        assert!(QueueSession::caps().contains(&"together_v3"));
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000", "c0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000" && vids(&tog(g)["host_upcoming"]) == ["a0000000000", "b0000000000", "c0000000000"]), "upcoming shared");
        assert_eq!((tog(&g)["host_cur"].clone(), tog(&g)["host_at"].clone()), (json!(0), json!(0)), "the window: the current one first");
        assert_eq!(tog(&g)["my_role"], "guest");
        assert_eq!(tog(&g)["can_control"], false);
        assert_eq!(tog(&h)["my_role"], "host");
        assert_eq!(tog(&h)["can_control"], true);
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| qvids(g) == ["a0000000000", "b0000000000", "c0000000000"]), "guest queue: current + host's next");
        assert!(g.handle("queue_remove", &json!({ "i": 1 })).0.is_err(), "read-only");
        // the host edits its queue: shared once it settles (debounced), not per edit
        h.handle("queue_add", &json!({ "x": song("d0000000000") })).0.unwrap();
        h.handle("queue_remove", &json!({ "i": 1 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| qvids(g) == ["a0000000000", "c0000000000", "d0000000000"]));
        let ups = relay.log().iter().filter(|(host, m)| *host && m.contains("\"upcoming\"")).count();
        assert_eq!(ups, 2, "one upcoming per settled change");
        // the host moves on: the guest's list follows
        h.handle("next", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "c0000000000" && qvids(g) == ["a0000000000", "c0000000000", "d0000000000"] && g.q.idx == Some(1)));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["host_cur"] == 1), "the played track stays in the window");
        assert_eq!(vids(&tog(&g)["host_upcoming"]), ["a0000000000", "c0000000000", "d0000000000"]);
    }

    #[test]
    fn together_v4_window_and_jump() {
        assert!(QueueSession::caps().contains(&"together_v4"));
        let relay = MockRelay::start();
        let ids: Vec<String> = (0..20).map(|i| format!("a{i:010}")).collect();
        let refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &refs, "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| g.want == "a0000000000" && tog(h)["members"].as_array().is_some_and(|m| m.len() == 2)));
        // the host is far into its queue: 10 played, the current one, the rest
        h.handle("play_index", &json!({ "i": 14 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000014" && tog(g)["host_cur"] == 10));
        let t = tog(&g);
        assert_eq!((t["host_at"].clone(), t["host_upcoming"].as_array().unwrap().len()), (json!(4), 16));
        assert_eq!(t["host_upcoming"][0]["vid"], "a0000000004");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.q.items.len() == 16 && g.q.idx == Some(10)), "the guest's queue is the host's window");
        assert!(g.handle("play_index", &json!({ "i": 12 })).0.is_err(), "a plain guest cannot pick");
        // a plain guest cannot jump
        assert!(g.handle("together_jump", &json!({ "vid": "a0000000016" })).0.is_err());
        let want = h.want.clone();
        g.room.as_ref().unwrap().link.as_ref().unwrap().send(&json!({ "t": "ctl", "op": "jump", "vid": "a0000000016" }));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.toast.as_deref().is_some_and(|t| t.contains("DJ"))), "refused");
        assert_eq!(h.want, want);
        // a DJ jumps to a track of the host's queue (forward first, else a played one)
        let gid = tog(&g)["me"].clone();
        h.handle("together_dj", &json!({ "id": gid, "on": true })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["my_role"] == "dj" && tog(g)["can_control"] == true));
        assert!(g.handle("together_jump", &json!({ "vid": "bad" })).0.is_err());
        g.handle("together_jump", &json!({ "vid": "a0000000017" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "a0000000017" && g.want == "a0000000017" && h.q.idx == Some(17)));
        g.handle("together_jump", &json!({ "vid": "a0000000009" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.q.idx == Some(9) && g.want == "a0000000009"));
        // a DJ's play_index on its mirrored queue is a jump too
        let i = g.q.items.iter().position(|x| x["videoId"] == "a0000000012").unwrap();
        g.handle("play_index", &json!({ "i": i })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.q.idx == Some(12) && g.want == "a0000000012"));
        g.handle("together_jump", &json!({ "vid": "a0000000009" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.q.idx == Some(9) && g.want == "a0000000009" && tog(g)["host_cur"] == 9));
        assert!(h.handle("together_jump", &json!({ "vid": "z0000000000" })).0.is_err(), "not in the queue");
        // requests mode: the DJ plays a room queue entry now, taken out of the room queue
        h.handle("together_settings", &json!({ "mode": "requests" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "requests"));
        for v in ["r1000000000", "r2000000000", "r3000000000"] {
            g.handle("together_send", &json!({ "vid": v })).0.unwrap();
        }
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]).len() == 3));
        let id2 = tog(&g)["room_queue"][1]["id"].clone();
        g.handle("together_jump", &json!({ "vid": "r2000000000", "id": id2 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "r2000000000" && g.want == "r2000000000"
            && vids(&tog(g)["room_queue"]) == ["r1000000000", "r3000000000"]));
        // the host clicks a room queue entry: played now too
        let id3 = tog(&h)["room_queue"][1]["id"].clone();
        h.handle("together_jump", &json!({ "vid": "r3000000000", "id": id3 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "r3000000000" && g.want == "r3000000000" && vids(&tog(g)["room_queue"]) == ["r1000000000"]));
        assert!(h.handle("together_jump", &json!({ "vid": "r3000000000", "id": "gone" })).0.is_err());
    }

    #[test]
    fn together_v3_dj_controls_through_the_host() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000", "c0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| g.want == "a0000000000" && tog(h)["members"].as_array().is_some_and(|m| m.len() == 2)));
        let gid = tog(&g)["me"].clone();
        // not a DJ: blocked
        assert!(g.handle("next", &json!({})).0.is_err());
        assert!(g.handle("together_dj", &json!({ "id": gid, "on": true })).0.is_err(), "host only");
        assert!(h.handle("together_dj", &json!({ "id": "nobody", "on": true })).0.is_err());
        h.handle("together_dj", &json!({ "id": gid, "on": true })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["my_role"] == "dj" && tog(g)["can_control"] == true));
        // next: run by the host, followed by everyone
        g.handle("next", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "b0000000000" && g.want == "b0000000000"));
        // pause / toggle
        g.handle("pause", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| !h.playing && !g.playing));
        g.handle("toggle", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| h.playing));
        // add: straight to the host's queue (not a suggestion)
        g.handle("queue_add", &json!({ "x": song("d0000000000") })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| qvids(h).contains(&"d0000000000".to_string())));
        g.handle("together_send", &json!({ "vid": "e0000000000", "title": "E" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| qvids(h).contains(&"e0000000000".to_string())));
        assert!(tog(&h)["suggestions"].as_array().unwrap().is_empty(), "no suggestion step for a DJ");
        // requests mode: room queue edits run by the host
        h.handle("together_settings", &json!({ "mode": "requests", "accept_sends": false })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "requests"));
        g.handle("together_send", &json!({ "vid": "r1000000000" })).0.unwrap();
        g.handle("queue_add", &json!({ "x": song("r2000000000") })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| vids(&tog(h)["room_queue"]) == ["r1000000000", "r2000000000"]), "a DJ sends even with sends off");
        let id2 = tog(&g)["room_queue"][1]["id"].clone();
        g.handle("together_queue_op", &json!({ "op": "move", "id": id2, "to": 0 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]) == ["r2000000000", "r1000000000"]));
        let id1 = tog(&g)["room_queue"][1]["id"].clone();
        g.handle("together_queue_op", &json!({ "op": "remove", "id": id1 })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]) == ["r2000000000"]));
        // revoked: blocked again, and the relay drops anything sent anyway
        h.handle("together_dj", &json!({ "id": gid, "on": false })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["my_role"] == "guest"));
        assert!(g.handle("next", &json!({})).0.is_err());
        assert!(g.handle("together_queue_op", &json!({ "op": "clear" })).0.is_err());
        let want = h.want.clone();
        g.room.as_ref().unwrap().link.as_ref().unwrap().send(&json!({ "t": "ctl", "op": "next" }));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.toast.as_deref().is_some_and(|t| t.contains("DJ"))), "refused");
        assert_eq!(h.want, want, "a non-DJ ctl changes nothing");
    }

    #[test]
    fn together_v5_who_added_host_queue_items() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| g.want == "a0000000000" && tog(h)["members"].as_array().is_some_and(|m| m.len() == 2)));
        let (hid, gid) = (tog(&h)["me"].clone(), tog(&g)["me"].clone());
        let item = |s: &QueueSession, v: &str| s.q.items.iter().find(|x| video_id(x) == v).cloned().unwrap();
        // items queued before: no stamp
        assert!(item(&h, "a0000000000").get("by").is_none());
        // the host's own additions (a front end's queue_add, its "send" in host mode)
        h.handle("queue_add", &json!({ "x": song("d0000000000") })).0.unwrap();
        h.handle("together_send", &json!({ "vid": "e0000000000", "title": "E", "artist": "Art" })).0.unwrap();
        let (d, e) = (item(&h, "d0000000000"), item(&h, "e0000000000"));
        assert_eq!((d["by"].clone(), d["from"].clone()), (hid.clone(), json!("Host")));
        assert_eq!((e["by"].clone(), e["from"].clone(), e["artist"].clone(), e["kind"].clone()), (hid.clone(), json!("Host"), json!("Art"), json!("song")));
        // a DJ's add, run by the host: the DJ's stamp
        h.handle("together_dj", &json!({ "id": gid, "on": true })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["my_role"] == "dj"));
        g.handle("queue_add", &json!({ "x": song("f0000000000") })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| qvids(h).contains(&"f0000000000".to_string())));
        let f = item(&h, "f0000000000");
        assert_eq!((f["by"].clone(), f["from"].clone()), (gid.clone(), json!("Guest")));
        // the guest's copy of the host's window carries them
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["host_upcoming"]).len() == 5), "window shared");
        let up = tog(&g)["host_upcoming"].as_array().cloned().unwrap();
        let by: Vec<(Value, Value)> = up.iter().map(|x| (x["by"].clone(), x["from"].clone())).collect();
        assert_eq!(by[0], (Value::Null, Value::Null), "an unstamped item");
        assert_eq!(by[2], (hid.clone(), json!("Host")));
        assert_eq!(by[4], (gid, json!("Guest")));
        // outside a room: nothing stamped
        h.handle("together_leave", &json!({})).0.unwrap();
        h.handle("queue_add", &json!({ "x": song("h0000000000") })).0.unwrap();
        assert!(item(&h, "h0000000000").get("by").is_none());
    }

    #[test]
    fn together_v3_host_pick_in_requests_mode() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000" && tog(g)["can_send"] == true));
        h.handle("together_settings", &json!({ "mode": "requests" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "requests"));
        // a plain play would bypass the room queue: the front end must ask
        assert_eq!(h.handle("play_tracks", &json!({ "tracks": [song("p0000000000")] })).0.unwrap_err(), "room_pick_needed");
        assert_eq!(h.handle("play_list", &json!({ "x": { "playlistId": "PL1" } })).0.unwrap_err(), "room_pick_needed");
        assert_eq!(h.want, "a0000000000");
        // "queue": to the room queue, the playing song goes on
        h.handle("together_host_pick", &json!({ "x": song("p0000000000"), "how": "queue" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]) == ["p0000000000"]));
        assert_eq!(h.want, "a0000000000");
        // a list's tracks (fetched) go in order
        h.on_fetched(Fetch::PickList { x: json!({ "playlistId": "PL1" }), how: "queue".into() }, Ok(json!({ "queue": [song("l1000000000"), song("l2000000000")] })));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| vids(&tog(g)["room_queue"]) == ["p0000000000", "l1000000000", "l2000000000"]));
        // "now": plays at once
        h.handle("together_host_pick", &json!({ "x": song("n0000000000"), "how": "now" })).0.unwrap();
        assert_eq!(h.want, "n0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "n0000000000"));
        assert!(h.handle("together_host_pick", &json!({ "x": song("n0000000000"), "how": "later" })).0.is_err());
        assert!(g.handle("together_host_pick", &json!({ "x": song("n0000000000"), "how": "now" })).0.is_err(), "host or DJ only");
        // "now" with the click's own list: requests mode plays just the song
        h.handle("together_host_pick", &json!({ "x": song("m0000000000"), "how": "now", "cmd": "play_tracks",
            "args": { "tracks": [song("o0000000000"), song("m0000000000")], "i": 1 } })).0.unwrap();
        assert_eq!((h.want.as_str(), h.q.items.len()), ("m0000000000", 1));
    }

    #[test]
    fn together_host_pick_in_host_mode() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000"));
        // a song or a list click asks first; the queue row (play_index) does not
        assert_eq!(h.handle("play_tracks", &json!({ "tracks": [song("p0000000000")] })).0.unwrap_err(), "room_pick_needed");
        assert_eq!(h.handle("play_list", &json!({ "x": { "playlistId": "PL1" } })).0.unwrap_err(), "room_pick_needed");
        assert_eq!(h.want, "a0000000000");
        // "next": right after the current track; "queue": at the end (both stamped)
        h.handle("together_host_pick", &json!({ "x": song("n0000000000"), "how": "next" })).0.unwrap();
        h.handle("together_host_pick", &json!({ "x": song("q0000000000"), "how": "queue" })).0.unwrap();
        assert_eq!(qvids(&h), ["a0000000000", "n0000000000", "b0000000000", "q0000000000"]);
        assert_eq!(h.want, "a0000000000");
        assert_eq!(qitem(&h, "n0000000000")["from"], "Host");
        // a list: its tracks (fetched), "next" keeps their order after the current track
        h.on_fetched(Fetch::PickList { x: json!({ "playlistId": "PL1" }), how: "next".into() }, Ok(json!({ "queue": [song("l1000000000"), song("l2000000000")] })));
        assert_eq!(qvids(&h)[1..3], ["l1000000000", "l2000000000"]);
        let many: Vec<Value> = (0..60).map(|i| song(&format!("m{i:010}"))).collect();
        let before = h.q.items.len();
        h.on_fetched(Fetch::PickList { x: json!({ "playlistId": "PL2" }), how: "queue".into() }, Ok(json!({ "queue": many })));
        assert_eq!(h.q.items.len(), before + ROOM_PICK_MAX, "capped");
        assert_eq!(qvids(&h).last().unwrap(), &format!("m{:010}", ROOM_PICK_MAX - 1));
        // "now": the click's own command, the whole list from the clicked song; everyone follows
        h.handle("together_host_pick", &json!({ "x": song("y0000000000"), "how": "now", "cmd": "play_tracks",
            "args": { "tracks": [song("x0000000000"), song("y0000000000"), song("z0000000000")], "i": 1 } })).0.unwrap();
        assert_eq!(qvids(&h), ["x0000000000", "y0000000000", "z0000000000"]);
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "y0000000000" && g.want == "y0000000000"));
        // outside a room: plain plays again
        h.handle("together_leave", &json!({})).0.unwrap();
        h.handle("play_tracks", &json!({ "tracks": [song("w0000000000")] })).0.unwrap();
        assert_eq!(h.want, "w0000000000");
    }

    #[test]
    fn together_dj_pick_goes_through_the_host() {
        let relay = MockRelay::start();
        let (mut h, hr, mut g, gr) = host_and_guest(&relay, &["a0000000000", "b0000000000"], "g0000000000");
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| g.want == "a0000000000" && tog(h)["members"].as_array().is_some_and(|m| m.len() == 2)));
        // a plain guest: still refused (it sends / suggests instead)
        assert_ne!(g.handle("play_tracks", &json!({ "tracks": [song("p0000000000")] })).0.unwrap_err(), "room_pick_needed");
        assert!(g.handle("together_host_pick", &json!({ "x": song("p0000000000"), "how": "queue" })).0.is_err());
        let gid = tog(&g)["me"].clone();
        h.handle("together_dj", &json!({ "id": gid, "on": true })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["my_role"] == "dj" && tog(g)["can_control"] == true));
        // a DJ is asked too
        assert_eq!(g.handle("play_tracks", &json!({ "tracks": [song("p0000000000")] })).0.unwrap_err(), "room_pick_needed");
        assert_eq!(g.handle("play_list", &json!({ "x": { "playlistId": "PL1" } })).0.unwrap_err(), "room_pick_needed");
        // "queue" / "next": ctl add (next flag) run by the host
        g.handle("together_host_pick", &json!({ "x": song("q0000000000"), "how": "queue" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| qvids(h).last().map(String::as_str) == Some("q0000000000")));
        g.handle("together_host_pick", &json!({ "x": song("n0000000000"), "how": "next" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| qvids(h).get(1).map(String::as_str) == Some("n0000000000")));
        assert_eq!(qitem(&h, "n0000000000")["from"], "Guest");
        // "now": added, then the host jumps to it; everyone follows
        g.handle("together_host_pick", &json!({ "x": song("k0000000000"), "how": "now" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "k0000000000" && g.want == "k0000000000"));
        // a list: its tracks added through the host, "now" jumps to the first
        g.on_fetched(Fetch::PickList { x: json!({ "playlistId": "PL1" }), how: "now".into() }, Ok(json!({ "queue": [song("l1000000000"), song("l2000000000")] })));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "l1000000000" && g.want == "l1000000000" && qvids(h).contains(&"l2000000000".to_string())));
        // requests mode: into the room queue
        h.handle("together_settings", &json!({ "mode": "requests" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "requests"));
        g.handle("together_host_pick", &json!({ "x": song("r1000000000"), "how": "queue" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| vids(&tog(h)["room_queue"]) == ["r1000000000"]));
    }

    /// Against the deployed relay (network), or the one in `YTUNE_TEST_RELAY` (a local `wrangler
    /// dev`): a host room, a guest in it, and a requests-mode song.
    #[test]
    #[ignore]
    fn together_real_relay() {
        let (mut h, hr) = session();
        let (mut g, gr) = session();
        if let Ok(u) = std::env::var("YTUNE_TEST_RELAY") {
            h.cfg.together_relay = u.clone();
            g.cfg.together_relay = u;
        }
        h.handle("play_tracks", &json!({ "tracks": [song("a0000000000")] })).0.unwrap();
        h.handle("together_create", &json!({ "name": "test host" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| tog(h)["connected"] == true), "{}", tog(&h));
        let code = tog(&h)["code"].as_str().unwrap().to_string();
        g.handle("together_join", &json!({ "code": code, "name": "test guest" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.want == "a0000000000"), "{}", tog(&g));
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.room.as_ref().is_some_and(|r| r.offset.is_some())), "clock offset measured");
        h.handle("together_settings", &json!({ "mode": "requests" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| tog(g)["settings"]["mode"] == "requests"), "{}", tog(&g));
        g.handle("together_send", &json!({ "vid": "r1000000000", "title": "One" })).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, _| vids(&tog(h)["room_queue"]).len() == 1), "{}", tog(&h));
        end_track(&mut h);
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|h, g| h.want == "r1000000000" && g.want == "r1000000000" && vids(&tog(g)["room_queue"]).is_empty()));
        h.handle("together_leave", &json!({})).0.unwrap();
        assert!(pump2(&mut h, &hr, &mut g, &gr, &|_, g| g.room.is_none()));
    }
}
