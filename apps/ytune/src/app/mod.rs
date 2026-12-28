// Application state and actions: pages (home/search), queue + radio, player bridge events, themes,
// tray, settings, and the --script test driver. Everything here runs on the Slint/winit thread;
// network work runs on short-lived threads and hops back with `invoke_from_event_loop`.
use crate::covers::{Buf, Covers};
use crate::discord::{self, Discord, Presence};
use crate::hotkeys as hk;
use crate::innertube::Api;
use crate::log::{arg, log};
use crate::player::{self as pl, Login, Player, Probe};
use ytune_core::player::PlayerBackend;
use ytune_core::item::{art_thumb, is_video, song_sub};
use crate::theme::{self, PRESETS};
use crate::mini::Mini;
use crate::i18n::{tr, trf};
use crate::tray::{Tray, TrayCmd};
use crate::{AppWindow, Item, LyricLine, Shelf, Theme, ThemeOpt};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

mod pages;
mod links;
mod detail;
mod library;
mod local;
mod lyrics;
mod queue;
mod queue_edit;
mod control;
mod bridge;
mod mini;
mod presence;
mod scrobble;
mod bot_sync;
mod like;
mod account;
mod prefs;
mod covers;
mod window;
mod updates;
mod script;
pub mod service;
pub mod together;
mod save;
mod news;
mod extensions;
mod instance;
mod diag;
use crate::os::{autostart_on, compact_heap_soon, data_dir, set_autostart, set_clipboard};

use script::run_script;

// Test-script-only knobs: theme fade length and a visual-only fake "skip offered" (never skips).
static FADE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(350);
static FAKE_SKIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FAKE_MINI_AD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub const APP_ID: &str = "io.github.netottt.ytune-lite";

// Logical cover sizes (one decoded buffer per size class).
const CARD: f32 = 148.0;
const ROW: f32 = 44.0;
const BAR: f32 = 62.0;
const BIG: f32 = 900.0;   // Now Playing cover can grow up to 900 px
const AVATAR: f32 = 40.0;
const HEAD: f32 = 200.0;
const MINI: f32 = 80.0;
/// Page indexes (AppWindow.page).
const HOME: i32 = 0;
const SEARCH: i32 = 1;
const LIBRARY: i32 = 3;
const DETAIL: i32 = 4;
/// the "Ouvir junto" page
const TOGETHER: i32 = 5;
const SEARCH_FILTERS: [(&str, &str); 6] =
    [("", "Resultados"), ("songs", "Músicas"), ("videos", "Vídeos"), ("albums", "Álbuns"), ("artists", "Artistas"), ("playlists", "Playlists")];
/// Library tabs: browse id, shown as a card grid (else rows).
const LIB_TABS: [(&str, bool); 5] = [
    ("FEmusic_liked_playlists", true),
    ("VLLM", false),
    ("FEmusic_liked_albums", true),
    ("FEmusic_library_corpus_artists", false),
    ("FEmusic_history", false),
];
// Lyric line heights in the Slint list (keep in sync with app.slint).
const LYR_LINE: f32 = 52.0;
const LYR_GAP: f32 = 18.0;
const LYR_PAD: f32 = 22.0;
/// Shortcut rows, in hotkeys::ACTIONS order (for "already the shortcut of ...").
const HK_LABELS: [&str; 4] = ["Tocar / pausar", "Próxima faixa", "Faixa anterior", "Curtir"];

thread_local! {
    /// The running update check was started in the background (no message unless something is found).
    static AUTO_CHECK: Cell<bool> = const { Cell::new(false) };
}

thread_local! { static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) }; }

/// Runs `f` with the app on the UI thread (no-op after shutdown).
pub fn with_app(f: impl FnOnce(&Rc<App>)) {
    let a = APP.with(|a| a.borrow().clone());
    if let Some(a) = a {
        f(&a)
    }
}

/// Runs `work` on a thread, then `done` on the UI thread with the app.
fn bg<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&Rc<App>, T) + Send + 'static) {
    std::thread::spawn(move || {
        let r = work();
        let _ = slint::invoke_from_event_loop(move || with_app(|a| done(a, r)));
    });
}

fn s(v: &Value) -> SharedString {
    v.as_str().unwrap_or("").into()
}

fn fmt_t(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}


/// Row subtitle: artist plus the album (songs) or the views/plays line (videos, top results).
fn row_sub(x: &Value) -> String {
    let mut parts = vec![song_sub(x)];
    let extra = if is_video(x) { x["info"].as_str() } else { x["album"].as_str().or(x["info"].as_str()) };
    if let Some(e) = extra {
        if !parts.contains(&e.to_string()) {
            parts.push(e.to_string());
        }
    }
    parts.retain(|p| !p.trim().is_empty());
    parts.join(" • ")
}

/// Search "Tudo": YouTube Music answers with a top-result card and then one flat list (each item in
/// its own section). Split it into labelled sections, in YouTube Music's own order inside each one.
fn group_all(shelves: Vec<Value>) -> Vec<Value> {
    const SECTIONS: [(&str, bool); 7] = [
        ("Músicas", true), ("Vídeos", true), ("Álbuns", false), ("Artistas", false), ("Playlists", false),
        ("Episódios e podcasts", true), ("Perfis", false),
    ];
    let mut seen = HashSet::new();
    let mut fresh = |x: &Value| {
        let k = x["videoId"].as_str().or(x["browseId"].as_str()).unwrap_or("").to_string();
        !k.is_empty() && seen.insert(k)
    };
    let mut out = Vec::new();
    let mut groups: Vec<Vec<Value>> = vec![vec![]; SECTIONS.len()];
    for sh in shelves {
        let items = sh["items"].as_array().cloned().unwrap_or_default();
        if sh["card"] == true && out.is_empty() {
            let top: Vec<Value> = items.into_iter().filter(|x| fresh(x)).collect();
            if !top.is_empty() {
                out.push(json!({ "title": tr("Melhor resultado"), "type": "rows", "items": top }));
            }
            continue;
        }
        for x in items {
            if !fresh(&x) {
                continue;
            }
            let g = match x["type"].as_str().unwrap_or("") {
                "Música" | "Song" | "Canção" | "Canción" | "Titel" | "Lied" | "Titre" | "Chanson" | "Brano" | "歌曲" | "曲" => 0,
                "Vídeo" | "Video" | "Vidéo" | "视频" | "動画" => 1,
                "Álbum" | "Album" | "Single" | "EP" | "Audiobook" | "Audiolivro" | "Sencillo" | "Singolo" | "Hörbuch"
                | "Audiolibro" | "Livre audio" | "专辑" | "单曲" | "有声读物" | "アルバム" | "シングル" | "オーディオブック" => 2,
                "Artista" | "Artist" | "Künstler" | "Artiste" | "艺人" | "アーティスト" => 3,
                "Playlist" | "Lista de reproducción" | "播放列表" | "プレイリスト" => 4,
                "Episódio" | "Episode" | "Podcast" | "Episodio" | "Pódcast" | "Folge" | "Épisode" | "播客" | "单集" | "ポッドキャスト" | "エピソード" => 5,
                "Perfil" | "Profile" | "Profil" | "Profilo" | "个人资料" | "プロフィール" => 6,
                _ => match x["kind"].as_str().unwrap_or("") {
                    "song" if is_video(&x) => 1,
                    "song" => 0,
                    "album" => 2,
                    "artist" => 3,
                    "playlist" => 4,
                    _ => 5,
                },
            };
            groups[g].push(x);
        }
    }
    for (g, (title, rows)) in groups.into_iter().zip(SECTIONS) {
        if !g.is_empty() {
            out.push(json!({ "title": tr(title), "type": if rows { "rows" } else { "cards" }, "items": g }));
        }
    }
    out
}

/// Small xorshift shuffle (no extra crate): order only has to look random.
fn shuffle<T>(v: &mut [T]) {
    let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

/// Where "Voltar" goes.
#[derive(Clone, Debug)]
enum Loc {
    Page(i32),
    Detail(Value),
}

/// Lyrics of the current track: None = not fetched yet.
#[derive(Default)]
struct Lyr {
    vid: String,
    /// [{t, ms}] as returned; synced when every line has `ms`.
    lines: Vec<Value>,
    synced: bool,
    cur: i32,
}

/// Dedupe key: title without "(Official Video)" style tags + first artist, alphanumerics only.
fn norm_key(x: &Value) -> String {
    let mut t = String::new();
    let mut depth = 0;
    for c in x["title"].as_str().unwrap_or("").to_lowercase().chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => t.push(c),
            _ => {}
        }
    }
    // "Artist - Title" uploads: keep the part after the dash.
    if let Some((_, b)) = t.split_once(" - ") {
        t = b.to_string();
    }
    for w in ["official music video", "official video", "clipe oficial", "videoclipe", "lyric video", "official audio", "ao vivo"] {
        t = t.replace(w, "");
    }
    let a = song_sub(x).to_lowercase();
    let a = a.split([',', '&', '•']).next().unwrap_or("").to_string();
    let keep = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    format!("{}|{}", keep(&t), keep(&a))
}



/// Short message for a failed like/dislike (401 = not signed in).
fn rate_error(e: &str, dislike: bool) -> String {
    let l = e.to_lowercase();
    // Whole sentences per action: the verb does not slot in the same way in every language.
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

fn kind_label(kind: &str, artist: bool) -> String {
    if artist {
        return tr("ARTISTA");
    }
    match kind {
        "album" => tr("ÁLBUM"),
        "playlist" => tr("PLAYLIST"),
        _ => String::new(),
    }
}

/// Library page shelves: grids (playlists, albums) become one wrapped card grid; lists (liked songs,
/// artists, history by day) stay rows. The "new playlist" tile has no target and is dropped.
fn library_shelves(pg: &Value, grid: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for sh in pg["shelves"].as_array().into_iter().flatten() {
        let items: Vec<Value> = sh["items"].as_array().into_iter().flatten().filter(|x| x["browseId"].is_string() || x["videoId"].is_string()).cloned().collect();
        if items.is_empty() {
            continue;
        }
        out.push(json!({ "title": sh["title"], "type": if grid { "grid" } else { "rows" }, "items": items,
            "continuation": sh["continuation"], "more": true }));
    }
    out
}

/// One page of shelves (home or search): the Slint model plus the raw items behind it.
struct Page {
    model: Rc<VecModel<Shelf>>,
    items: RefCell<Vec<Rc<VecModel<Item>>>>,
    data: RefCell<Vec<Value>>,
    /// Bumped on every refill, so a late "Mostrar mais" answer for old content is dropped.
    gen: Cell<u64>,
}

impl Page {
    fn new() -> Self {
        Page { model: Rc::new(VecModel::default()), items: RefCell::new(vec![]), data: RefCell::new(vec![]), gen: Cell::new(0) }
    }
}

#[derive(Default)]
struct St {
    queue: Vec<Value>,
    idx: Option<usize>,
    cont: Option<String>,
    loading_more: bool,
    /// Video the player should be on (used to re-sync after the page loads).
    want: String,
    ended_for: String,
    dur: f64,
    t: f64,
    playing: bool,
    /// When `t` was last reported (for the synced lyrics clock between the 1 s ticks).
    t_at: Option<Instant>,
    /// Seek just sent: (target seconds, when). Stale player ticks are ignored until it lands.
    seek_hold: Option<(f64, Instant)>,
    ad: bool,
    theme: usize,
    cover_accents: Option<[u32; 3]>,
    /// Liked badge "follow the music" picked from the playing cover.
    badge_auto: usize,
    /// Accents of the album / playlist / artist page being viewed ("follow the cover" uses them there).
    detail_accents: Option<[u32; 3]>,
    /// Palette currently on screen (interpolated during a transition) and the one being animated to.
    shown: Option<theme::Palette>,
    target: Option<[u32; 3]>,
    volume: f32,
    filter: i32,
    query: String,
    /// Bumped on every new queue so late radio answers for an old track are dropped.
    gen: u64,
    /// like | dislike | none, for the current track (from `next` for a radio seed, else local).
    rating: String,
    /// Disliked tracks: never queued again.
    banned: HashSet<String>,
    /// Video ids the service found labelled "made with AI" (badged "IA").
    ai_ids: HashSet<String>,
    /// "Detectar músicas feitas com IA (alpha)": off = no "IA" badge anywhere.
    ai_scan: bool,
    prefer_video: bool,
    logged: bool,
    lib_tab: usize,
    /// Library: the tab's shelves as loaded (the page shows them through `lib_query`, the
    /// Playlists tab's search)
    lib_all: Vec<Value>,
    lib_query: String,
    /// Library > Locais: the service's music folders (shared with the TUI), their scanned songs
    /// (None: not scanned since they changed) and the folder shown (None: every folder)
    local_dirs: Vec<String>,
    local_songs: Option<ytune_service::local::Songs>,
    local_scope: Option<usize>,
    /// Last presence sent to the Discord worker.
    presence: Option<Presence>,
    /// Queue modes: shuffle (with the order to restore) and repeat 0 off / 1 all / 2 one.
    shuffle: bool,
    unshuffled: Option<Vec<Value>>,
    /// When the current track was (re)started: end reports right after it are late ones.
    started: Option<Instant>,
    repeat: u8,
}

pub struct App {
    pub ui: AppWindow,
    api: Api,
    covers: Covers,
    player: RefCell<Option<Rc<dyn PlayerBackend>>>,
    tray: RefCell<Option<Tray>>,
    home: Page,
    search: Page,
    library: Page,
    detail: Page,
    /// Current album/playlist/artist page: {id, kind, title, header, tracks (shelf index or -1)}.
    detail_meta: RefCell<Value>,
    nav: RefCell<Vec<Loc>>,
    lyr: RefCell<Lyr>,
    lyrics_model: Rc<VecModel<LyricLine>>,
    lyr_timer: Timer,
    queue_model: Rc<VecModel<Item>>,
    st: RefCell<St>,
    scale: Cell<f32>,
    /// Debounce for search suggestions and a counter so late answers for old text are dropped.
    sugg_timer: Timer,
    sugg_gen: Cell<u64>,
    /// Cover side in the tray mini player (it is resizable; the picture is rendered at exactly this).
    mini_l: Cell<f32>,
    /// Cover side of the cards on Home / Search / Library (card size setting), in logical px.
    card_l: Cell<f32>,
    /// Logical size the Now Playing cover is drawn at: the picture is resized to exactly this
    /// (with Lanczos) so the renderer never scales it.
    big_l: Cell<f32>,
    on_msg: RefCell<Option<Rc<dyn Fn(Value)>>>,
    fade: Timer,
    toast_t: Timer,
    /// Local mode, or client mode fallen back to the in-process player: in client mode the
    /// service runs Discord, scrobbling and the media controls.
    discord: RefCell<Option<Discord>>,
    /// The system media controls are ours (local mode or fallback).
    media_on: Cell<bool>,
    /// Fallback: looks every so often for a service that came back (`App::watch_service`).
    svc_watch: Timer,
    /// Fallback: the service answers again; the app hands back at the next track or when idle.
    svc_back: Cell<bool>,
    /// Handed back while idle: an empty service queue takes the app's (once).
    svc_adopt: Cell<bool>,
    /// The service went away while playing this app's queue: the commands that hand it back,
    /// sent only if the service that answers next comes back empty (one that resumed a hand-over
    /// already has it).
    svc_resume: RefCell<Vec<(&'static str, Value)>>,
    scrobbler: RefCell<Option<ytune_core::scrobble::Scrobbler>>,
    /// Client mode: the service link behind `player` (service commands, queue mirror).
    link: RefCell<Option<Rc<ytune_service::remote::RemotePlayer>>>,
    /// The service reported its queue ran out (handled once).
    ended_seen: Cell<bool>,
    /// Client mode: the badge hue last sent to the service.
    sent_hue: Cell<Option<u64>>,
    login: RefCell<Option<Login>>,
    probe: RefCell<Option<Probe>>,
    /// Persisted settings (settings.json), kept whole so unknown keys survive a save.
    settings: RefCell<Value>,
    account_photo: RefCell<String>,
    /// Last song of the account history, shown paused at startup until play (or anything else) starts.
    resume: RefCell<Option<Value>>,
    /// Global shortcut combinations (toggle, next, prev, like).
    hk_keys: RefCell<[hk::Combo; 4]>,
    mini: RefCell<Option<Mini>>,
    /// Skip notice in the screen corner (skip mode 1/2), only while an ad plays.
    toast: RefCell<Option<crate::SkipToast>>,
    /// 0 off, 1 corner notice, 2 skip by itself once YouTube offers it.
    skip_mode: Cell<i32>,
    /// Notice hidden for the current ad (closed, or a skip was sent); a new countdown shows it again.
    toast_hidden: Cell<bool>,
    /// When the ad countdown last changed, and a watch that hides a notice whose ad stopped counting.
    ad_cd_at: Cell<Instant>,
    toast_watch: Timer,
    /// Ad countdown from the bridge: (seconds until skip, seconds left in the ad), -1 unknown.
    ad_cd: Cell<(i32, i32)>,
    /// Auto skip attempts for the current ad and when the last one ran.
    auto_skip: Cell<(u32, Option<Instant>)>,
    mini_closed_at: Cell<Option<Instant>>,
    /// Test driver: keep the mini player open when it loses the focus.
    mini_pinned: Cell<bool>,
    /// "Ouvir junto": the room the service is in, as the page shows it
    together: RefCell<together::TogetherView>,
    /// the host's "play now or add to the room queue" popup: what was clicked
    pick: RefCell<Option<together::PendingPick>>,
}

impl App {
    fn px(&self, logical: f32) -> u32 {
        (logical * self.scale.get()).round() as u32
    }

    fn img(&self, url: &str, logical: f32) -> slint::Image {
        if url.is_empty() {
            return Default::default();
        }
        let px = self.px(logical);
        match self.covers.cached(url, px) {
            Some(b) => slint::Image::from_rgba8(b),
            None => {
                self.covers.request(url, px);
                Default::default()
            }
        }
    }

    fn item(&self, x: &Value, size: f32) -> Item {
        let song = x["kind"] == "song";
        Item {
            title: s(&x["title"]),
            subtitle: if song { row_sub(x).into() } else { s(&x["subtitle"]) },
            duration: s(&x["duration"]),
            thumb: s(&x["thumb"]),
            img: self.img(x["thumb"].as_str().unwrap_or(""), size),
            kind: s(&x["kind"]),
            playing: false,
            likes: self.queue_likes(x["videoId"].as_str().unwrap_or("")),
            ai: { let st = self.st.borrow(); service::is_ai(x, &st.ai_ids, st.ai_scan) },
            ..self.queue_by(x)
        }
    }

}

/// YouTube Music link of an item: track, playlist / album or artist page.
pub(super) fn item_link(x: &Value) -> Option<String> {
    if x["videoId"].as_str().is_some_and(|v| !v.is_empty()) {
        // a local song: the video its tags name, else no link
        return ytune_core::item::link_video_id(x).map(|v| format!("https://music.youtube.com/watch?v={v}"));
    }
    if let Some(l) = x["playlistId"].as_str().filter(|v| !v.is_empty()) {
        return Some(format!("https://music.youtube.com/playlist?list={l}"));
    }
    x["browseId"].as_str().filter(|v| !v.is_empty()).map(|b| {
        if b.starts_with("UC") { format!("https://music.youtube.com/channel/{b}") } else { format!("https://music.youtube.com/browse/{b}") }
    })
}

fn put_theme(th: &Theme, p: &theme::Palette) {
    th.set_font(crate::i18n::ui_font(crate::i18n::current()).into());
    {
            let c = |i: usize| theme::color(p[i]);
            th.set_a1(c(0));
            th.set_a2(c(1));
            th.set_a3(c(2));
            th.set_bg(c(3));
            th.set_panel(c(4));
            th.set_panel2(c(5));
            th.set_paper(c(6));
            th.set_paper2(c(7));
            th.set_ink(c(8));
            th.set_inkmute(c(9));
            th.set_text(c(10));
            th.set_muted(c(11));
            th.set_onacc(c(12));
            th.set_edge(c(13));
    }
}

// ---------------- updates (check on click, install on click) ----------------

thread_local! {
    static PENDING_UPDATE: RefCell<Option<crate::updater::Update>> = const { RefCell::new(None) };
}

/// Leaves cleanly: the WebView2 is dropped first so its processes exit with us.
pub fn quit() {
    quit_as(false)
}

/// `update`: the installer replaces this executable, which also runs the service: stop it always.
pub fn quit_as(update: bool) {
    log("quit", json!({ "update": update }));
    with_app(|a| {
        if service::client() {
            // client mode: stop the service unless another client (TUI) uses it or the user asked
            // to keep playing; bounded so a stuck service never holds the quit
            let keep = service::keep_playing(&a.settings.borrow());
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let ep = ytune_service::ipc::endpoint();
                let r = if update {
                    // normally already stopped (stop_for_update); a late one still saves its state
                    if let Ok(mut c) = ytune_service::ipc::Client::connect(&ep) {
                        let _ = c.call("shutdown", json!({ "save": true }));
                    }
                    ytune_service::policy::QuitAction::StopService
                } else {
                    ytune_service::client::quit_service(&ep, keep)
                };
                let _ = tx.send(r);
            });
            let r = rx.recv_timeout(Duration::from_secs(3)).ok();
            log("quit-service", json!({ "keep": keep, "action": r.map(|r| format!("{r:?}")) }));
        }
        a.link.borrow_mut().take();
        a.player.borrow_mut().take();
        a.login.borrow_mut().take();
        a.probe.borrow_mut().take();
        a.tray.borrow_mut().take();
        a.mini.borrow_mut().take();
    });
    crate::os::media_stop();
    let _ = slint::quit_event_loop();
}

// ---------------- startup ----------------

/// Theme card names in the current language (presets, then "follow the cover").
fn theme_names() -> Vec<String> {
    PRESETS.iter().map(|p| tr(p.0)).chain([tr("Seguir a música")]).collect()
}

pub fn run() {
    // a ytune://play?v=ID link the system opened us with (validated; anything else is ignored)
    let link = ytune_core::deeplink::from_args(std::env::args().skip(1));
    // one copy per user: a second one shows the first one's window (playing its link) and quits
    if std::env::var_os("YTUNE_MULTI").is_none() {
        let ep = instance::endpoint();
        let show = |r: instance::Request| {
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| match r {
                    instance::Request::Show => a.tray_cmd(TrayCmd::Show),
                    instance::Request::Play(id) => a.open_link(id),
                })
            });
        };
        // a restart (Settings > Extensões) waits for the old copy to let go of the endpoint
        let tries = if std::env::var_os("YTUNE_RESTARTED").is_some() { 60 } else { 1 };
        let mut claimed = false;
        for i in 0..tries {
            if instance::claim(&ep, show) {
                claimed = true;
                break;
            }
            if i + 1 < tries {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        if !claimed {
            log("instance", json!({ "running": true, "link": link, "shown": instance::hand_over(&ep, link.as_deref()) }));
            return;
        }
    }
    // the copy that runs keeps the ytune:// scheme pointing at itself (off-thread: reg.exe on Windows)
    std::thread::spawn(crate::os::register_scheme);
    let ui = AppWindow::new().unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
    let covers = Covers::new(agent.clone(), 220, 4, |url, px, b| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.on_cover(&url, px, b)));
    });
    let settings: Value = std::fs::read_to_string(data_dir().join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    // Language first: Rust texts made from here on (tray, themes) and the Slint @tr ones follow it.
    let lang = settings["lang"].as_str().unwrap_or("auto").to_string();
    let lang = arg("lang", &lang);
    crate::i18n::set(crate::i18n::resolve(&lang));
    ui.global::<Theme>().set_font(crate::i18n::ui_font(crate::i18n::current()).into());
    ui.set_lang_index(crate::i18n::LANGS.iter().position(|l| *l == lang).map(|i| i as i32 + 1).unwrap_or(0));
    service::configure(&settings);
    pl::GPU_OFF.store(settings["player_gpu_off"].as_bool().unwrap_or(true), std::sync::atomic::Ordering::Relaxed);
    // client mode: Discord, scrobbling and media controls run in the service, not here
    let local = !service::client();
    let discord = local.then(|| Discord::start(settings["discord"].as_bool().unwrap_or(true), discord::Bar::from_str(settings["discord_bar"].as_str().unwrap_or("full"))));
    let scrobbler = local.then(|| scrobble::start(settings["scrobble"].as_bool().unwrap_or(false)));
    let banned: HashSet<String> = settings["banned"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    let prefer_video = settings["prefer_video"].as_bool().unwrap_or(false);
    let app = Rc::new(App {
        ui,
        api: Api::new(agent),
        covers,
        player: RefCell::new(None),
        tray: RefCell::new(None),
        home: Page::new(),
        search: Page::new(),
        library: Page::new(),
        detail: Page::new(),
        detail_meta: RefCell::new(json!({})),
        nav: RefCell::new(vec![]),
        lyr: RefCell::new(Lyr::default()),
        lyrics_model: Rc::new(VecModel::default()),
        lyr_timer: Timer::default(),
        queue_model: Rc::new(VecModel::default()),
        st: RefCell::new(St {
            volume: settings["volume"].as_f64().unwrap_or(0.8) as f32,
            banned,
            prefer_video,
            shuffle: settings["shuffle"].as_bool().unwrap_or(false),
            repeat: (settings["repeat"].as_u64().unwrap_or(0) as u8).min(2),
            ..Default::default()
        }),
        scale: Cell::new(1.0),
        sugg_timer: Timer::default(),
        sugg_gen: Cell::new(0),
        mini_l: Cell::new(MINI),
        card_l: Cell::new(144.0),
        big_l: Cell::new(BIG),
        on_msg: RefCell::new(None),
        fade: Timer::default(),
        toast_t: Timer::default(),
        discord: RefCell::new(discord),
        media_on: Cell::new(local),
        svc_watch: Timer::default(),
        svc_back: Cell::new(false),
        svc_adopt: Cell::new(false),
        svc_resume: RefCell::new(vec![]),
        scrobbler: RefCell::new(scrobbler),
        link: RefCell::new(None),
        ended_seen: Cell::new(false),
        sent_hue: Cell::new(None),
        login: RefCell::new(None),
        probe: RefCell::new(None),
        settings: RefCell::new(if settings.is_object() { settings.clone() } else { json!({}) }),
        account_photo: RefCell::new(String::new()),
        resume: RefCell::new(None),
        hk_keys: RefCell::new(hk::DEFAULTS),
        mini: RefCell::new(None),
        toast: RefCell::new(None),
        skip_mode: Cell::new(2),
        toast_hidden: Cell::new(false),
        ad_cd_at: Cell::new(Instant::now()),
        toast_watch: Timer::default(),
        ad_cd: Cell::new((-1, -1)),
        auto_skip: Cell::new((0, None)),
        mini_closed_at: Cell::new(None),
        mini_pinned: Cell::new(std::fs::read_to_string(data_dir().join("mini_pin")).is_ok_and(|v| v.trim() == "1")),
        together: RefCell::new(Default::default()),
        pick: RefCell::new(None),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    app.ui.set_home_shelves(ModelRc::from(app.home.model.clone()));
    app.ui.set_search_shelves(ModelRc::from(app.search.model.clone()));
    app.ui.set_queue(ModelRc::from(app.queue_model.clone()));
    app.ui.set_lib_shelves(ModelRc::from(app.library.model.clone()));
    app.ui.set_detail_shelves(ModelRc::from(app.detail.model.clone()));
    app.ui.set_lyrics(ModelRc::from(app.lyrics_model.clone()));
    app.ui.set_volume(app.st.borrow().volume);
    app.ui.set_shuffle(app.st.borrow().shuffle);
    app.ui.set_repeat(app.st.borrow().repeat as i32);
    if let Ok(v) = arg("vol", "").parse::<f32>() {
        app.st.borrow_mut().volume = v;
    }

    let w = Rc::downgrade(&app);
    *app.on_msg.borrow_mut() = Some(Rc::new(move |v| {
        if let Some(a) = w.upgrade() {
            a.bridge(v)
        }
    }));

    let ui = &app.ui;
    macro_rules! cb {
        ($on:ident, |$a:ident $(, $x:ident : $t:ty)*| $body:expr) => {{
            let w = Rc::downgrade(&app);
            ui.$on(move |$($x: $t),*| { if let Some($a) = w.upgrade() { $body } });
        }};
    }
    cb!(on_search, |a, q: SharedString| a.do_search(q.to_string()));
    cb!(on_set_filter, |a, f: i32| a.set_filter(f));
    cb!(on_nav, |a, i: i32| {
        a.nav.borrow_mut().clear();
        a.release_detail();
        a.ui.set_can_back(false);
        a.ui.set_page(i);
        if i == HOME && a.home.data.borrow().is_empty() {
            a.load_home();
        }
        if i == LIBRARY && a.library.data.borrow().is_empty() {
            a.load_library();
        }
    });
    cb!(on_play_item, |a, p: i32, s: i32, i: i32| a.play_item(p, s as usize, i as usize));
    cb!(on_more, |a, p: i32, s: i32| a.more(p, s as usize));
    cb!(on_back, |a| a.back());
    cb!(on_set_lib_tab, |a, i: i32| a.set_lib_tab(i));
    cb!(on_lib_filter, |a, q: SharedString| a.lib_filter(&q));
    cb!(on_local_add, |a| a.local_add());
    cb!(on_set_local_scope, |a, i: i32| a.set_local_scope(i));
    cb!(on_local_remove, |a| a.local_remove());
    cb!(on_detail_play, |a, k: i32| a.detail_play(k));
    cb!(on_open_artist, |a| a.open_artist());
    cb!(on_set_np_tab, |a, i: i32| a.set_np_tab(i));
    cb!(on_activate, |a, p: i32, s: i32, i: i32| a.activate(p, s as usize, i as usize));
    cb!(on_copy_link, |a, p: i32, s: i32, i: i32| a.copy_link(p, s as usize, i as usize));
    cb!(on_play_queue, |a, i: i32| a.play_index(i as usize));
    cb!(on_queue_move, |a, f: i32, t: i32| a.queue_move(f.max(0) as usize, t.max(0) as usize));
    cb!(on_queue_remove, |a, i: i32| a.queue_remove(i.max(0) as usize));
    {
        // drag-to-reorder math for the list views (ytune_core::drag)
        use ytune_core::drag;
        let dm = ui.global::<crate::DragMath>();
        dm.on_gap(|y: f32, scroll: f32, pad: f32, pitch: f32, n: i32| drag::drop_gap(y, scroll, pad, pitch, n.max(0) as usize) as i32);
        dm.on_target(|from: i32, gap: i32, n: i32| {
            if from < 0 || gap < 0 || n <= 0 {
                return -1;
            }
            drag::move_target(from as usize, gap as usize, n as usize).map_or(-1, |t| t as i32)
        });
        dm.on_edge(|y: f32, h: f32| drag::edge_scroll(y, h, 48.0, 14.0));
    }
    cb!(on_toggle_shuffle, |a| a.toggle_shuffle());
    cb!(on_cycle_repeat, |a| a.cycle_repeat());
    cb!(on_toggle, |a| a.toggle());
    cb!(on_next, |a| a.step(1));
    cb!(on_prev, |a| a.prev());
    cb!(on_seek, |a, f: f32| a.seek(f));
    cb!(on_lyric_click, |a, i: i32| a.lyric_click(i));
    cb!(on_set_volume, |a, f: f32| a.set_volume(f));
    cb!(on_set_skip_mode, |a, m: i32| a.set_skip_mode(m));
    cb!(on_set_idle, |a, i: i32| a.set_idle(i));
    cb!(on_set_badge, |a, s: i32, c: i32| a.set_badge(s, c));
    cb!(on_set_lang, |a, i: i32| a.set_lang(i));
    cb!(on_win_drag, |a| {
        log("win-drag", json!({}));
        if let Some(h) = crate::player::hwnd_of(a.ui.window()) {
            crate::chrome::drag(h);
        }
        // Windows runs the move loop and swallows the release, so tell Slint the press is over, but
        // only after this press finished (a release sent from inside the press handler is lost and
        // Slint keeps the header grabbing every later click)
        let u = a.ui.as_weak();
        Timer::single_shot(Duration::from_millis(0), move || {
            if let Some(u) = u.upgrade() {
                let w = u.window();
                w.dispatch_event(slint::platform::WindowEvent::PointerReleased { position: slint::LogicalPosition::new(-1.0, -1.0), button: slint::platform::PointerEventButton::Left });
                w.dispatch_event(slint::platform::WindowEvent::PointerExited);
            }
        });
    });
    cb!(on_win_btn, |a, b: SharedString| {
        log("win-btn", json!({ "b": b.as_str() }));
        let w = a.ui.window();
        match b.as_str() {
            "min" => w.set_minimized(true),
            "max" => w.set_maximized(!w.is_maximized()),
            "close" => {
                log("window", json!({ "visible": false, "via": "close" }));
                let _ = a.ui.hide();
            }
            _ => {}
        }
        a.ui.set_is_maximized(w.is_maximized());
    });
    cb!(on_set_fx, |a, w: i32, i: i32| a.set_fx(w, i));
    cb!(on_set_fx_alpha, |a, w: i32, f: f32| a.set_fx_alpha(w, f));
    cb!(on_query_edited, |a, q: SharedString| a.query_edited(q.to_string()));
    cb!(on_set_card_size, |a, i: i32| {
        a.set_card_size(i);
        a.set_setting("card_size", json!(i.clamp(0, 2)));
    });
    cb!(on_view_changed, |a| a.refresh_cover_theme());
    cb!(on_big_size, |a, l: f32| a.big_size(l));
    cb!(on_skip_ad, |a| a.skip_ad());
    cb!(on_set_theme, |a, i: i32| a.set_theme(i.max(0) as usize));
    cb!(on_like, |a| a.like());
    cb!(on_dislike, |a| a.dislike());
    cb!(on_login, |a| a.login());
    cb!(on_logout, |a| a.logout());
    cb!(on_set_discord, |a, v: bool| a.set_discord(v));
    cb!(on_set_discord_bar, |a, i: i32| a.set_discord_bar(i));
    cb!(on_set_scrobble, |a, v: bool| a.set_scrobble(v));
    cb!(on_set_room_likes, |a, v: bool| a.set_room_likes(v));
    cb!(on_set_local_share, |a, v: bool| a.set_local_share(v));
    cb!(on_set_local_art, |a, v: bool| a.set_local_art(v));
    cb!(on_set_skip_ai, |a, v: bool| a.set_skip_ai(v));
    cb!(on_set_ai_scan, |a, v: bool| a.set_ai_scan(v));
    cb!(on_set_diag, |a, v: bool| a.set_diag(v));
    cb!(on_diag_export, |a| a.diag_export());
    cb!(on_set_lyrics_fallback, |a, v: bool| a.set_lyrics_fallback(v));
    cb!(on_copy_title, |a| a.copy_title());
    cb!(on_lb_connect, |a, t: SharedString| a.lb_connect(t.to_string()));
    cb!(on_lb_disconnect, |a| a.lb_disconnect());
    cb!(on_lb_open_site, |a| a.lb_open_site());
    cb!(on_bot_link, |a, c: SharedString| a.bot_link(c.to_string()));
    cb!(on_bot_unlink, |a| a.bot_unlink());
    cb!(on_bot_recovery_new, |a| a.bot_recovery_new());
    cb!(on_bot_recovery_copy, |a| a.bot_recovery_copy());
    cb!(on_set_autostart, |a, v: bool| a.set_autostart(v));
    cb!(on_set_hotkeys, |a, v: bool| a.set_hotkeys(v));
    cb!(on_hk_edit, |a, i: i32| a.hk_edit(i));
    cb!(on_hk_key, |a, t: SharedString, c: bool, al: bool, sh: bool| a.hk_key(&t, c, al, sh));
    cb!(on_hk_reset, |a| a.hk_reset());
    cb!(on_set_prefer_video, |a, v: bool| a.set_prefer_video(v));
    cb!(on_set_gpu_off, |a, v: bool| a.set_gpu_off(v));
    cb!(on_set_keep_playing, |a, v: bool| a.set_keep_playing(v));
    cb!(on_update_check, |a| a.update_check());
    cb!(on_update_install, |a| a.update_install());
    app.wire_together();
    app.wire_save();
    app.wire_news();
    app.wire_extensions();
    app.ui.set_app_version(crate::updater::VERSION.into());
    app.ui.set_diag_build(ytune_core::diag::is_diag_build());
    app.ui.set_diag_on(ytune_core::diag::is_diag_build() && ytune_core::diag::flag::read().is_some_and(|f| f.enabled));

    // Close button -> tray (the app keeps playing). Quit lives in the tray menu.
    app.ui.window().on_close_requested(|| {
        log("window", json!({ "visible": false, "via": "close" }));
        slint::CloseRequestResponse::HideWindow
    });

    match Tray::new(|c| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.tray_cmd(c)));
    }) {
        Ok(t) => *app.tray.borrow_mut() = Some(t),
        Err(e) => log("error", json!({ "where": "tray", "e": e })),
    }
    if local {
        crate::os::media_start(|c| with_app(|a| a.media_cmd(c)));
    }

    // --minimized (autostart): start hidden in the tray.
    let minimized = std::env::args().any(|a| a == "--minimized");
    if !minimized {
        app.ui.show().unwrap();
    }
    app.scale.set(app.ui.window().scale_factor());
    // the native window only exists a moment after the event loop starts: retry until it does
    {
        let w = app.ui.as_weak();
        let t = Rc::new(Timer::default());
        let t2 = t.clone();
        let n = Cell::new(0);
        t.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            n.set(n.get() + 1);
            let Some(u) = w.upgrade() else { return t2.stop() };
            if let Some(h) = crate::player::hwnd_of(u.window()) {
                log("chrome", json!({ "tries": n.get() }));
                let w2 = u.as_weak();
                crate::chrome::set_drag_area(move || {
                    let Some(u) = w2.upgrade() else { return (0, 0, 0) };
                    let k = u.window().scale_factor();
                    ((u.get_drag_x() * k) as i32, (u.get_drag_w() * k) as i32, (u.get_drag_h() * k) as i32)
                });
                crate::chrome::install(h);
                t2.stop();
            } else if n.get() > 200 {
                t2.stop();
            }
        });
        std::mem::forget(t);
    }
    app.ui.set_prefer_video(prefer_video);
    app.ui.set_room_likes(settings["room_likes"].as_bool().unwrap_or(true));
    app.ui.set_local_share(settings["local_share"].as_bool().unwrap_or(true));
    app.ui.set_local_art(settings["local_art"].as_bool().unwrap_or(true));
    ytune_service::local::set_online_art(settings["local_art"].as_bool().unwrap_or(true));
    app.ui.set_skip_ai(settings["skip_ai"].as_bool().unwrap_or(false));
    app.st.borrow_mut().ai_scan = settings["ai_scan"].as_bool().unwrap_or(false);
    app.ui.set_ai_scan(app.st.borrow().ai_scan);
    app.ui.set_lyrics_fallback(settings["lyrics_fallback"].as_bool().unwrap_or(true));
    app.skip_mode.set(settings["skip_mode"].as_i64().unwrap_or(2).clamp(0, 2) as i32);
    app.ui.set_skip_mode(app.skip_mode.get());
    app.ui.set_hotkeys(settings["hotkeys"].as_bool().unwrap_or(true));
    if let Some(a) = settings["hotkey_keys"].as_array() {
        let mut k = app.hk_keys.borrow_mut();
        for (i, x) in a.iter().take(4).enumerate() {
            if let (Some(c), Some(al), Some(sh), Some(vk)) = (x[0].as_bool(), x[1].as_bool(), x[2].as_bool(), x[3].as_u64()) {
                k[i] = hk::Combo { ctrl: c, alt: al, shift: sh, vk: vk as u32 };
            }
        }
    }
    app.hk_show();
    app.hk_apply();
    // window effects: none on the main window, legacy blur on the floating player by default
    app.ui.set_fx_main(settings["fx_main_v2"].as_i64().unwrap_or(0).clamp(0, 5) as i32);
    app.ui.set_fx_main_alpha(settings["fx_main_alpha"].as_f64().unwrap_or(0.85) as f32);
    app.ui.set_fx_mini(settings["fx_mini_v2"].as_i64().unwrap_or(5).clamp(0, 5) as i32);
    app.ui.set_fx_mini_alpha(settings["fx_mini_alpha"].as_f64().unwrap_or(0.75) as f32);
    // no window effects outside Windows (the settings keep the choice; the rows are hidden there)
    if !crate::fx::supported() {
        app.ui.set_fx_main(0);
        app.ui.set_fx_mini(0);
    }
    if app.ui.get_fx_main() > 0 {
        if let Some(h) = crate::player::hwnd_of(app.ui.window()) {
            crate::fx::apply(h, app.ui.get_fx_main());
        }
    }
    app.set_card_size(settings["card_size"].as_i64().unwrap_or(1).clamp(0, 2) as i32);
    app.ui.set_gpu_off(pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed));
    app.ui.set_keep_playing(service::keep_playing(&settings));
    let auto = autostart_on();
    app.ui.set_autostart(auto);
    app.ui.set_hk_supported(hk::supported());
    if let Some(b) = settings["discord_badge"].as_array() {
        app.ui.set_badge_style(b.first().and_then(|v| v.as_i64()).unwrap_or(0).clamp(0, 1) as i32);
        app.ui.set_badge_color(b.get(1).and_then(|v| v.as_i64()).unwrap_or(0).clamp(0, discord::BADGE_GRADIENTS.len() as i64) as i32);
    }
    // swatches: start / middle / end color of each badge gradient (2-stop ones get their midpoint)
    {
        let rgb = |c: u32| slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8);
        let mid = |a: u32, b: u32| slint::Color::from_rgb_u8(
            ((((a >> 16) & 255) + ((b >> 16) & 255)) / 2) as u8,
            ((((a >> 8) & 255) + ((b >> 8) & 255)) / 2) as u8,
            (((a & 255) + (b & 255)) / 2) as u8);
        let col = |k: usize| -> Vec<slint::Color> {
            discord::BADGE_GRADIENTS.iter().map(|st| match (k, st.len()) {
                (0, _) => rgb(st[0]),
                (1, 2) => mid(st[0], st[1]),
                (1, _) => rgb(st[1]),
                (_, n) => rgb(st[n - 1]),
            }).collect()
        };
        app.ui.set_badge_c0(ModelRc::from(Rc::new(VecModel::from(col(0)))));
        app.ui.set_badge_c1(ModelRc::from(Rc::new(VecModel::from(col(1)))));
        app.ui.set_badge_c2(ModelRc::from(Rc::new(VecModel::from(col(2)))));
    }
    app.ui.set_idle_index(service::idle_index(settings["idle_minutes"].as_u64().unwrap_or(ytune_service::policy::DEFAULT_IDLE_MINUTES as u64) as u32));
    app.ui.set_client_mode(service::client());
    app.discord_config();
    app.scrobble_config();
    app.link_service();
    // "O que há de novo": once after an update
    app.news_start(&settings);
    diag::start_heartbeat();
    // updates: checked quietly 20 s after start, then every 6 hours
    Timer::single_shot(Duration::from_secs(20), || with_app(|a| a.update_auto()));
    {
        let t = Timer::default();
        t.start(TimerMode::Repeated, Duration::from_secs(6 * 3600), || with_app(|a| a.update_auto()));
        std::mem::forget(t);
    }
    log("settings", json!({ "gpu_off": pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed), "prefer_video": prefer_video, "autostart": auto,
        "logged_saved": settings["logged"], "banned": app.st.borrow().banned.len(), "minimized": minimized }));
    // "theme_name" (v2); old files stored an index where 3 meant "Da capa".
    let theme_i = match settings["theme_name"].as_str() {
        Some("cover") => theme::COVER,
        Some(n) => PRESETS.iter().position(|p| p.0 == n).unwrap_or(0),
        None if settings["theme"].is_null() => theme::COVER,
        None => match settings["theme"].as_u64().unwrap_or(0) as usize {
            3 => theme::COVER,
            i => i.min(theme::COVER),
        },
    };
    let mut opts: Vec<ThemeOpt> = PRESETS
        .iter()
        .zip(theme_names())
        .map(|(p, name)| ThemeOpt {
            name: name.into(),
            a1: theme::color(theme::rgb(p.1[0])),
            a2: theme::color(theme::rgb(p.1[1])),
            a3: theme::color(theme::rgb(p.1[2])),
            cover: false,
        })
        .collect();
    opts.push(ThemeOpt { name: theme_names()[theme::COVER].clone().into(), cover: true, ..Default::default() });
    app.ui.set_theme_opts(ModelRc::from(Rc::new(VecModel::from(opts))));
    app.set_theme(theme_i);
    if settings["logged"].as_bool() == Some(true) {
        // Home loads once the saved session is read (personalized), or anonymously if that fails.
        app.probe_cookies();
        let w = Rc::downgrade(&app);
        Timer::single_shot(Duration::from_secs(15), move || {
            if let Some(a) = w.upgrade() {
                if a.home.data.borrow().is_empty() {
                    a.load_home();
                }
            }
        });
    } else {
        app.load_home();
    }
    log("ui", json!({ "scale": app.scale.get() }));

    let script = arg("script", "");
    if !script.is_empty() {
        let steps: Rc<Vec<String>> = Rc::new(script.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect());
        let a = app.clone();
        Timer::single_shot(Duration::from_millis(500), move || run_script(a, steps, 0));
    }
    if let Some(id) = link {
        // like the test driver's "playid": a moment after startup, so the saved state loads first
        let a = app.clone();
        Timer::single_shot(Duration::from_millis(500), move || a.open_link(id));
    }
    slint::run_event_loop_until_quit().unwrap();
    APP.with(|a| *a.borrow_mut() = None);
    // Discord bot history: best-effort upload before the process ends (no-op unless linked)
    ytune_core::discord_sync::flush_on_close();
}
