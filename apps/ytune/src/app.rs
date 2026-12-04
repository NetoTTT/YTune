// Application state and actions: pages (home/search), queue + radio, player bridge events, themes,
// tray, settings, and the --script test driver. Everything here runs on the Slint/winit thread;
// network work runs on short-lived threads and hops back with `invoke_from_event_loop`.
use crate::covers::{Buf, Covers};
use crate::discord::{self, Discord, Presence};
use crate::hotkeys as hk;
use crate::innertube::Api;
use crate::log::{arg, log};
use crate::player::{self as pl, Login, Player, Probe};
use crate::theme::{self, PRESETS};
use crate::mini::Mini;
use crate::i18n::{tr, trf};
use crate::tray::{Tray, TrayCmd};
use crate::{AppWindow, Item, LyricLine, Shelf, Theme, ThemeOpt};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

// Test-script-only knobs: theme fade length and a visual-only fake "skip offered" (never skips).
static FADE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(350);
static FAKE_SKIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FAKE_MINI_AD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub const APP_ID: &str = "io.github.netottt.ytune-lite";
/// Data folder of the pre-release builds (moved to APP_ID on first start).
const OLD_APP_ID: &str = "io.github.netottt.ytune-native-mvp";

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
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "YTuneLite";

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

/// Byline for a song row; some rows only carry the duration there ("3:05"), which is hidden.
fn song_sub(x: &Value) -> String {
    let a = x["artist"].as_str().or(x["subtitle"].as_str()).unwrap_or("");
    if a.split(':').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        String::new()
    } else {
        a.to_string()
    }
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
                "Música" | "Song" | "Canção" | "Canción" | "Titel" | "Lied" | "Titre" | "Chanson" | "Brano" => 0,
                "Vídeo" | "Video" | "Vidéo" => 1,
                "Álbum" | "Album" | "Single" | "EP" | "Audiobook" | "Audiolivro" | "Sencillo" | "Singolo" | "Hörbuch"
                | "Audiolibro" | "Livre audio" => 2,
                "Artista" | "Artist" | "Künstler" | "Artiste" => 3,
                "Playlist" | "Lista de reproducción" => 4,
                "Episódio" | "Episode" | "Podcast" | "Episodio" | "Pódcast" | "Folge" | "Épisode" => 5,
                "Perfil" | "Profile" | "Profil" | "Profilo" => 6,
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

/// Gives freed heap pages back to Windows (decoded covers of a page we left are large, and the
/// process heap otherwise keeps them committed as private memory). Debounced: runs 1.5 s after the
/// last call.
fn compact_heap_soon() {
    thread_local! { static T: Timer = Timer::default(); }
    T.with(|t| {
        t.start(TimerMode::SingleShot, Duration::from_millis(1500), || {
            let n = unsafe {
                windows::Win32::System::Memory::GetProcessHeap()
                    .map(|h| windows::Win32::System::Memory::HeapCompact(h, windows::Win32::System::Memory::HEAP_FLAGS(0)))
                    .unwrap_or(0)
            };
            log("heap-compact", json!({ "largest_free": n }));
        })
    });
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

fn is_video(x: &Value) -> bool {
    matches!(x["mvt"].as_str(), Some("OMV") | Some("UGC") | Some("OFFICIAL_SOURCE_MUSIC"))
}

/// Cover to show for a track: a clip uses the album art of its song version when YouTube gave one
/// (a square, full-quality picture instead of a cropped video frame).
fn art_thumb(x: &Value) -> String {
    if is_video(x) {
        if let Some(t) = x["alt"]["thumb"].as_str().filter(|t| !t.is_empty() && !is_video(&x["alt"])) {
            return t.to_string();
        }
    }
    x["thumb"].as_str().unwrap_or("").to_string()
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

fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output().map(|o| o.status.success()).unwrap_or(false)
}

fn autostart_on() -> bool {
    reg(&["query", RUN_KEY, "/v", RUN_NAME])
}

fn set_autostart(on: bool) -> bool {
    if on {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        let cmd = format!("\"{exe}\" --minimized");
        reg(&["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &cmd, "/f"])
    } else {
        reg(&["delete", RUN_KEY, "/v", RUN_NAME, "/f"])
    }
}

fn data_dir() -> PathBuf {
    let base = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()));
    let dir = base.join(APP_ID);
    // pre-release builds kept login and settings under another name: move them once
    if !dir.exists() {
        let old = base.join(OLD_APP_ID);
        if old.exists() {
            let _ = std::fs::rename(&old, &dir);
        }
    }
    dir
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
    prefer_video: bool,
    logged: bool,
    lib_tab: usize,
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
    player: RefCell<Option<Rc<Player>>>,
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
    discord: Discord,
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
        }
    }

    // ---------------- pages ----------------

    fn page(&self, which: i32) -> &Page {
        match which {
            HOME => &self.home,
            SEARCH => &self.search,
            LIBRARY => &self.library,
            _ => &self.detail,
        }
    }

    /// Card picture size for a page: the album page keeps the default, the others follow the setting.
    fn card_for(&self, which: i32) -> f32 {
        if which == DETAIL { CARD } else { self.card_l.get() }
    }

    /// Card size changed: re-render the card pictures at the new size (sharp at any size).
    pub fn set_card_size(&self, i: i32) {
        let i = i.clamp(0, 2);
        self.ui.set_card_size(i);
        self.card_l.set([112.0, 144.0, 196.0][i as usize]);
        let l = self.card_l.get();
        for (which, page) in [(0, &self.home), (1, &self.search), (LIBRARY, &self.library)] {
            let _ = which;
            let data = page.data.borrow();
            for (si, m) in page.items.borrow().iter().enumerate() {
                if data.get(si).map(|d| d["type"] == "rows").unwrap_or(true) {
                    continue;
                }
                for k in 0..m.row_count() {
                    let mut r = m.row_data(k).unwrap();
                    let img = self.img(r.thumb.as_str(), l);
                    if img.size().width > 0 {
                        r.img = img;
                        m.set_row_data(k, r);
                    }
                }
            }
        }
    }

    fn pages(&self) -> [&Page; 4] {
        [&self.home, &self.search, &self.library, &self.detail]
    }

    fn shelf(&self, sh: &Value, m: Rc<VecModel<Item>>) -> Shelf {
        Shelf {
            title: s(&sh["title"]),
            rows: sh["type"] == "rows",
            grid: sh["type"] == "grid",
            more: sh["more"] == true && sh["continuation"].is_string(),
            items: ModelRc::from(m),
        }
    }

    fn fill(&self, which: i32, shelves: Vec<Value>) {
        let page = self.page(which);
        let mut models = Vec::new();
        let mut rows = Vec::new();
        for sh in &shelves {
            let size = if sh["type"] == "rows" { ROW } else { self.card_for(which) };
            let items: Vec<Item> = sh["items"].as_array().map(|a| a.iter().map(|x| self.item(x, size)).collect()).unwrap_or_default();
            let m = Rc::new(VecModel::from(items));
            rows.push(self.shelf(sh, m.clone()));
            models.push(m);
        }
        page.gen.set(page.gen.get() + 1);
        *page.items.borrow_mut() = models;
        *page.data.borrow_mut() = shelves;
        page.model.set_vec(rows);
        compact_heap_soon();
        match which {
            HOME => self.ui.set_home_y(0.0),
            SEARCH => self.ui.set_search_y(0.0),
            LIBRARY => self.ui.set_lib_y(0.0),
            _ => self.ui.set_detail_y(0.0),
        }
        self.mark_playing();
    }

    /// "Mostrar mais" under a list: next page through its continuation token.
    pub fn more(self: &Rc<Self>, which: i32, si: usize) {
        let page = self.page(which);
        let Some(tok) = page.data.borrow().get(si).and_then(|sh| sh["continuation"].as_str().map(String::from)) else { return };
        let gen = page.gen.get();
        let endpoint = if which == SEARCH { "search" } else { "browse" };
        let api = self.api.clone();
        log("more-list", json!({ "page": which, "shelf": si }));
        bg(move || api.more(endpoint, &tok), move |app, r| {
            let page = app.page(which);
            if page.gen.get() != gen {
                return;
            }
            match r {
                Ok(m) => {
                    let (thumb, artist) = {
                        let meta = app.detail_meta.borrow();
                        (meta["header"]["thumb"].clone(), meta["header"]["strapline"].clone())
                    };
                    let mut items = m["items"].as_array().cloned().unwrap_or_default();
                    if which == DETAIL {
                        for t in items.iter_mut() {
                            if t["thumb"].is_null() {
                                t["thumb"] = thumb.clone();
                            }
                            if t["artist"].as_str().unwrap_or("").is_empty() && artist.is_string() {
                                t["artist"] = artist.clone();
                            }
                        }
                    }
                    log("more-list-ok", json!({ "page": which, "n": items.len(), "cont": m["continuation"].is_string() }));
                    let (size, shelf) = {
                        let mut data = page.data.borrow_mut();
                        let Some(sh) = data.get_mut(si) else { return };
                        let mut all = sh["items"].as_array().cloned().unwrap_or_default();
                        all.extend(items.iter().cloned());
                        sh["items"] = json!(all);
                        sh["continuation"] = m["continuation"].clone();
                        (if sh["type"] == "rows" { ROW } else { app.card_for(which) }, sh.clone())
                    };
                    let models = page.items.borrow();
                    if let Some(model) = models.get(si) {
                        for x in &items {
                            model.push(app.item(x, size));
                        }
                        page.model.set_row_data(si, app.shelf(&shelf, model.clone()));
                    }
                    drop(models);
                    app.mark_playing();
                }
                Err(e) => {
                    log("error", json!({ "where": "more-list", "e": e }));
                    app.toast(&tr("Não deu para carregar mais."));
                }
            }
        });
    }

    pub fn load_home(self: &Rc<Self>) {
        self.ui.set_loading(true);
        let api = self.api.clone();
        let t0 = Instant::now();
        bg(move || api.home(4), move |app, r| {
            app.ui.set_loading(false);
            match r {
                Ok(sh) => {
                    log("home", json!({ "ms": t0.elapsed().as_millis(), "shelves": sh.len(),
                        "items": sh.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum::<usize>() }));
                    app.fill(0, sh);
                    app.ui.set_status("".into());
                }
                Err(e) => {
                    log("error", json!({ "where": "home", "e": e }));
                    app.ui.set_status(trf("Erro ao carregar o início: {}", &[&e]).into());
                }
            }
        });
    }

    pub fn do_search(self: &Rc<Self>, q: String) {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.ui.set_page(1);
        self.ui.set_loading(true);
        self.st.borrow_mut().query = q.clone();
        let filter = self.st.borrow().filter;
        let api = self.api.clone();
        let t0 = Instant::now();
        let fkey = SEARCH_FILTERS.get(filter as usize).map(|f| f.0).unwrap_or("");
        // Only the latest search may fill the page (a filter click can overtake the previous one).
        self.search.gen.set(self.search.gen.get() + 1);
        let seq = self.search.gen.get();
        bg(move || api.search(&q, if fkey.is_empty() { None } else { Some(fkey) }), move |app, r| {
            if app.search.gen.get() != seq {
                log("search-stale", json!({ "filter": filter }));
                return;
            }
            app.ui.set_loading(false);
            match r {
                Ok(sh) => {
                    let n: usize = sh.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum();
                    log("search", json!({ "ms": t0.elapsed().as_millis(), "filter": filter, "shelves": sh.len(), "items": n }));
                    app.ui.set_status(if n == 0 { tr("Nada encontrado").into() } else { "".into() });
                    let sh = if filter == 0 {
                        group_all(sh)
                    } else {
                        // One list for a filter: every item as a row, "Mostrar mais" through the token.
                        let items: Vec<Value> = sh.iter().flat_map(|x| x["items"].as_array().cloned().unwrap_or_default()).collect();
                        let cont = sh.iter().find_map(|x| x["continuation"].as_str().map(String::from));
                        vec![json!({ "title": tr(SEARCH_FILTERS[filter as usize].1), "type": "rows", "items": items, "continuation": cont, "more": true })]
                    };
                    log("search-sections", json!({ "sections": sh.iter().map(|x| format!("{}:{}", x["title"].as_str().unwrap_or(""),
                        x["items"].as_array().map(|a| a.len()).unwrap_or(0))).collect::<Vec<_>>() }));
                    app.fill(SEARCH, sh);
                }
                Err(e) => {
                    log("error", json!({ "where": "search", "e": e }));
                    app.ui.set_status(trf("Erro na busca: {}", &[&e]).into());
                }
            }
        });
    }

    pub fn set_filter(self: &Rc<Self>, f: i32) {
        let f = f.clamp(0, SEARCH_FILTERS.len() as i32 - 1);
        self.st.borrow_mut().filter = f;
        self.ui.set_filter(f);
        let q = self.st.borrow().query.clone();
        self.do_search(q);
    }

}

/// Copies text to the Windows clipboard (Unicode).
fn set_clipboard(text: &str) -> bool {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = (|| {
            let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2).ok()?;
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(h);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).ok()
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

/// YouTube Music link of an item: track, playlist / album or artist page.
fn item_link(x: &Value) -> Option<String> {
    if let Some(v) = x["videoId"].as_str().filter(|v| !v.is_empty()) {
        return Some(format!("https://music.youtube.com/watch?v={v}"));
    }
    if let Some(l) = x["playlistId"].as_str().filter(|v| !v.is_empty()) {
        return Some(format!("https://music.youtube.com/playlist?list={l}"));
    }
    x["browseId"].as_str().filter(|v| !v.is_empty()).map(|b| {
        if b.starts_with("UC") { format!("https://music.youtube.com/channel/{b}") } else { format!("https://music.youtube.com/browse/{b}") }
    })
}

impl App {
    /// "Copiar link": page -1 = queue row `ii`, -2 = the playing track, else a page item.
    pub fn copy_link(&self, which: i32, si: usize, ii: usize) {
        let link = match which {
            -2 => {
                let w = self.st.borrow().want.clone();
                (!w.is_empty()).then(|| format!("https://music.youtube.com/watch?v={w}"))
            }
            -1 => self.st.borrow().queue.get(ii).and_then(item_link),
            _ => self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).and_then(item_link)),
        };
        let Some(link) = link else { return };
        log("copy-link", json!({ "link": link }));
        self.toast(&if set_clipboard(&link) { tr("Link copiado") } else { tr("Não deu para copiar o link") });
    }

    /// Click on a shelf item: songs play (with their radio; on an album/playlist page,
    /// the page's track list), everything else opens its page.
    pub fn activate(self: &Rc<Self>, which: i32, si: usize, ii: usize) {
        let Some(x) = self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).cloned()) else { return };
        log("activate", json!({ "page": which, "shelf": si, "item": ii, "kind": x["kind"], "title": x["title"] }));
        if x["kind"] == "song" {
            let tracks_si = self.detail_meta.borrow()["tracks"].as_i64().unwrap_or(-1);
            let from_list = (which == DETAIL && tracks_si == si as i64) || (which == LIBRARY && self.st.borrow().lib_tab == 1);
            if from_list {
                let songs = self.page(which).data.borrow()[si]["items"].as_array().cloned().unwrap_or_default();
                return self.play_tracks(songs, ii, false);
            }
            self.start_radio(x);
        } else if x["browseId"].is_string() {
            self.open_page(x, true);
        } else {
            self.play_list(x);
        }
    }

    /// Play overlay on a card: plays without opening the page.
    pub fn play_item(self: &Rc<Self>, which: i32, si: usize, ii: usize) {
        let Some(x) = self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).cloned()) else { return };
        log("play-item", json!({ "page": which, "kind": x["kind"], "title": x["title"] }));
        if x["kind"] == "song" {
            self.start_radio(x);
        } else {
            self.play_list(x);
        }
    }

    /// Queue = `tracks` (from a page), starting at `i`; `shuffled` shuffles them first.
    pub fn play_tracks(self: &Rc<Self>, tracks: Vec<Value>, i: usize, shuffled: bool) {
        let mut q: Vec<Value> = tracks.into_iter().filter(|t| t["kind"] == "song").collect();
        if q.is_empty() {
            return;
        }
        let first = q.get(i).cloned();
        if shuffled {
            shuffle(&mut q);
        }
        let q = self.prep_queue(q, &[]);
        let start = if shuffled { 0 } else { first.and_then(|f| q.iter().position(|x| x["videoId"] == f["videoId"])).unwrap_or(0) };
        {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
        }
        log("tracks", json!({ "len": q.len(), "start": start, "shuffle": shuffled }));
        self.set_queue(q, start, None);
        self.play_index(start);
    }

    // ---------------- album / playlist / artist page ----------------

    /// Opens the page of `x` ({browseId, kind, title, thumb}); `push` remembers where we came from.
    pub fn open_page(self: &Rc<Self>, x: Value, push: bool) {
        let Some(id) = x["browseId"].as_str().map(String::from) else { return };
        if push {
            let here = if self.ui.get_page() == DETAIL { Loc::Detail(self.detail_meta.borrow().clone()) } else { Loc::Page(self.ui.get_page()) };
            self.nav.borrow_mut().push(here);
        }
        let kind = x["kind"].as_str().unwrap_or("list").to_string();
        let artist = kind == "artist" || id.starts_with("UC") || id.starts_with("MPLAUC");
        *self.detail_meta.borrow_mut() = json!({ "browseId": id, "kind": kind, "title": x["title"], "thumb": x["thumb"], "tracks": -1 });
        self.ui.set_expanded(false);
        self.ui.set_page(DETAIL);
        self.ui.set_can_back(!self.nav.borrow().is_empty());
        self.fill(DETAIL, vec![]);
        self.ui.set_d_title(s(&x["title"]));
        self.ui.set_d_label(kind_label(&kind, artist).into());
        self.ui.set_d_round(artist);
        self.ui.set_d_artist(artist);
        self.ui.set_d_mix(false);
        self.ui.set_d_can_play(false);
        for f in [AppWindow::set_d_line1, AppWindow::set_d_line2, AppWindow::set_d_line3, AppWindow::set_d_desc] {
            f(&self.ui, "".into());
        }
        self.ui.set_d_msg(tr("Carregando…").into());
        self.st.borrow_mut().detail_accents = None;
        let t0 = x["thumb"].as_str().unwrap_or("").to_string();
        self.ui.set_d_img(self.img(&t0, HEAD));
        self.detail_theme_cached(&t0);
        self.ui.set_loading(true);
        let api = self.api.clone();
        let t0 = Instant::now();
        let id2 = id.clone();
        bg(move || api.page(&id2), move |app, r| {
            if app.detail_meta.borrow()["browseId"].as_str() != Some(&id) {
                return;
            }
            app.ui.set_loading(false);
            match r {
                Ok(pg) => app.show_page(pg, artist, t0),
                Err(e) => {
                    log("error", json!({ "where": "page", "e": e }));
                    app.ui.set_d_msg(tr("Não deu para abrir esta página.").into());
                }
            }
        });
    }

    fn show_page(self: &Rc<Self>, pg: Value, artist: bool, t0: Instant) {
        let h = pg["header"].clone();
        let mut shelves = pg["shelves"].as_array().cloned().unwrap_or_default();
        // Albums / playlists: the track list (first song list) goes first, with the page's art and artist.
        let mut tracks = -1i64;
        if !artist {
            if let Some(ti) = shelves.iter().position(|sh| sh["type"] == "rows" && sh["items"].as_array().map(|a| a.iter().any(|x| x["kind"] == "song")).unwrap_or(false)) {
                let mut sh = shelves.remove(ti);
                let is_album = self.detail_meta.borrow()["kind"] == "album";
                if let Some(a) = sh["items"].as_array_mut() {
                    for t in a.iter_mut() {
                        if t["thumb"].is_null() {
                            t["thumb"] = h["thumb"].clone();
                        }
                        if t["artist"].as_str().unwrap_or("").is_empty() {
                            t["artist"] = h["strapline"].clone();
                        }
                        // Album rows: the album is the page itself.
                        if is_album {
                            t["album"] = Value::Null;
                        }
                    }
                }
                sh["title"] = json!("");
                sh["more"] = json!(true);
                shelves.insert(0, sh);
                tracks = 0;
            }
        }
        let n_songs: usize = shelves.iter().map(|sh| sh["items"].as_array().map(|a| a.iter().filter(|x| x["kind"] == "song").count()).unwrap_or(0)).sum();
        {
            let mut meta = self.detail_meta.borrow_mut();
            meta["header"] = h.clone();
            meta["tracks"] = json!(tracks);
        }
        let title = h["title"].as_str().filter(|t| !t.is_empty()).map(String::from).or_else(|| self.detail_meta.borrow()["title"].as_str().map(String::from));
        self.ui.set_d_title(title.unwrap_or_default().into());
        if artist {
            let mut l2 = vec![];
            for k in ["listeners", "subs"] {
                if let Some(v) = h[k].as_str().filter(|v| !v.is_empty()) {
                    l2.push(if k == "subs" { format!("{v} inscritos") } else { v.to_string() });
                }
            }
            self.ui.set_d_line1("".into());
            self.ui.set_d_line2(l2.join(" • ").into());
            self.ui.set_d_line3("".into());
            self.ui.set_d_mix(h["radioId"].is_string());
        } else {
            self.ui.set_d_line1(s(&h["strapline"]));
            self.ui.set_d_line2(s(&h["subtitle"]));
            self.ui.set_d_line3(s(&h["second"]));
            self.ui.set_d_mix(false);
        }
        let desc: String = h["description"].as_str().unwrap_or("").split("\n").next().unwrap_or("").chars().take(260).collect();
        self.ui.set_d_desc(desc.into());
        let thumb = h["thumb"].as_str().map(String::from).or_else(|| self.detail_meta.borrow()["thumb"].as_str().map(String::from)).unwrap_or_default();
        self.detail_meta.borrow_mut()["headThumb"] = json!(thumb);
        let img = self.img(&thumb, HEAD);
        if img.size().width > 0 || !thumb.is_empty() {
            self.ui.set_d_img(img);
        }
        self.detail_theme_cached(&thumb);
        self.ui.set_d_can_play(n_songs > 0 || h["playlistId"].is_string() || h["shuffleId"].is_string());
        self.ui.set_d_msg(if shelves.is_empty() { tr("Nada por aqui.").into() } else { "".into() });
        log("page", json!({ "ms": t0.elapsed().as_millis(), "kind": self.detail_meta.borrow()["kind"], "title": h["title"],
            "shelves": shelves.iter().map(|x| format!("{}:{}", x["title"].as_str().unwrap_or(""), x["items"].as_array().map(|a| a.len()).unwrap_or(0))).collect::<Vec<_>>(),
            "songs": n_songs, "playlistId": h["playlistId"], "shuffleId": h["shuffleId"], "radioId": h["radioId"] }));
        self.fill(DETAIL, shelves);
    }

    /// Header buttons: 0 Tocar, 1 Aleatório, 2 Mix (artists).
    pub fn detail_play(self: &Rc<Self>, k: i32) {
        let meta = self.detail_meta.borrow().clone();
        let h = &meta["header"];
        log("detail-play", json!({ "k": k, "kind": meta["kind"] }));
        let list = |id: &Value| json!({ "playlistId": id, "title": meta["header"]["title"], "thumb": meta["header"]["thumb"] });
        if k == 2 {
            if h["radioId"].is_string() {
                self.play_list(list(&h["radioId"]));
            }
            return;
        }
        let artist = self.ui.get_d_artist();
        if artist && k == 1 && h["shuffleId"].is_string() {
            return self.play_list(list(&h["shuffleId"]));
        }
        // The page's songs (album/playlist tracks, or an artist's top songs).
        let ti = meta["tracks"].as_i64().unwrap_or(-1);
        let data = self.detail.data.borrow().clone();
        let songs: Vec<Value> = if ti >= 0 {
            data[ti as usize]["items"].as_array().cloned().unwrap_or_default()
        } else {
            data.iter().find(|sh| sh["type"] == "rows").and_then(|sh| sh["items"].as_array().cloned()).unwrap_or_default()
        };
        if songs.iter().any(|x| x["kind"] == "song") {
            self.play_tracks(songs, 0, k == 1);
        } else if let Some(pl) = h["playlistId"].as_str() {
            self.play_list(list(&json!(pl)));
        }
    }

    pub fn back(self: &Rc<Self>) {
        let Some(loc) = self.nav.borrow_mut().pop() else { return };
        log("back", json!({ "to": format!("{loc:?}").chars().take(60).collect::<String>() }));
        match loc {
            Loc::Page(p) => {
                self.ui.set_page(p);
                self.release_detail();
                self.ui.set_can_back(!self.nav.borrow().is_empty());
            }
            Loc::Detail(meta) => {
                let x = json!({ "browseId": meta["browseId"], "kind": meta["kind"], "title": meta["title"], "thumb": meta["thumb"] });
                self.open_page(x, false);
            }
        }
    }

    /// Leaving the album/playlist/artist page: drop its rows and covers (a 300-track playlist holds
    /// a few MB of decoded art). It is reloaded from the network on "Voltar" anyway.
    fn release_detail(&self) {
        if !self.detail.data.borrow().is_empty() {
            self.fill(DETAIL, vec![]);
            self.ui.set_d_img(Default::default());
            *self.detail_meta.borrow_mut() = json!({});
            log("detail-release", json!({}));
        }
    }

    pub fn open_artist(self: &Rc<Self>) {
        let x = {
            let st = self.st.borrow();
            st.idx.and_then(|i| st.queue.get(i)).cloned()
        };
        let Some(x) = x else { return };
        let Some(id) = x["artistId"].as_str() else { return };
        log("open-artist", json!({ "id": id }));
        self.open_page(json!({ "browseId": id, "kind": "artist", "title": song_sub(&x).split(',').next().unwrap_or("") }), true);
    }

    // ---------------- library ----------------

    pub fn set_lib_tab(self: &Rc<Self>, i: i32) {
        let i = (i.max(0) as usize).min(LIB_TABS.len() - 1);
        self.st.borrow_mut().lib_tab = i;
        self.ui.set_lib_tab(i as i32);
        self.load_library();
    }

    /// Library tab (signed in only; anonymous shows the sign-in card in the UI).
    pub fn load_library(self: &Rc<Self>) {
        if !self.st.borrow().logged {
            self.fill(LIBRARY, vec![]);
            log("library", json!({ "logged": false }));
            return;
        }
        let tab = self.st.borrow().lib_tab;
        let (id, grid) = LIB_TABS[tab];
        self.fill(LIBRARY, vec![]);
        self.ui.set_lib_msg(tr("Carregando…").into());
        let api = self.api.clone();
        let t0 = Instant::now();
        bg(move || api.page(id), move |app, r| {
            if app.st.borrow().lib_tab != tab {
                return;
            }
            match r {
                Ok(pg) => {
                    let shelves = library_shelves(&pg, grid);
                    let n: usize = shelves.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum();
                    log("library", json!({ "tab": tab, "ms": t0.elapsed().as_millis(), "shelves": shelves.len(), "items": n, "loggedIn": pg["loggedIn"] }));
                    app.ui.set_lib_msg(if n == 0 { tr("Nada salvo aqui ainda.").into() } else { "".into() });
                    app.fill(LIBRARY, shelves);
                }
                Err(e) => {
                    log("error", json!({ "where": "library", "e": e }));
                    app.ui.set_lib_msg(tr("Não deu para carregar a biblioteca.").into());
                }
            }
        });
    }

    // ---------------- lyrics ----------------

    pub fn set_np_tab(self: &Rc<Self>, i: i32) {
        self.ui.set_np_tab(i);
        log("np-tab", json!({ "tab": i }));
        if i == 1 {
            self.load_lyrics();
        }
        self.lyrics_clock();
    }

    /// Fetches the lyrics of the current track (only while the "Letra" tab is open).
    fn load_lyrics(self: &Rc<Self>) {
        let vid = self.st.borrow().want.clone();
        if vid.is_empty() {
            self.ui.set_lyrics_msg(tr("Toque uma música para ver a letra.").into());
            return;
        }
        if self.lyr.borrow().vid == vid {
            return;
        }
        *self.lyr.borrow_mut() = Lyr { vid: vid.clone(), cur: -1, ..Default::default() };
        self.lyrics_model.set_vec(vec![]);
        self.ui.set_lyrics_source("".into());
        self.ui.set_lyrics_synced(false);
        self.ui.set_lyrics_msg(tr("Carregando letra…").into());
        let api = self.api.clone();
        let t0 = Instant::now();
        let v2 = vid.clone();
        bg(
            move || -> Result<Value, String> {
                match api.lyrics_id(&v2)? {
                    Some(id) => api.lyrics(&id),
                    None => Ok(Value::Null),
                }
            },
            move |app, r| {
                if app.lyr.borrow().vid != vid {
                    return;
                }
                match r {
                    Ok(l) if !l.is_null() => {
                        let lines = l["lines"].as_array().cloned().unwrap_or_default();
                        let synced = l["synced"] == true;
                        log("lyrics", json!({ "id": vid, "ms": t0.elapsed().as_millis(), "synced": synced, "lines": lines.len(), "source": l["source"] }));
                        let st = if synced { 2 } else { 3 };
                        app.lyrics_model.set_vec(lines.iter().map(|x| LyricLine { text: x["t"].as_str().unwrap_or("").trim().into(), st }).collect::<Vec<_>>());
                        {
                            let mut lyr = app.lyr.borrow_mut();
                            lyr.lines = lines;
                            lyr.synced = synced;
                            lyr.cur = -1;
                        }
                        app.ui.set_lyrics_synced(synced);
                        app.ui.set_lyrics_source(s(&l["source"]));
                        app.ui.set_lyrics_msg("".into());
                        app.ui.set_lyrics_y(0.0);
                        app.lyrics_clock();
                    }
                    Ok(_) => {
                        log("lyrics", json!({ "id": vid, "ms": t0.elapsed().as_millis(), "none": true }));
                        app.ui.set_lyrics_msg(tr("Esta música não tem letra no YouTube Music.").into());
                    }
                    Err(e) => {
                        log("error", json!({ "where": "lyrics", "e": e }));
                        app.lyr.borrow_mut().vid.clear();
                        app.ui.set_lyrics_msg(tr("Não deu para carregar a letra.").into());
                    }
                }
            },
        );
    }

    /// Synced lyrics: a 200 ms clock (only while the lyrics are on screen) that highlights the line
    /// being sung and scrolls it to ~1/3 of the panel.
    fn lyrics_clock(self: &Rc<Self>) {
        let on = self.ui.get_expanded() && self.ui.get_np_tab() == 1 && self.lyr.borrow().synced;
        if !on {
            self.lyr_timer.stop();
            return;
        }
        if self.lyr_timer.running() {
            return;
        }
        self.lyr_timer.start(TimerMode::Repeated, Duration::from_millis(200), || with_app(|a| a.lyrics_tick()));
        self.lyrics_tick();
    }

    fn lyrics_tick(self: &Rc<Self>) {
        if !(self.ui.get_expanded() && self.ui.get_np_tab() == 1 && self.lyr.borrow().synced) {
            self.lyr_timer.stop();
            return;
        }
        let ms = {
            let st = self.st.borrow();
            if st.want != self.lyr.borrow().vid {
                return;
            }
            let extra = if st.playing && !st.ad { st.t_at.map(|t| t.elapsed().as_secs_f64().min(1.5)).unwrap_or(0.0) } else { 0.0 };
            ((st.t + extra) * 1000.0) as i64
        };
        let (cur, old, heights) = {
            let lyr = self.lyr.borrow();
            let cur = lyr.lines.iter().rposition(|l| l["ms"].as_i64().map(|m| m <= ms).unwrap_or(false)).map(|i| i as i32).unwrap_or(-1);
            let heights: f32 = lyr.lines.iter().take(cur.max(0) as usize).map(|l| if l["t"].as_str().unwrap_or("").trim().is_empty() { LYR_GAP } else { LYR_LINE }).sum();
            (cur, lyr.cur, heights)
        };
        if cur == old {
            return;
        }
        self.lyr.borrow_mut().cur = cur;
        for i in 0..self.lyrics_model.row_count() {
            let mut r = self.lyrics_model.row_data(i).unwrap();
            let want = match (i as i32).cmp(&cur) {
                std::cmp::Ordering::Less => 0,
                std::cmp::Ordering::Equal => 1,
                std::cmp::Ordering::Greater => 2,
            };
            if r.st != want {
                r.st = want;
                self.lyrics_model.set_row_data(i, r);
            }
        }
        // Panel height ~ window - player bar - paddings - tab row.
        let h = self.ui.window().size().to_logical(self.ui.window().scale_factor()).height;
        let panel = (h - 92.0 - 60.0 - 56.0).max(200.0);
        let y = if cur < 0 { 0.0 } else { -(LYR_PAD + heights - panel * 0.33).max(0.0) };
        self.ui.set_lyrics_y(y);
        log("lyric-line", json!({ "i": cur, "ms": ms, "y": y }));
    }

    // ---------------- queue ----------------

    /// Applies "Preferir música/clipe" (swap to the counterpart version when YouTube gives one), drops
    /// banned tracks, and removes duplicates (same normalized title + artist, or same id) keeping the
    /// preferred version. `existing` is the part of the queue already shown (only used for dedupe).
    fn prep_queue(&self, q: Vec<Value>, existing: &[Value]) -> Vec<Value> {
        let (pref_video, banned) = {
            let st = self.st.borrow();
            (st.prefer_video, st.banned.clone())
        };
        let mut out: Vec<Value> = Vec::new();
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut ids: HashSet<String> = existing.iter().filter_map(|x| x["videoId"].as_str().map(String::from)).collect();
        let old_keys: HashSet<String> = existing.iter().map(norm_key).collect();
        let (mut swapped, mut dups, mut ban) = (0, 0, 0);
        for mut x in q {
            if let Some(alt) = x.get("alt").cloned() {
                if alt.is_object() && is_video(&alt) == pref_video && is_video(&x) != pref_video {
                    let mut a = alt;
                    let mut prim = x.clone();
                    prim.as_object_mut().map(|o| o.remove("alt"));
                    a["alt"] = prim;
                    if a["thumb"].is_null() {
                        a["thumb"] = x["thumb"].clone();
                    }
                    x = a;
                    swapped += 1;
                }
            }
            let id = x["videoId"].as_str().unwrap_or("").to_string();
            if banned.contains(&id) || x["alt"]["videoId"].as_str().map(|a| banned.contains(a)).unwrap_or(false) {
                ban += 1;
                continue;
            }
            if !ids.insert(id) {
                dups += 1;
                continue;
            }
            let k = norm_key(&x);
            if k.len() > 1 && old_keys.contains(&k) {
                dups += 1;
                continue;
            }
            match keys.get(&k) {
                Some(&j) if k.len() > 1 => {
                    dups += 1;
                    // Keep the version matching the preference.
                    if is_video(&out[j]) != pref_video && is_video(&x) == pref_video {
                        out[j] = x;
                    }
                }
                _ => {
                    keys.insert(k, out.len());
                    out.push(x);
                }
            }
        }
        log("queue-prep", json!({ "in": out.len() + dups + ban, "out": out.len(), "swapped": swapped, "dups": dups, "banned": ban,
            "prefer": if pref_video { "OMV" } else { "ATV" },
            "types": out.iter().map(|x| x["mvt"].as_str().unwrap_or("?")).collect::<Vec<_>>().join(",") }));
        out
    }

    /// New queue. With shuffle on, everything after `idx` is shuffled (the order is kept to restore).
    fn set_queue(&self, mut q: Vec<Value>, idx: usize, cont: Option<String>) {
        let shuffled = self.st.borrow().shuffle;
        if shuffled {
            self.st.borrow_mut().unshuffled = Some(q.clone());
            if idx + 1 < q.len() {
                shuffle(&mut q[idx + 1..]);
            }
        } else {
            self.st.borrow_mut().unshuffled = None;
        }
        self.load_queue(q, idx, cont);
    }

    /// Replaces the queue as given (no shuffle bookkeeping).
    fn load_queue(&self, q: Vec<Value>, idx: usize, cont: Option<String>) {
        let rows: Vec<Item> = q.iter().map(|x| self.item(x, ROW)).collect();
        self.queue_model.set_vec(rows);
        {
            let mut st = self.st.borrow_mut();
            st.queue = q;
            st.cont = cont;
            st.idx = Some(idx);
        }
        self.sync_next();
    }

    /// Index that plays after the current one. `auto` = the track ended by itself (repeat one replays it).
    fn next_index(&self, auto: bool) -> Option<usize> {
        let st = self.st.borrow();
        let i = st.idx?;
        let n = st.queue.len();
        if auto && st.repeat == 2 {
            return Some(i);
        }
        if i + 1 < n {
            Some(i + 1)
        } else if st.repeat >= 1 && n > 0 {
            Some(0)
        } else {
            None
        }
    }

    /// Tells the bridge which track comes next, so it can switch right at the end of the current one
    /// (before YouTube Music's own autoplay starts its pick).
    /// At the very end of the queue the app restarts the last track with a fresh radio, so
    /// that track is the "next" one.
    fn sync_next(&self) {
        let j = self.next_index(true).or(self.st.borrow().idx);
        let id = j.and_then(|j| self.st.borrow().queue.get(j).and_then(|x| x["videoId"].as_str().map(String::from))).unwrap_or_default();
        self.cmd(&format!("{{op:'setNext',id:{}}}", serde_json::to_string(&id).unwrap()));
    }

    // ---------------- queue editing ----------------

    /// Moves queue[from] to `to` (the playing track keeps playing; its index follows it).
    pub fn queue_move(self: &Rc<Self>, from: usize, to: usize) {
        let n = self.st.borrow().queue.len();
        if from >= n || to >= n || from == to {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            let x = st.queue.remove(from);
            st.queue.insert(to, x);
            if let Some(i) = st.idx {
                st.idx = Some(if i == from {
                    to
                } else if from < i && to >= i {
                    i - 1
                } else if from > i && to <= i {
                    i + 1
                } else {
                    i
                });
            }
        }
        if let Some(row) = self.queue_model.row_data(from) {
            self.queue_model.remove(from);
            self.queue_model.insert(to, row);
        }
        log("queue-move", json!({ "from": from, "to": to, "idx": self.st.borrow().idx }));
        self.mark_playing();
        self.sync_next();
    }

    /// Removes queue[i] (not the playing track).
    pub fn queue_remove(self: &Rc<Self>, i: usize) {
        let removed = {
            let mut st = self.st.borrow_mut();
            if i >= st.queue.len() || st.idx == Some(i) {
                return;
            }
            let x = st.queue.remove(i);
            if let Some(c) = st.idx {
                if i < c {
                    st.idx = Some(c - 1);
                }
            }
            if let Some(u) = st.unshuffled.as_mut() {
                if let Some(p) = u.iter().position(|y| y["videoId"] == x["videoId"]) {
                    u.remove(p);
                }
            }
            x
        };
        self.queue_model.remove(i);
        log("queue-remove", json!({ "i": i, "title": removed["title"], "idx": self.st.borrow().idx, "len": self.st.borrow().queue.len() }));
        self.mark_playing();
        self.sync_next();
        self.maybe_more();
    }

    /// Shuffle on: the upcoming tracks get a random order; off: the original order comes back (the
    /// playing track kept, tracks removed meanwhile left out, tracks added meanwhile at the end).
    pub fn toggle_shuffle(self: &Rc<Self>) {
        let on = !self.st.borrow().shuffle;
        self.st.borrow_mut().shuffle = on;
        self.ui.set_shuffle(on);
        let (q, idx, cont, orig) = {
            let st = self.st.borrow();
            (st.queue.clone(), st.idx.unwrap_or(0), st.cont.clone(), st.unshuffled.clone())
        };
        if !q.is_empty() {
            if on {
                let mut nq = q.clone();
                if idx + 1 < nq.len() {
                    shuffle(&mut nq[idx + 1..]);
                }
                self.st.borrow_mut().unshuffled = Some(q);
                self.load_queue(nq, idx, cont);
            } else if let Some(orig) = orig {
                let id = |x: &Value| x["videoId"].as_str().unwrap_or("").to_string();
                let have: HashSet<String> = q.iter().map(id).collect();
                let mut nq: Vec<Value> = orig.into_iter().filter(|x| have.contains(&id(x))).collect();
                let inq: HashSet<String> = nq.iter().map(id).collect();
                nq.extend(q.iter().filter(|x| !inq.contains(&id(x))).cloned());
                let cur = q.get(idx).map(id);
                let ni = cur.and_then(|c| nq.iter().position(|x| id(x) == c)).unwrap_or(0);
                self.st.borrow_mut().unshuffled = None;
                self.load_queue(nq, ni, cont);
            }
            self.mark_playing();
        }
        self.set_setting("shuffle", json!(on));
        log("shuffle", json!({ "on": on, "idx": self.st.borrow().idx,
            "order": self.st.borrow().queue.iter().take(12).map(|x| x["title"].as_str().unwrap_or("").chars().take(18).collect::<String>()).collect::<Vec<_>>() }));
    }

    /// Repeat: off -> all -> one -> off.
    pub fn cycle_repeat(&self) {
        let r = (self.st.borrow().repeat + 1) % 3;
        self.st.borrow_mut().repeat = r;
        self.ui.set_repeat(r as i32);
        self.set_setting("repeat", json!(r));
        self.sync_next();
        let mode = ["off", "all", "one"][r as usize];
        log("repeat", json!({ "mode": mode }));
    }

    fn append_queue(&self, more: Vec<Value>, cont: Option<String>) {
        let existing = self.st.borrow().queue.clone();
        let more = self.prep_queue(more, &existing);
        for x in &more {
            self.queue_model.push(self.item(x, ROW));
        }
        {
            let mut st = self.st.borrow_mut();
            if let Some(u) = st.unshuffled.as_mut() {
                u.extend(more.iter().cloned());
            }
            st.queue.extend(more);
            st.cont = cont;
            st.loading_more = false;
        }
        self.sync_next();
    }

    /// Plays a song now and replaces the queue with its radio when `next` answers.
    pub fn start_radio(self: &Rc<Self>, song: Value) {
        let Some(vid) = song["videoId"].as_str().map(String::from) else { return };
        let gen = {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
            st.gen
        };
        self.set_queue(vec![song.clone()], 0, None);
        self.play_index(0);
        let api = self.api.clone();
        let vid2 = vid.clone();
        bg(move || api.next(Some(&vid), None, None), move |app, r| {
            if app.st.borrow().gen != gen {
                return;
            }
            match r {
                Ok(info) => {
                    let mut q = info["queue"].as_array().cloned().unwrap_or_default();
                    // Keep the song that is already playing at the top (the radio usually starts with it).
                    let same = q.iter().position(|x| x["videoId"] == song["videoId"]).map(|p| q.remove(p));
                    let mut first = song.clone();
                    // started from a bare id (link / test driver): take title, artist and cover from the radio
                    let bare = first["title"] == first["videoId"];
                    if bare {
                        if let Some(s) = same {
                            first = s;
                        }
                    }
                    if first["thumb"].is_null() {
                        first["thumb"] = q.first().map(|x| x["thumb"].clone()).unwrap_or(Value::Null);
                    }
                    let mut q = app.prep_queue(q, std::slice::from_ref(&first));
                    q.insert(0, first);
                    log("radio", json!({ "len": q.len(), "cont": info["continuation"].is_string(), "rating": info["rating"] }));
                    if let Some(r) = info["rating"].as_str() {
                        if app.st.borrow().want == vid2 {
                            app.set_rating(r);
                        }
                    }
                    app.set_queue(q, 0, info["continuation"].as_str().map(String::from));
                    app.mark_playing();
                    if bare {
                        if let Some(x) = app.st.borrow().queue.first().cloned() {
                            app.ui.set_now_title(s(&x["title"]));
                            app.ui.set_now_artist(song_sub(&x).into());
                        }
                        app.push_presence();
                        app.mini_sync();
                    }
                }
                Err(e) => log("error", json!({ "where": "radio", "e": e })),
            }
        });
    }

    /// Album / playlist / artist: queue from its playlist (`next`), resolving the id via its page if needed.
    pub fn play_list(self: &Rc<Self>, x: Value) {
        let gen = {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
            st.gen
        };
        self.ui.set_status(trf("Abrindo {}…", &[x["title"].as_str().unwrap_or("")]).into());
        let api = self.api.clone();
        let x2 = x.clone();
        bg(
            move || -> Result<(Vec<Value>, Option<String>), String> {
                let mut pl = x2["playlistId"].as_str().map(String::from);
                let mut page_songs = Vec::new();
                if pl.is_none() {
                    let id = x2["browseId"].as_str().ok_or("no id")?;
                    let page = api.page(id)?;
                    pl = page["header"]["playlistId"].as_str().map(String::from);
                    for sh in page["shelves"].as_array().into_iter().flatten() {
                        page_songs.extend(sh["items"].as_array().into_iter().flatten().filter(|i| i["kind"] == "song").cloned());
                    }
                }
                if let Some(pl) = pl {
                    let info = api.next(None, Some(&pl), None)?;
                    let q = info["queue"].as_array().cloned().unwrap_or_default();
                    if !q.is_empty() {
                        return Ok((q, info["continuation"].as_str().map(String::from)));
                    }
                }
                if page_songs.is_empty() { Err("sem faixas".into()) } else { Ok((page_songs, None)) }
            },
            move |app, r| {
                if app.st.borrow().gen != gen {
                    return;
                }
                match r {
                    Ok((mut q, cont)) => {
                        for t in q.iter_mut() {
                            if t["thumb"].is_null() {
                                t["thumb"] = x["thumb"].clone();
                            }
                        }
                        let q = app.prep_queue(q, &[]);
                        if q.is_empty() {
                            app.ui.set_status(tr("Nada para tocar aqui").into());
                            return;
                        }
                        log("list", json!({ "title": x["title"], "len": q.len() }));
                        app.ui.set_status("".into());
                        app.set_queue(q, 0, cont);
                        app.play_index(0);
                    }
                    Err(e) => {
                        log("error", json!({ "where": "list", "e": e }));
                        app.ui.set_status(trf("Não deu para abrir: {}", &[&e]).into());
                    }
                }
            },
        );
    }

    /// Plays queue[i]: updates the now-playing UI and loads it in the hidden player.
    pub fn play_index(self: &Rc<Self>, i: usize) {
        let Some(x) = self.st.borrow().queue.get(i).cloned() else { return };
        let Some(vid) = x["videoId"].as_str().map(String::from) else { return };
        self.resume.borrow_mut().take();
        {
            let mut st = self.st.borrow_mut();
            st.idx = Some(i);
            st.want = vid.clone();
            // A new start of a track (also the same one again: repeat one, end of queue) can end again.
            st.ended_for.clear();
            st.started = Some(Instant::now());
            st.dur = 0.0;
            st.t = 0.0;
        }
        let thumb_s = art_thumb(&x);
        let thumb = thumb_s.as_str();
        self.ui.set_has_track(true);
        self.ui.set_now_title(s(&x["title"]));
        self.ui.set_now_artist(song_sub(&x).into());
        self.ui.set_now_artist_link(x["artistId"].is_string());
        self.ui.set_now_img(self.img(thumb, BAR));
        self.ui.set_big_src(0);
        self.ui.set_big_img(self.img(thumb, self.big_l.get()));
        self.ui.set_progress(0.0);
        self.ui.set_t_text("0:00".into());
        self.ui.set_d_text(s(&x["duration"]).to_string().into());
        self.apply_cover_theme(thumb);
        self.mark_playing();
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_tooltip(&format!("{} — {}", x["title"].as_str().unwrap_or(""), song_sub(&x)));
        }
        // the list row's own like state first (if it has one); the account check below may confirm it
        let row_rating = x["rating"].as_str().unwrap_or("none").to_string();
        self.st.borrow_mut().rating = row_rating.clone();
        self.ui.set_rating(row_rating.as_str().into());
        // like state of this track from the account (queue items do not carry it)
        if self.ui.get_logged() {
            let (api, v2, v3) = (self.api.clone(), vid.clone(), vid.clone());
            bg(move || api.next(Some(&v2), None, None), move |app, r| {
                let info = match r {
                    Ok(i) => i,
                    Err(e) => return log("rating", json!({ "id": v3, "e": e })),
                };
                log("rating", json!({ "id": v3, "rating": info["rating"], "want": app.st.borrow().want }));
                // "none" from the player does not undo a like the row reported (see parse::list_item)
                let keep_row = info["rating"] == "none" && app.st.borrow().rating != "none";
                if let (Some(r), false) = (info["rating"].as_str(), keep_row) {
                    if app.st.borrow().want == v3 {
                        app.set_rating(r);
                    }
                }
            });
        }
        log("play", json!({ "i": i, "id": vid, "title": x["title"], "mvt": x["mvt"], "row_rating": x["rating"] }));
        let existing = self.player.borrow().clone();
        match existing {
            Some(p) => p.load(&vid),
            None => {
                let m = self.on_msg.borrow().clone().unwrap();
                *self.player.borrow_mut() = Some(Player::start(data_dir().join("webview"), &vid, m));
            }
        }
        self.maybe_more();
        self.sync_next();
        self.push_presence();
        self.mini_sync();
        if self.ui.get_np_tab() == 1 {
            self.load_lyrics();
        }
    }

    /// Fetches the next chunk of a radio/playlist when the end of the queue gets close.
    fn maybe_more(self: &Rc<Self>) {
        let (cont, near, gen) = {
            let st = self.st.borrow();
            let near = st.idx.map(|i| i + 4 >= st.queue.len()).unwrap_or(false);
            (st.cont.clone(), near && !st.loading_more, st.gen)
        };
        let (Some(c), true) = (cont, near) else { return };
        self.st.borrow_mut().loading_more = true;
        let api = self.api.clone();
        let want = self.st.borrow().want.clone();
        bg(move || api.next(Some(&want), None, Some(&c)), move |app, r| {
            if app.st.borrow().gen != gen {
                return;
            }
            match r {
                Ok(info) => {
                    let q = info["queue"].as_array().cloned().unwrap_or_default();
                    log("more", json!({ "n": q.len() }));
                    app.append_queue(q, info["continuation"].as_str().map(String::from));
                    app.mark_playing();
                }
                Err(e) => {
                    app.st.borrow_mut().loading_more = false;
                    log("error", json!({ "where": "more", "e": e }));
                }
            }
        });
    }

    /// Next (+1) / previous (-1) by the user; repeat all wraps around.
    pub fn step(self: &Rc<Self>, d: isize) {
        self.go(d, false)
    }

    /// The track ended by itself: repeat one plays it again.
    fn advance(self: &Rc<Self>) {
        self.go(1, true)
    }

    fn go(self: &Rc<Self>, d: isize, auto: bool) {
        let (idx, n, repeat) = {
            let st = self.st.borrow();
            (st.idx, st.queue.len(), st.repeat)
        };
        let Some(i) = idx else { return };
        let j = if d > 0 {
            self.next_index(auto)
        } else if i > 0 {
            Some(i - 1)
        } else if repeat >= 1 && n > 0 {
            Some(n - 1)
        } else {
            None
        };
        match j {
            Some(j) => self.play_index(j),
            None if d > 0 => {
                // End of the queue: a fresh radio from the last track.
                log("queue-end", json!({ "i": i, "n": n, "radio": true }));
                let cur = self.st.borrow().queue.get(i).cloned();
                if let Some(x) = cur {
                    self.start_radio(x);
                }
            }
            None => log("queue-start", json!({ "i": i })),
        }
    }

    pub fn prev(self: &Rc<Self>) {
        if self.st.borrow().t > 3.0 {
            self.cmd("{op:'seek',t:0}");
        } else {
            self.step(-1);
        }
    }

    /// Highlights the current track in the queue and in the page rows.
    fn mark_playing(&self) {
        let (idx, want) = {
            let st = self.st.borrow();
            (st.idx, st.want.clone())
        };
        for i in 0..self.queue_model.row_count() {
            let mut r = self.queue_model.row_data(i).unwrap();
            let p = Some(i) == idx;
            if r.playing != p {
                r.playing = p;
                self.queue_model.set_row_data(i, r);
            }
        }
        for page in self.pages() {
            let data = page.data.borrow();
            for (si, m) in page.items.borrow().iter().enumerate() {
                for ii in 0..m.row_count() {
                    let p = !want.is_empty() && data[si]["items"][ii]["videoId"].as_str() == Some(&want);
                    let mut r = m.row_data(ii).unwrap();
                    if r.playing != p {
                        r.playing = p;
                        m.set_row_data(ii, r);
                    }
                }
            }
        }
    }

    // ---------------- player control ----------------

    fn cmd(&self, c: &str) {
        if let Some(p) = self.player.borrow().as_ref() {
            p.cmd(c);
        }
    }

    pub fn toggle(self: &Rc<Self>) {
        let resume = self.resume.borrow_mut().take();
        if let Some(song) = resume {
            log("resume-play", json!({ "id": song["videoId"] }));
            return self.start_radio(song);
        }
        let playing = self.st.borrow().playing;
        log("toggle", json!({ "was_playing": playing }));
        self.cmd(if playing { "{op:'pauseVideo'}" } else { "{op:'playVideo'}" });
    }

    pub fn seek(&self, f: f32) {
        let d = self.st.borrow().dur;
        if d > 0.0 && !self.st.borrow().ad {
            let t = (d * f as f64).floor();
            log("seek", json!({ "to": t }));
            self.cmd(&format!("{{op:'seek',t:{t}}}"));
            // show the new position right away (the player's next tick may still carry the old time)
            {
                let mut st = self.st.borrow_mut();
                st.t = t;
                st.t_at = Some(Instant::now());
                st.seek_hold = Some((t, Instant::now()));
            }
            self.ui.set_progress(f);
            self.ui.set_t_text(fmt_t(t).into());
        }
    }

    /// The Now Playing cover changed size on screen: fetch/resize the picture for exactly that size
    /// (rounded up to 24 px steps so a window drag doesn't re-encode on every pixel).
    pub fn big_size(&self, l: f32) {
        let l = l.round().clamp(160.0, BIG);   // the UI already snaps it to 24 px steps
        if (l - self.big_l.get()).abs() < 1.0 {
            return;
        }
        self.big_l.set(l);
        let thumb = { let st = self.st.borrow(); st.idx.and_then(|i| st.queue.get(i)).map(art_thumb) };
        if let Some(t) = thumb {
            let img = self.img(&t, l);
            if img.size().width > 0 {
                self.ui.set_big_img(img);
            }
        }
    }

    /// Text typed in the search box: suggestions after a short pause (200 ms).
    pub fn query_edited(self: &Rc<Self>, q: String) {
        let gen = self.sugg_gen.get() + 1;
        self.sugg_gen.set(gen);
        if q.trim().is_empty() {
            self.ui.set_suggestions(ModelRc::default());
            return;
        }
        let w = Rc::downgrade(self);
        self.sugg_timer.start(TimerMode::SingleShot, Duration::from_millis(200), move || {
            let Some(a) = w.upgrade() else { return };
            if a.sugg_gen.get() != gen {
                return;
            }
            let api = a.api.clone();
            let q2 = q.clone();
            bg(move || api.suggest(&q2), move |app, r| {
                if app.sugg_gen.get() != gen {
                    return;
                }
                let list: Vec<SharedString> = r.unwrap_or_default().into_iter().map(SharedString::from).collect();
                app.ui.set_suggestions(ModelRc::from(Rc::new(VecModel::from(list))));
            });
        });
    }

    pub fn set_volume(&self, f: f32) {
        let f = f.clamp(0.0, 1.0);
        self.st.borrow_mut().volume = f;
        self.ui.set_volume(f);
        if let Some(m) = self.mini.borrow().as_ref() {
            m.win.set_volume(f);
        }
        // Perceptual curve: YouTube's volume is linear 0..100.
        self.cmd(&format!("{{op:'setVolume',args:[{}]}}", (f * f * 100.0).round()));
        self.save_settings();
    }

    /// Only reachable from the "Pular anúncio" button, which only exists while YouTube offers a skip.
    pub fn skip_ad(&self) {
        let can = self.ui.get_can_skip();
        let fake = FAKE_SKIP.load(std::sync::atomic::Ordering::Relaxed);
        // Diagnostics: where the OS cursor is, whether the left button is down and how long ago the
        // last physical input (mouse/keyboard) happened, to tell a real click from anything else.
        let (cursor, lbtn, idle_ms) = unsafe {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VK_LBUTTON};
            use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
            let idle = if GetLastInputInfo(&mut li).as_bool() {
                windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(li.dwTime) as i64
            } else {
                -1
            };
            ((pt.x, pt.y), GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0, idle)
        };
        let wp = self.ui.window().position();
        log("skip-click", json!({ "offered": can, "fake": fake, "cursor": [cursor.0, cursor.1], "win": [wp.x, wp.y],
            "lbtn_down": lbtn, "last_input_ms": idle_ms }));
        if can && !fake {
            if let Some(p) = self.player.borrow().as_ref() {
                p.skip_ad();
            }
        }
    }

    // ---------------- bridge ----------------

    pub fn bridge(self: &Rc<Self>, v: Value) {
        let ev = v["ev"].as_str().unwrap_or("?");
        let p = &v["p"];
        match ev {
            "process-failed" => self.recover_player(),
            "yt-time" => {
                let (t, d) = (p["t"].as_f64().unwrap_or(0.0), p["d"].as_f64().unwrap_or(0.0));
                let ad = p["ad"].as_bool().unwrap_or(false);
                // right after a seek, ignore ticks that still report the old position (up to 2 s)
                let stale = match self.st.borrow().seek_hold {
                    Some((to, at)) => at.elapsed() < Duration::from_millis(2000) && (t - to).abs() > 2.5,
                    None => false,
                };
                if !stale {
                    self.st.borrow_mut().seek_hold = None;
                }
                if !ad && !stale && p["id"].as_str() == Some(&self.st.borrow().want) {
                    {
                        let mut st = self.st.borrow_mut();
                        st.dur = d;
                        st.t = t;
                        st.t_at = Some(Instant::now());
                    }
                    self.ui.set_progress(if d > 0.0 { (t / d) as f32 } else { 0.0 });
                    self.ui.set_t_text(fmt_t(t).into());
                    if d > 0.0 {
                        self.ui.set_d_text(fmt_t(d).into());
                    }
                }
                self.set_playing(p["s"].as_i64() == Some(1));
                if !ad {
                    self.push_presence();
                    // The ad flag only changes on "yt-ad" edges: a missed edge must not leave the
                    // app (and the queue) in "ad" mode while the track is back.
                    if self.st.borrow().ad {
                        log("ad-clear", json!({ "via": "yt-time" }));
                        self.apply_ad(false, false);
                    }
                    // Track over while the ad flag was up (its state-0 edge was ignored then).
                    let (want, ended_for, fresh) = {
                        let st = self.st.borrow();
                        (st.want.clone(), st.ended_for.clone(), st.started.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false))
                    };
                    if p["s"].as_i64() == Some(0) && p["id"].as_str() == Some(&want) && ended_for != want && !fresh {
                        self.st.borrow_mut().ended_for = want.clone();
                        log("ended", json!({ "id": want, "via": "yt-time" }));
                        self.advance();
                    }
                }
                self.mini_sync();
            }
            "yt-state" => {
                let state = p["s"].as_i64().unwrap_or(-1);
                self.set_playing(state == 1);
                let id = p["id"].as_str().unwrap_or("").to_string();
                let (ad, want, ended_for, fresh) = {
                    let st = self.st.borrow();
                    (st.ad, st.want.clone(), st.ended_for.clone(), st.started.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false))
                };
                if state == 0 && !ad && id == want && ended_for != want && !fresh {
                    self.st.borrow_mut().ended_for = want;
                    log("ended", json!({ "id": id, "early": p["early"] }));
                    self.advance();
                }
            }
            "yt-ad" => {
                let ad = p["ad"].as_bool().unwrap_or(false);
                let cd = (p["cd"].as_i64().unwrap_or(-1) as i32, p["left"].as_i64().unwrap_or(-1) as i32);
                if cd != self.ad_cd.get() {
                    self.ad_cd_at.set(Instant::now());
                }
                self.ad_cd.set(cd);
                self.apply_ad(ad, ad && p["skip"].as_bool().unwrap_or(false));
            }
            "yt-ad-stale" => {
                // The bridge's watchdog dropped an ad that looks stale (never a skip). If our track had
                // already reached its end, move on. Otherwise give it 4 s: if the track is not playing
                // and moving by then, reload it to unstick the page.
                self.apply_ad(false, false);
                let (want, t, d, ended_for) = {
                    let st = self.st.borrow();
                    (st.want.clone(), st.t, st.dur, st.ended_for.clone())
                };
                let near_end = d > 0.0 && t >= d - 3.0;
                log("ad-stale", json!({ "why": p["why"], "near_end": near_end, "t": t, "d": d }));
                if near_end && ended_for != want {
                    self.st.borrow_mut().ended_for = want;
                    self.advance();
                } else if !want.is_empty() {
                    let w = Rc::downgrade(self);
                    Timer::single_shot(Duration::from_secs(4), move || {
                        let Some(a) = w.upgrade() else { return };
                        let (same, playing, t2) = {
                            let st = a.st.borrow();
                            (st.want == want, st.playing && !st.ad, st.t)
                        };
                        let moving = playing && (t2 - t).abs() > 1.0;
                        log("ad-stale-check", json!({ "playing": playing, "moving": moving, "reload": same && !moving }));
                        if same && !moving {
                            a.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&want).unwrap()));
                        }
                    });
                }
            }
            "yt-foreign" => {
                // YouTube Music started its own pick (autoplay): our queue takes over right away.
                let want = self.st.borrow().want.clone();
                if !want.is_empty() && p["id"].as_str() != Some(&want) {
                    self.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&want).unwrap()));
                }
            }
            "yt-ready" => {
                self.refresh_cookies();
                let vol = self.st.borrow().volume;
                self.set_volume(vol);
                // A track picked while the page was still loading.
                let want = self.st.borrow().want.clone();
                if !want.is_empty() && p["id"].as_str() != Some(&want) {
                    self.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&want).unwrap()));
                }
            }
            "yt-cfg" => {
                let mut c = self.api.cfg.lock().unwrap();
                c.client_version = p["clientVersion"].as_str().map(String::from).or(c.client_version.take());
                c.visitor_data = p["visitorData"].as_str().map(String::from).or(c.visitor_data.take());
            }
            "yt-error" => {
                let id = p["id"].as_str().unwrap_or("").to_string();
                if id == self.st.borrow().want {
                    // The player sometimes reports an error and then plays fine: only skip if the track
                    // really did not move, and never leave the notice on screen.
                    let t0 = self.st.borrow().t;
                    self.ui.set_status(tr("Faixa indisponível, pulando…").into());
                    let w = Rc::downgrade(self);
                    Timer::single_shot(Duration::from_millis(1500), move || {
                        if let Some(a) = w.upgrade() {
                            let (same, moving) = { let st = a.st.borrow(); (st.want == id, st.playing && st.t > t0 + 0.4) };
                            a.ui.set_status("".into());
                            log("yt-error-check", json!({ "id": id, "skip": same && !moving }));
                            if same && !moving {
                                a.step(1);
                            }
                        }
                    });
                }
            }
            "yt-media" => match p.as_str() {
                Some("next") => self.step(1),
                Some("prev") => self.prev(),
                _ => {}
            },
            _ => {}
        }
        // yt-time is logged too (once per second): the test driver reads playback progress from it.
        log(ev, p.clone());
    }

    fn apply_ad(self: &Rc<Self>, ad: bool, skip: bool) {
        self.st.borrow_mut().ad = ad;
        self.push_presence();
        self.ui.set_ad(ad);
        self.ui.set_can_skip(skip);
        if let Some(pl) = self.player.borrow().as_ref() {
            pl.set_ad(ad);
        }
        self.mini_sync();
        self.toast_sync();
    }

    /// Settings language picker: 0 = Windows language, then crate::i18n::LANGS.
    pub fn set_lang(self: &Rc<Self>, i: i32) {
        let i = i.clamp(0, crate::i18n::LANGS.len() as i32);
        let setting = if i == 0 { "auto" } else { crate::i18n::LANGS[i as usize - 1] };
        let code = crate::i18n::resolve(setting);
        let changed = code != crate::i18n::current();
        crate::i18n::set(code);
        self.ui.set_lang_index(i);
        self.set_setting("lang", json!(setting));
        log("lang", json!({ "setting": setting, "code": code }));
        if !changed {
            return;
        }
        if let Some(t) = self.tray.borrow().as_ref() {
            t.relabel();
        }
        let opts = self.ui.get_theme_opts();
        for (r, name) in theme_names().into_iter().enumerate() {
            if let Some(mut o) = opts.row_data(r) {
                o.name = name.into();
                opts.set_row_data(r, o);
            }
        }
        // Texts computed in Rust are not re-rendered; YouTube's own shelf titles follow `hl` on reload.
        self.ui.set_status("".into());
        self.load_home();
    }

    pub fn set_skip_mode(self: &Rc<Self>, m: i32) {
        let m = m.clamp(0, 2);
        self.skip_mode.set(m);
        self.ui.set_skip_mode(m);
        self.set_setting("skip_mode", json!(m));
        self.toast_sync();
    }

    /// Corner notice while an ad plays (skip mode 1/2); with mode 2 it also clicks YouTube's own skip
    /// button once YouTube offers it (at most 3 tries per ad, 1.5 s apart).
    fn toast_sync(self: &Rc<Self>) {
        let mode = self.skip_mode.get();
        let fake = FAKE_SKIP.load(std::sync::atomic::Ordering::Relaxed);
        let ad = self.st.borrow().ad || fake;
        let skip = self.ui.get_can_skip();
        if mode == 0 || !ad {
            self.toast_watch.stop();
            // a shown Slint window stays alive on its own: hide it before dropping the handle
            if let Some(t) = self.toast.borrow_mut().take() {
                let _ = t.hide();
            }
            self.auto_skip.set((0, None));
            self.toast_hidden.set(false);
            return;
        }
        let (cd, left) = self.ad_cd.get();
        if self.toast_hidden.get() {
            // the ad flag can linger after a skip: stay hidden until a new ad counts down
            if !skip && cd > 0 {
                self.toast_hidden.set(false);
                self.auto_skip.set((0, None));
            } else {
                return;
            }
        }
        if self.toast.borrow().is_none() {
            match crate::SkipToast::new() {
                Ok(t) => {
                    let w = Rc::downgrade(self);
                    t.on_skip(move || {
                        if let Some(a) = w.upgrade() {
                            a.skip_ad();
                            a.toast_hide_later();
                        }
                    });
                    let w = Rc::downgrade(self);
                    t.on_dismiss(move || {
                        if let Some(a) = w.upgrade() {
                            // hidden for this ad only
                            a.toast_hide();
                        }
                    });
                    if let Some(p) = self.st.borrow().shown {
                        put_theme(&t.global::<Theme>(), &p);
                    }
                    let k = t.window().scale_factor();
                    let (pw, ph) = ((300.0 * k).round() as i32, (64.0 * k).round() as i32);
                    let (wx, wy, ww, wh) = crate::mini::work_area(0, 0);
                    let (x, y) = (wx + ww - pw - 16, wy + wh - ph - 16);
                    t.window().set_position(slint::PhysicalPosition::new(x, y));
                    if t.show().is_ok() {
                        if let Some(h) = crate::player::hwnd_of(t.window()) {
                            unsafe {
                                use windows::Win32::UI::WindowsAndMessaging::*;
                                // no taskbar button and never takes the focus from what the user is doing
                                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize);
                                let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, pw, ph, SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_NOACTIVATE);
                            }
                        }
                    }
                    log("skip-toast", json!({ "open": true, "mode": mode }));
                    // The ad flag can linger after the ad ended: once the countdown has not moved for
                    // 2.5 s (a playing ad changes it every second), the notice hides itself.
                    self.ad_cd_at.set(Instant::now());
                    let w = Rc::downgrade(self);
                    self.toast_watch.start(TimerMode::Repeated, Duration::from_millis(500), move || {
                        let Some(a) = w.upgrade() else { return };
                        if a.ad_cd_at.get().elapsed() > Duration::from_millis(2500) && !a.toast_hidden.get()
                            && !FAKE_SKIP.load(std::sync::atomic::Ordering::Relaxed) {
                            log("skip-toast", json!({ "hide": "stalled", "cd": a.ad_cd.get() }));
                            a.toast_hide();
                        }
                    });
                    *self.toast.borrow_mut() = Some(t);
                }
                Err(e) => log("error", json!({ "where": "skip-toast", "e": e.to_string() })),
            }
        }
        if let Some(t) = self.toast.borrow().as_ref() {
            t.set_count(if fake && !skip { 3 } else { cd });
            t.set_left(left);
            t.set_can_skip(skip);
            t.set_auto(mode == 2);
        }
        if mode == 2 && skip && !fake {
            let (n, last) = self.auto_skip.get();
            if n < 3 && last.map(|t| t.elapsed() > Duration::from_millis(1500)).unwrap_or(true) {
                self.auto_skip.set((n + 1, Some(Instant::now())));
                log("auto-skip", json!({ "try": n + 1 }));
                if let Some(p) = self.player.borrow().as_ref() {
                    p.skip_ad();
                }
                self.toast_hide_later();
            }
        }
    }

    /// Hides the notice for the current ad: the window is hidden right away (Win32) and dropped on the
    /// next turn of the event loop (never from inside its own callback).
    fn toast_hide(self: &Rc<Self>) {
        self.toast_hidden.set(true);
        self.toast_watch.stop();
        if let Some(t) = self.toast.borrow().as_ref() {
            if let Some(h) = crate::player::hwnd_of(t.window()) {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(h, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
                }
            }
        }
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(0), move || {
            if let Some(a) = w.upgrade() {
                if a.toast_hidden.get() {
                    if let Some(t) = a.toast.borrow_mut().take() {
                        let _ = t.hide();
                    }
                }
            }
        });
    }

    /// After a skip was sent: the notice goes away 1.5 s later even if the ad flag is slow to drop.
    fn toast_hide_later(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(1500), move || {
            if let Some(a) = w.upgrade() {
                a.toast_hide();
            }
        });
    }

    // ---------------- tray mini player ----------------

    /// Tray click: opens the mini player at the icon, or closes it. A click right after it closed by
    /// losing the focus is that same click (the tray took the focus), so it does not reopen it.
    pub fn toggle_mini(self: &Rc<Self>, anchor: Option<(i32, i32)>) {
        if self.mini.borrow().is_some() {
            return self.close_mini("toggle");
        }
        if let Some(t) = self.mini_closed_at.get() {
            if t.elapsed() < Duration::from_millis(350) {
                log("mini", json!({ "ignored": "just closed" }));
                return;
            }
        }
        let on_lost = || {
            with_app(|a| {
                if !a.mini_pinned.get() {
                    a.close_mini("focus");
                }
            })
        };
        match Mini::open(&data_dir(), anchor, on_lost) {
            Ok(m) => {
                let w = Rc::downgrade(self);
                m.win.on_act(move |op| {
                    if let Some(a) = w.upgrade() {
                        a.mini_act(op.as_str());
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_drag(move || {
                    if let Some(a) = w.upgrade() {
                        if let Some(m) = a.mini.borrow().as_ref() {
                            m.drag();
                        }
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_resize(move |ht| {
                    if let Some(a) = w.upgrade() {
                        if let Some(m) = a.mini.borrow().as_ref() {
                            m.resize(ht);
                        }
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_set_volume(move |f| {
                    if let Some(a) = w.upgrade() {
                        a.set_volume(f);
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_cover_size(move |l| {
                    if let Some(a) = w.upgrade() {
                        a.mini_cover(l);
                    }
                });
                // the init cover-size fired before the handler existed: take the real size now
                let l = m.win.get_cover();
                self.mini_l.set(((l / 8.0).round() * 8.0).clamp(64.0, 520.0));
                if let Some(h) = crate::player::hwnd_of(m.win.window()) {
                    crate::fx::apply(h, self.ui.get_fx_mini());
                }
                *self.mini.borrow_mut() = Some(m);
                let shown = self.st.borrow().shown;
                if let Some(p) = shown {
                    self.put_palette(&p);
                }
                self.mini_sync();
            }
            Err(e) => log("error", json!({ "where": "mini", "e": e })),
        }
    }

    /// The mini player's cover changed size (window resized): render the picture at that size.
    fn mini_cover(&self, l: f32) {
        let l = ((l / 8.0).round() * 8.0).clamp(64.0, 520.0);
        if (l - self.mini_l.get()).abs() < 1.0 {
            return;
        }
        self.mini_l.set(l);
        let thumb = { let st = self.st.borrow(); st.idx.and_then(|i| st.queue.get(i)).map(art_thumb) };
        if let (Some(t), Some(m)) = (thumb, self.mini.borrow().as_ref()) {
            let img = self.img(&t, l);
            if img.size().width > 0 {
                m.win.set_img(img);
            }
        }
    }

    /// Deferred drop: this can run inside the mini window's own callbacks / timer.
    pub fn close_mini(&self, why: &str) {
        let m = self.mini.borrow_mut().take();
        if let Some(m) = m {
            m.save_pos(&data_dir());
            let _ = m.win.hide();
            self.mini_closed_at.set(Some(Instant::now()));
            log("mini", json!({ "closed": why }));
            Timer::single_shot(Duration::from_millis(50), move || drop(m));
            compact_heap_soon();
        }
    }

    fn mini_act(self: &Rc<Self>, op: &str) {
        log("mini-act", json!({ "op": op }));
        match op {
            "prev" => self.prev(),
            "next" => self.step(1),
            "toggle" => self.toggle(),
            "like" => self.like(),
            "dislike" => self.dislike(),
            "open" => {
                self.close_mini("open");
                self.show_window();
            }
            "close" => self.close_mini("esc"),
            "skip" => self.skip_ad(),
            _ => {}
        }
    }

    /// Pushes the current state to the mini player (no-op while it is closed).
    fn mini_sync(&self) {
        let m = self.mini.borrow();
        let Some(m) = m.as_ref() else { return };
        let w = &m.win;
        let st = self.st.borrow();
        let x = st.idx.and_then(|i| st.queue.get(i));
        w.set_has_track(x.is_some());
        if let Some(x) = x {
            let thumb_s = art_thumb(x);
            let thumb = thumb_s.as_str();
            if w.get_track_title() != s(&x["title"]) || w.get_thumb() != thumb {
                w.set_track_title(s(&x["title"]));
                w.set_artist(song_sub(x).into());
                w.set_thumb(thumb.into());
                w.set_img(self.img(thumb, self.mini_l.get()));
            }
        }
        w.set_playing(st.playing);
        w.set_ad(st.ad || FAKE_MINI_AD.load(std::sync::atomic::Ordering::Relaxed));
        w.set_can_skip(self.ui.get_can_skip());
        w.set_volume(st.volume);
        w.set_rating(st.rating.as_str().into());
        w.set_progress(if st.dur > 0.0 { (st.t / st.dur) as f32 } else { 0.0 });
    }

    fn set_playing(&self, playing: bool) {
        if self.st.borrow().playing != playing || self.ui.get_playing() != playing {
            self.st.borrow_mut().playing = playing;
            self.ui.set_playing(playing);
            if let Some(t) = self.tray.borrow().as_ref() {
                t.set_playing(playing);
            }
            self.push_presence();
            self.mini_sync();
        }
    }

    // ---------------- discord ----------------

    /// Sends the current track to the Discord worker when something visible changed (track, play state,
    /// like, duration, or the position jumped more than 2 s from the wall clock, i.e. a seek).
    fn push_presence(&self) {
        let p = {
            let st = self.st.borrow();
            let Some(x) = st.idx.and_then(|i| st.queue.get(i)) else { return };
            Presence {
                video_id: st.want.clone(),
                title: x["title"].as_str().unwrap_or("").into(),
                artist: song_sub(x),
                thumb: art_thumb(x),
                playing: st.playing && !st.ad,
                start: discord::now_secs() - st.t.max(0.0) as i64,
                d: st.dur,
                liked: st.rating == "like",
                badge: self.badge_url(&st),
            }
        };
        let same = self.st.borrow().presence.as_ref().map(|o| {
            o.video_id == p.video_id && o.title == p.title && o.playing == p.playing && o.liked == p.liked && o.badge == p.badge
                && (o.d - p.d).abs() < 1.5 && (!p.playing || (o.start - p.start).abs() <= 2)
        });
        if same == Some(true) {
            return;
        }
        self.st.borrow_mut().presence = Some(p.clone());
        self.discord.update(p);
    }

    /// Liked badge: chosen style, in the chosen hue or (auto) the hue nearest to the current accent.
    fn badge_url(&self, st: &St) -> String {
        let style = self.ui.get_badge_style().clamp(0, 1) as usize;
        let c = self.ui.get_badge_color();
        let hue = if c > 0 { (c - 1) as usize } else { st.badge_auto };
        discord::badge_url(style, hue)
    }

    pub fn set_badge(&self, style: i32, color: i32) {
        self.ui.set_badge_style(style.clamp(0, 1));
        self.ui.set_badge_color(color.clamp(0, discord::BADGE_GRADIENTS.len() as i32));
        self.set_setting("discord_badge", json!([style, color]));
        self.push_presence();
    }

    fn discord_config(&self) {
        let s = self.settings.borrow();
        let on = s["discord"].as_bool().unwrap_or(true);
        let bar = discord::Bar::from_str(s["discord_bar"].as_str().unwrap_or("full"));
        drop(s);
        self.ui.set_discord_on(on);
        self.ui.set_discord_bar(match bar {
            discord::Bar::Full => 0,
            discord::Bar::Elapsed => 1,
            discord::Bar::None => 2,
        });
        self.discord.config(on, bar);
        log("discord-config", json!({ "on": on, "bar": bar.as_str() }));
    }

    pub fn set_discord(&self, on: bool) {
        self.set_setting("discord", json!(on));
        self.discord_config();
    }

    pub fn set_discord_bar(&self, i: i32) {
        let b = match i {
            1 => discord::Bar::Elapsed,
            2 => discord::Bar::None,
            _ => discord::Bar::Full,
        };
        self.set_setting("discord_bar", json!(b.as_str()));
        self.discord_config();
    }

    // ---------------- like / dislike ----------------

    fn set_rating(&self, r: &str) {
        {
            // remembered on the queue item too, so playing it again starts from the new state
            let mut st = self.st.borrow_mut();
            st.rating = r.into();
            if let Some(i) = st.idx {
                if let Some(x) = st.queue.get_mut(i) {
                    x["rating"] = json!(r);
                }
            }
        }
        self.ui.set_rating(r.into());
        self.push_presence();
        self.mini_sync();
    }

    pub fn toast(&self, msg: &str) {
        log("toast", json!({ "msg": msg }));
        self.ui.set_toast(msg.into());
        self.toast_t.start(TimerMode::SingleShot, Duration::from_millis(4500), || with_app(|a| a.ui.set_toast("".into())));
    }

    pub fn like(self: &Rc<Self>) {
        let (id, was, ad) = {
            let st = self.st.borrow();
            (st.want.clone(), st.rating.clone(), st.ad)
        };
        if id.is_empty() || ad {
            return;
        }
        let now = if was == "like" { "none" } else { "like" };
        self.set_rating(now);
        let api = self.api.clone();
        let action = if now == "like" { "like" } else { "removelike" };
        log("rate", json!({ "id": id, "action": action }));
        bg(move || api.rate(&id, action).map(|_| id), move |app, r| match r {
            Ok(id) => log("rate-ok", json!({ "id": id, "action": action })),
            Err(e) => {
                log("rate-error", json!({ "action": action, "e": e }));
                app.set_rating(&was);
                app.toast(&rate_error(&e, false));
            }
        });
    }

    /// YTM dislike: takes the track out of recommendations; here it is also banned from future queues
    /// and skipped right away.
    pub fn dislike(self: &Rc<Self>) {
        let (id, ad) = {
            let st = self.st.borrow();
            (st.want.clone(), st.ad)
        };
        if id.is_empty() || ad {
            return;
        }
        let api = self.api.clone();
        log("rate", json!({ "id": id, "action": "dislike" }));
        bg(move || api.rate(&id, "dislike").map(|_| id), move |app, r| match r {
            Ok(id) => {
                log("rate-ok", json!({ "id": id, "action": "dislike" }));
                app.ban(&id);
                app.toast(&tr("Não vamos recomendar mais essa música. Pulando…"));
                if app.st.borrow().want == id {
                    app.step(1);
                }
            }
            Err(e) => {
                log("rate-error", json!({ "action": "dislike", "e": e }));
                app.toast(&rate_error(&e, true));
            }
        });
    }

    fn ban(&self, id: &str) {
        {
            let mut st = self.st.borrow_mut();
            st.banned.insert(id.to_string());
        }
        let mut list: Vec<Value> = self.settings.borrow()["banned"].as_array().cloned().unwrap_or_default();
        list.retain(|x| x.as_str() != Some(id));
        list.push(json!(id));
        if list.len() > 1000 {
            list.drain(..list.len() - 1000);
        }
        self.set_setting("banned", json!(list));
        // Drop later copies of it from the queue (the current one is skipped by the caller).
        let (idx, q) = {
            let st = self.st.borrow();
            (st.idx.unwrap_or(0), st.queue.clone())
        };
        let mut keep = Vec::new();
        let mut new_idx = idx;
        for (i, x) in q.into_iter().enumerate() {
            if i > idx && x["videoId"].as_str() == Some(id) {
                continue;
            }
            if i == idx {
                new_idx = keep.len();
            }
            keep.push(x);
        }
        let cont = self.st.borrow().cont.clone();
        if let Some(u) = self.st.borrow_mut().unshuffled.as_mut() {
            u.retain(|x| x["videoId"].as_str() != Some(id));
        }
        self.load_queue(keep, new_idx, cont);
        self.mark_playing();
    }

    /// Startup: the last song of the account history goes to the player bar, paused (cover, colors,
    /// like), so play picks up from there. Skipped when something is already playing.
    fn load_resume(self: &Rc<Self>) {
        if !self.st.borrow().want.is_empty() {
            return;
        }
        let api = self.api.clone();
        bg(move || api.page("FEmusic_history"), |app, r| {
            let pg = match r {
                Ok(p) => p,
                Err(e) => return log("error", json!({ "where": "resume", "e": e })),
            };
            let first = pg["shelves"].as_array().into_iter().flatten()
                .flat_map(|sh| sh["items"].as_array().cloned().unwrap_or_default())
                .find(|x| x["videoId"].is_string());
            let Some(x) = first else { return };
            if !app.st.borrow().want.is_empty() {
                return;
            }
            log("resume", json!({ "id": x["videoId"], "title": x["title"] }));
            let thumb = art_thumb(&x);
            app.ui.set_has_track(true);
            app.ui.set_now_title(s(&x["title"]));
            app.ui.set_now_artist(song_sub(&x).into());
            app.ui.set_now_artist_link(x["artistId"].is_string());
            app.ui.set_now_img(app.img(&thumb, BAR));
            app.ui.set_big_src(0);
            app.ui.set_big_img(app.img(&thumb, app.big_l.get()));
            app.ui.set_progress(0.0);
            app.ui.set_t_text("0:00".into());
            app.ui.set_d_text(s(&x["duration"]).to_string().into());
            let rating = x["rating"].as_str().unwrap_or("none").to_string();
            app.st.borrow_mut().rating = rating.clone();
            app.ui.set_rating(rating.as_str().into());
            app.apply_cover_theme(&thumb);
            *app.resume.borrow_mut() = Some(x);
        });
    }

    // ---------------- account ----------------

    /// Puts the profile's Google cookies into the InnerTube client (empty map = anonymous) and refreshes
    /// what depends on the session (account chip, home).
    fn apply_cookies(self: &Rc<Self>, c: HashMap<String, String>, reload_home: bool) {
        let logged = pl::is_logged(&c);
        log("auth", json!({ "logged": logged, "cookies": c.len() }));
        *self.api.cookies.lock().unwrap() = if logged { c } else { HashMap::new() };
        self.st.borrow_mut().logged = logged;
        self.ui.set_logged(logged);
        self.set_setting("logged", json!(logged));
        if logged {
            let api = self.api.clone();
            bg(move || api.account(), |app, r| match r {
                Ok(a) => {
                    log("account", json!({ "has_name": a["name"].as_str().map(|n| !n.is_empty()), "has_photo": a["photo"].as_str().map(|n| !n.is_empty()) }));
                    app.ui.set_account_name(s(&a["name"]));
                    app.ui.set_account_handle(s(&a["handle"]));
                    let photo = a["photo"].as_str().unwrap_or("").to_string();
                    *app.account_photo.borrow_mut() = photo.clone();
                    app.ui.set_account_img(app.img(&photo, AVATAR));
                }
                Err(e) => log("error", json!({ "where": "account", "e": e })),
            });
            self.load_resume();
        } else {
            self.ui.set_account_name("".into());
            self.ui.set_account_handle("".into());
            self.ui.set_account_img(Default::default());
            self.account_photo.borrow_mut().clear();
        }
        if reload_home {
            self.load_home();
        }
        if self.ui.get_page() == LIBRARY || !self.library.data.borrow().is_empty() {
            self.load_library();
        }
    }

    /// Startup with a saved session: reads the cookies through a short-lived hidden WebView2 (the
    /// player only exists after the first play), then drops it.
    fn probe_cookies(self: &Rc<Self>) {
        let t0 = Instant::now();
        let ready = Box::new(move || {
            with_app(|a| {
                let slot = match a.probe.borrow().as_ref() {
                    Some(p) => p.wv.clone(),
                    None => return,
                };
                let wv = slot.borrow();
                let Some(wv) = wv.as_ref() else { return };
                pl::get_cookies(wv, move |r| {
                    with_app(|a| {
                        log("probe", json!({ "ms": t0.elapsed().as_millis(), "ok": r.is_ok() }));
                        // Never destroy a WebView2 inside one of its own callbacks.
                        let p = a.probe.borrow_mut().take();
                        Timer::single_shot(Duration::from_millis(200), move || drop(p));
                        match r {
                            Ok(c) => a.apply_cookies(c, true),
                            Err(e) => {
                                log("error", json!({ "where": "probe", "e": e }));
                                a.load_home();
                            }
                        }
                    })
                });
            })
        });
        match Probe::new(&data_dir().join("webview"), ready) {
            Ok(p) => *self.probe.borrow_mut() = Some(p),
            Err(e) => {
                log("error", json!({ "where": "probe", "e": e }));
                self.load_home();
            }
        }
    }

    /// Opens the Google sign-in window (the user types their credentials there, never the app).
    pub fn login(self: &Rc<Self>) {
        if let Some(l) = self.login.borrow().as_ref() {
            let _ = l.host.show();
            log("login", json!({ "focus": true }));
            return;
        }
        let on_page: Rc<dyn Fn(String)> = Rc::new(|url: String| {
            let host = url.split("://").nth(1).and_then(|r| r.split(['/', '?']).next()).unwrap_or("").to_string();
            log("login-page", json!({ "host": host }));
            if host != "music.youtube.com" {
                return;
            }
            with_app(|a| {
                let slot = match a.login.borrow().as_ref() {
                    Some(l) => l.wv.clone(),
                    None => return,
                };
                let wv = slot.borrow();
                let Some(wv) = wv.as_ref() else { return };
                pl::get_cookies(wv, |r| {
                    with_app(|a| match r {
                        Ok(c) if pl::is_logged(&c) => {
                            log("login", json!({ "done": true }));
                            a.close_login();
                            a.apply_cookies(c, true);
                            a.reload_player();
                            a.toast(&tr("Conectado à sua conta."));
                        }
                        Ok(_) => log("login", json!({ "on_ytm_without_session": true })),
                        Err(e) => log("error", json!({ "where": "login-cookies", "e": e })),
                    })
                });
            });
        });
        let on_close = || {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.close_login()));
        };
        match Login::open(&data_dir().join("webview"), on_page, on_close) {
            Ok(l) => {
                *self.login.borrow_mut() = Some(l);
                self.ui.set_login_open(true);
                log("login", json!({ "open": true, "url": pl::LOGIN_URL }));
            }
            Err(e) => {
                log("error", json!({ "where": "login", "e": e }));
                self.toast(&tr("Não deu para abrir a janela de login."));
            }
        }
    }

    /// Deferred: it can be called from the login WebView2's own callbacks.
    pub fn close_login(&self) {
        let l = self.login.borrow_mut().take();
        self.ui.set_login_open(false);
        if let Some(l) = l {
            let _ = l.host.hide();
            log("login", json!({ "closed": true }));
            // Never destroy the window while its WebView2 is still being created (that build pumps
            // messages, and losing its HWND mid-way took the shared browser process, and the player,
            // down): wait until it exists, or give up waiting after ~10 s.
            let l = RefCell::new(Some(l));
            let n = Cell::new(0);
            let t = Rc::new(Timer::default());
            let t2 = t.clone();
            t.start(TimerMode::Repeated, Duration::from_millis(200), move || {
                n.set(n.get() + 1);
                let built = l.borrow().as_ref().map(|l| l.wv.borrow().is_some()).unwrap_or(true);
                if built || n.get() > 50 {
                    drop(l.borrow_mut().take());
                    t2.stop();
                }
            });
            std::mem::forget(t);
        }
    }

    /// The player's WebView2 died: drop it and start a fresh one on the current track.
    fn recover_player(self: &Rc<Self>) {
        let Some(old) = self.player.borrow_mut().take() else { return };
        pl::reset_env();
        self.set_playing(false);
        Timer::single_shot(Duration::from_millis(200), move || drop(old));
        let (want, t) = { let st = self.st.borrow(); (st.want.clone(), st.t) };
        log("player-recover", json!({ "id": want, "t": t }));
        if want.is_empty() {
            return;
        }
        let Some(m) = self.on_msg.borrow().clone() else { return };
        let me = self.clone();
        // resume where it stopped (watch URL &t=)
        let first = if t >= 2.0 { format!("{want}&t={}s", t as u64) } else { want };
        Timer::single_shot(Duration::from_millis(600), move || {
            if me.player.borrow().is_none() {
                *me.player.borrow_mut() = Some(Player::start(data_dir().join("webview"), &first, m));
            }
        });
    }

    fn reload_player(&self) {
        let want = self.st.borrow().want.clone();
        if let Some(p) = self.player.borrow().as_ref() {
            if !want.is_empty() {
                p.reload(&want);
            }
        }
    }

    /// Signs out: deletes the profile's cookies (player WebView2, or a short-lived probe when the player
    /// does not exist), goes back to anonymous.
    pub fn logout(self: &Rc<Self>) {
        let has_player = self.player.borrow().is_some();
        if has_player {
            let r = self.player.borrow().as_ref().map(|p| p.delete_cookies()).unwrap_or(Ok(()));
            log("logout", json!({ "ok": r.is_ok(), "e": r.err(), "via": "player" }));
        } else {
            let ready = Box::new(|| {
                with_app(|a| {
                    let slot = match a.probe.borrow().as_ref() {
                        Some(p) => p.wv.clone(),
                        None => return,
                    };
                    let r = slot.borrow().as_ref().map(pl::delete_all_cookies).unwrap_or(Ok(()));
                    log("logout", json!({ "ok": r.is_ok(), "e": r.err(), "via": "probe" }));
                    // Let the deletion reach the profile before the probe goes away.
                    Timer::single_shot(Duration::from_millis(1500), || with_app(|a| drop(a.probe.borrow_mut().take())));
                })
            });
            match Probe::new(&data_dir().join("webview"), ready) {
                Ok(p) => *self.probe.borrow_mut() = Some(p),
                Err(e) => log("error", json!({ "where": "logout", "e": e })),
            }
        }
        self.api.cfg.lock().unwrap().visitor_data = None;
        self.apply_cookies(HashMap::new(), true);
        self.reload_player();
        self.toast(&tr("Você saiu da conta."));
    }

    /// Refreshes the cookies from the player (Google rotates some of them) while signed in.
    fn refresh_cookies(&self) {
        if !self.st.borrow().logged {
            return;
        }
        if let Some(p) = self.player.borrow().as_ref() {
            p.cookies(|r| {
                if let Ok(c) = r {
                    with_app(|a| {
                        if pl::is_logged(&c) {
                            *a.api.cookies.lock().unwrap() = c;
                        }
                    })
                }
            });
        }
    }

    // ---------------- other settings ----------------

    pub fn set_prefer_video(&self, v: bool) {
        self.st.borrow_mut().prefer_video = v;
        self.ui.set_prefer_video(v);
        self.set_setting("prefer_video", json!(v));
        log("prefer", json!({ "video": v }));
    }

    pub fn set_hotkeys(&self, on: bool) {
        self.ui.set_hotkeys(on);
        self.set_setting("hotkeys", json!(on));
        self.hk_stop();
    }

    /// Registers the current combinations (or none when the shortcuts are off).
    fn hk_apply(&self) {
        hk::apply(self.ui.get_hotkeys(), *self.hk_keys.borrow());
    }

    fn hk_show(&self) {
        let rows: Vec<crate::HkRow> = self.hk_keys.borrow().iter().map(|c| crate::HkRow {
            keys: Rc::new(VecModel::from(c.parts().into_iter().map(SharedString::from).collect::<Vec<_>>())).into(),
        }).collect();
        self.ui.set_hk_rows(Rc::new(VecModel::from(rows)).into());
    }

    /// Alterar: records the next combination for row i (again = cancel). Our keys are released while
    /// recording, so pressing one of them reaches the field instead of playing/skipping.
    pub fn hk_edit(&self, i: i32) {
        if self.ui.get_hk_rec() == i {
            return self.hk_stop();
        }
        hk::apply(false, *self.hk_keys.borrow());
        self.ui.set_hk_err("".into());
        self.ui.set_hk_rec(i);
    }

    fn hk_stop(&self) {
        self.ui.set_hk_rec(-1);
        self.ui.set_hk_err("".into());
        self.hk_apply();
    }

    /// A key pressed while recording. Rules: Ctrl or Alt is required (Shift alone would steal typed
    /// capitals), two special keys unless the key is F1-F12 (Ctrl+C, Alt+F4... belong to other programs),
    /// not used by another action here, and free in Windows (another program may hold it).
    pub fn hk_key(&self, text: &str, ctrl: bool, alt: bool, shift: bool) {
        let i = self.ui.get_hk_rec();
        if i < 0 {
            return;
        }
        let i = i as usize;
        if text == "\u{1b}" {
            return self.hk_stop();
        }
        // a modifier on its own: keep waiting for the key
        if matches!(text, "\u{10}" | "\u{11}" | "\u{12}" | "\u{13}" | "\u{17}" | "\u{18}") {
            return;
        }
        let Some(vk) = hk::vk_of(text) else {
            return self.ui.set_hk_err(tr("Essa tecla não pode ser usada; tente uma letra, número, seta ou F1-F12").into());
        };
        let c = hk::Combo { ctrl, alt, shift, vk };
        let fkey = (0x70..=0x7B).contains(&vk);
        let mods = ctrl as u8 + alt as u8 + shift as u8;
        let err = if !ctrl && !alt {
            tr("Use Ctrl ou Alt no atalho")
        } else if mods < 2 && !fkey {
            tr("Use duas teclas especiais (como Ctrl+Alt ou Ctrl+Shift) para não tomar atalhos de outros programas")
        } else if let Some(j) = self.hk_keys.borrow().iter().position(|k| *k == c).filter(|j| *j != i) {
            trf("Já é o atalho de \"{}\"", &[&tr(HK_LABELS[j])])
        } else if !hk::is_free(c, i) {
            trf("{} já é usado por outro programa ou pelo Windows", &[&c.parts().join("+")])
        } else {
            String::new()
        };
        log("hotkey-set", json!({ "row": i, "keys": c.parts(), "err": err }));
        if !err.is_empty() {
            return self.ui.set_hk_err(err.into());
        }
        self.hk_keys.borrow_mut()[i] = c;
        self.hk_save();
        self.hk_show();
        self.hk_stop();
    }

    pub fn hk_reset(&self) {
        *self.hk_keys.borrow_mut() = hk::DEFAULTS;
        self.hk_save();
        self.hk_show();
        self.hk_stop();
    }

    fn hk_save(&self) {
        let v: Vec<Value> = self.hk_keys.borrow().iter().map(|k| json!([k.ctrl, k.alt, k.shift, k.vk])).collect();
        self.set_setting("hotkey_keys", json!(v));
    }

    /// A global shortcut (see hotkeys.rs) arrived.
    pub fn hotkey(self: &Rc<Self>, name: &str) {
        log("hotkey", json!({ "k": name }));
        match name {
            "toggle" => self.toggle(),
            "next" => self.step(1),
            "prev" => self.prev(),
            "like" => self.like(),
            _ => {}
        }
    }

    pub fn set_autostart(&self, on: bool) {
        let ok = set_autostart(on);
        let now = autostart_on();
        self.ui.set_autostart(now);
        self.set_setting("autostart", json!(now));
        log("autostart", json!({ "want": on, "ok": ok, "now": now }));
        if now != on {
            self.toast(&tr("Não deu para mudar o início com o Windows."));
        }
    }

    pub fn set_gpu_off(&self, on: bool) {
        self.ui.set_gpu_off(on);
        self.ui.set_gpu_restart(on != pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed));
        self.set_setting("player_gpu_off", json!(on));
        log("gpu", json!({ "off": on, "running_off": pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed) }));
    }

    // ---------------- covers & themes ----------------

    pub fn on_cover(&self, url: &str, px: u32, b: Buf) {
        let img = slint::Image::from_rgba8(b.clone());
        let fill = |m: &VecModel<Item>| {
            for i in 0..m.row_count() {
                let mut r = m.row_data(i).unwrap();
                if r.thumb == url && r.img.size().width != px {
                    r.img = img.clone();
                    m.set_row_data(i, r);
                }
            }
        };
        if px == self.px(HEAD) && self.detail_meta.borrow()["headThumb"].as_str().or(self.detail_meta.borrow()["thumb"].as_str()) == Some(url) {
            self.ui.set_d_img(img.clone());
            self.st.borrow_mut().detail_accents = Some(theme::from_cover(b.as_bytes()));
            self.refresh_cover_theme();
        }
        for (which, page) in [0, 1, LIBRARY, DETAIL].into_iter().zip(self.pages()) {
            let data = page.data.borrow();
            for (si, m) in page.items.borrow().iter().enumerate() {
                let rows = data[si]["type"] == "rows";
                if px == self.px(if rows { ROW } else { self.card_for(which) }) {
                    fill(m);
                }
            }
        }
        if px == self.px(ROW) {
            fill(&self.queue_model);
        }
        if px == self.px(AVATAR) && *self.account_photo.borrow() == url {
            self.ui.set_account_img(img.clone());
        }
        let cur = {
            let st = self.st.borrow();
            st.idx.and_then(|i| st.queue.get(i)).map(art_thumb)
                .or_else(|| self.resume.borrow().as_ref().map(art_thumb))
        };
        if cur.as_deref() == Some(url) {
            if px == self.px(BAR) {
                self.ui.set_now_img(img.clone());
                self.cover_theme_from(&b);
            }
            if px == self.px(self.mini_l.get()) {
                if let Some(m) = self.mini.borrow().as_ref() {
                    m.win.set_img(img.clone());
                }
            }
            if px == self.px(self.big_l.get()) {
                // a source smaller than asked for comes back at its own size: the UI caps the cover there
                self.ui.set_big_src(if b.width() < px { b.width() as i32 } else { 0 });
                self.ui.set_big_img(img);
            }
        }
    }

    fn apply_cover_theme(&self, thumb: &str) {
        if let Some(b) = self.covers.cached(thumb, self.px(BAR)) {
            self.cover_theme_from(&b);
        }
    }

    fn cover_theme_from(&self, b: &Buf) {
        let acc = theme::from_cover(b.as_bytes());
        {
            let mut st = self.st.borrow_mut();
            st.cover_accents = Some(acc);
            st.badge_auto = discord::badge_pick(theme::two_colours(b.as_bytes()));
        }
        self.push_presence();
        self.refresh_cover_theme();
    }

    /// Header picture of the page already in the cache: take its colours now.
    fn detail_theme_cached(&self, url: &str) {
        if url.is_empty() {
            return;
        }
        if let Some(b) = self.covers.cached(url, self.px(HEAD)) {
            self.st.borrow_mut().detail_accents = Some(theme::from_cover(b.as_bytes()));
            self.refresh_cover_theme();
        }
    }

    /// "Follow the cover": on an album / playlist / artist page the app takes that page's colours;
    /// anywhere else (or with Now Playing open) it follows the track that is playing. Fixed themes
    /// are left alone.
    pub fn refresh_cover_theme(&self) {
        let acc = {
            let st = self.st.borrow();
            if st.theme != theme::COVER {
                return;
            }
            let on_page = self.ui.get_page() == DETAIL && !self.ui.get_expanded();
            (if on_page { st.detail_accents.or(st.cover_accents) } else { st.cover_accents }).unwrap_or(PRESETS[0].1)
        };
        self.paint(acc);
        log("theme", json!({ "mode": "cover", "accents": acc.iter().map(|c| format!("#{c:06x}")).collect::<Vec<_>>() }));
    }

    pub fn set_theme(&self, i: usize) {
        let i = i.min(theme::COVER);
        self.st.borrow_mut().theme = i;
        self.ui.set_theme_index(i as i32);
        let acc = if i == theme::COVER { self.st.borrow().cover_accents.unwrap_or(PRESETS[0].1) } else { PRESETS[i].1 };
        self.paint(acc);
        log("theme", json!({ "i": i }));
        self.save_settings();
    }

    /// Animates the theme to `acc` (~350 ms, ease-out) instead of switching instantly.
    fn paint(&self, acc: [u32; 3]) {
        if self.st.borrow().target == Some(acc) {
            return;
        }
        self.st.borrow_mut().target = Some(acc);
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_accents(acc);
        }
        let to = theme::palette(acc);
        let Some(from) = self.st.borrow().shown else {
            self.put_palette(&to);
            return;
        };
        let start = Instant::now();
        let ms = FADE_MS.load(std::sync::atomic::Ordering::Relaxed) as f32;
        self.fade.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            with_app(|a| {
                let k = (start.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
                let e = 1.0 - (1.0 - k).powi(3);
                a.put_palette(&theme::lerp(&from, &to, e));
                if k >= 1.0 {
                    a.fade.stop();
                    log("theme-fade", json!({ "ms": start.elapsed().as_millis() }));
                }
            })
        });
    }

    fn put_palette(&self, p: &theme::Palette) {
        let put = put_theme;
        put(&self.ui.global::<Theme>(), p);
        if let Some(m) = self.mini.borrow().as_ref() {
            put(&m.win.global::<Theme>(), p);
        }
        if let Some(t) = self.toast.borrow().as_ref() {
            put(&t.global::<Theme>(), p);
        }
        self.st.borrow_mut().shown = Some(*p);
        self.apply_glass();
    }

    /// See-through surfaces over the window effect: main window bg/panels, floating card paper.
    fn apply_glass(&self) {
        let Some(p) = self.st.borrow().shown else { return };
        let c = |i: usize| theme::color(p[i]);
        let a = if self.ui.get_fx_main() > 0 { self.ui.get_fx_main_alpha() } else { 1.0 };
        let th = self.ui.global::<Theme>();
        th.set_bg(c(3).with_alpha(a));
        th.set_panel(c(4).with_alpha(a));
        th.set_panel2(c(5).with_alpha(a));
        if let Some(m) = self.mini.borrow().as_ref() {
            let a = if self.ui.get_fx_mini() > 0 { self.ui.get_fx_mini_alpha() } else { 1.0 };
            let th = m.win.global::<Theme>();
            th.set_edge(c(13).with_alpha(a));
            th.set_paper(c(6).with_alpha(a));
            th.set_paper2(c(7).with_alpha(a));
        }
    }

    /// Window effect for the main window (0) or the floating player (1).
    pub fn set_fx(&self, which: i32, i: i32) {
        let i = i.clamp(0, 5);
        if which == 0 {
            self.ui.set_fx_main(i);
            self.set_setting("fx_main_v2", json!(i));
            if let Some(h) = crate::player::hwnd_of(self.ui.window()) {
                crate::fx::apply(h, i);
            }
        } else {
            self.ui.set_fx_mini(i);
            self.set_setting("fx_mini_v2", json!(i));
            if let Some(m) = self.mini.borrow().as_ref() {
                if let Some(h) = crate::player::hwnd_of(m.win.window()) {
                    crate::fx::apply(h, i);
                }
            }
        }
        self.apply_glass();
    }

    pub fn set_fx_alpha(&self, which: i32, a: f32) {
        let a = a.clamp(0.0, 1.0);
        if which == 0 {
            self.ui.set_fx_main_alpha(a);
            self.set_setting("fx_main_alpha", json!(a));
        } else {
            self.ui.set_fx_mini_alpha(a);
            self.set_setting("fx_mini_alpha", json!(a));
        }
        self.apply_glass();
    }
}

fn put_theme(th: &Theme, p: &theme::Palette) {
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

impl App {

    // ---------------- settings ----------------

    fn save_settings(&self) {
        let (name, vol) = {
            let st = self.st.borrow();
            (PRESETS.get(st.theme).map(|p| p.0).unwrap_or("cover"), st.volume)
        };
        {
            let mut s = self.settings.borrow_mut();
            if !s.is_object() {
                *s = json!({});
            }
            s["theme_name"] = json!(name);
            s["volume"] = json!(vol);
        }
        self.write_settings();
    }

    fn set_setting(&self, k: &str, v: Value) {
        {
            let mut s = self.settings.borrow_mut();
            if !s.is_object() {
                *s = json!({});
            }
            s[k] = v;
        }
        self.write_settings();
    }

    /// Atomic write (temp file + rename), UTF-8.
    fn write_settings(&self) {
        let _ = std::fs::create_dir_all(data_dir());
        let p = data_dir().join("settings.json");
        let tmp = p.with_extension("json.tmp");
        let txt = serde_json::to_string_pretty(&*self.settings.borrow()).unwrap_or_default();
        if std::fs::write(&tmp, txt).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }

    // ---------------- window / tray ----------------

    pub fn show_window(&self) {
        let _ = self.ui.show();
        let w = self.ui.window();
        w.set_minimized(false);
        if let Some(h) = crate::player::hwnd_of(w) {
            crate::chrome::install(h);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(h);
            }
        }
        log("window", json!({ "visible": true }));
    }

    pub fn tray_cmd(self: &Rc<Self>, c: TrayCmd) {
        log("tray", json!({ "cmd": format!("{c:?}") }));
        match c {
            TrayCmd::Show => {
                self.close_mini("show");
                self.show_window()
            }
            TrayCmd::Mini(anchor) => self.toggle_mini(anchor),
            TrayCmd::Toggle => self.toggle(),
            TrayCmd::Next => self.step(1),
            TrayCmd::Prev => self.prev(),
            TrayCmd::Quit => quit(),
        }
    }
}

// ---------------- updates (check on click, install on click) ----------------

thread_local! {
    static PENDING_UPDATE: RefCell<Option<crate::updater::Update>> = const { RefCell::new(None) };
}

impl App {
    /// --update-url=... (tests) > settings "update_url" > the GitHub release default.
    fn update_url(&self) -> String {
        let a = arg("update-url", "");
        if !a.is_empty() {
            return a;
        }
        self.settings.borrow()["update_url"].as_str().filter(|s| !s.is_empty()).unwrap_or(crate::updater::DEFAULT_URL).to_string()
    }

    fn upd_agent() -> ureq::Agent {
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).build().into()
    }

    /// Background check (start + every 6 h): silent unless a new version exists.
    fn update_auto(&self) {
        if self.ui.get_upd_state() >= 3 {
            return;
        }
        AUTO_CHECK.with(|q| q.set(true));
        self.update_check();
    }

    pub fn update_check(&self) {
        self.ui.set_upd_state(1);
        self.ui.set_upd_text(tr("Procurando…").into());
        let url = self.update_url();
        log("update-check", json!({ "url": url, "local": crate::updater::VERSION, "pubkey": !crate::updater::pubkey().is_empty() }));
        std::thread::spawn(move || {
            let r = crate::updater::check(&Self::upd_agent(), &url);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.update_checked(r)));
        });
    }

    fn update_checked(&self, r: Result<Option<crate::updater::Update>, String>) {
        let quiet = AUTO_CHECK.with(|q| q.replace(false));
        if quiet && !matches!(r, Ok(Some(_))) {
            // background check with nothing new (or offline): leave Settings as it was
            self.ui.set_upd_state(0);
            self.ui.set_upd_text("".into());
            return;
        }
        match r {
            Ok(Some(u)) => {
                if quiet {
                    self.toast(&trf("YTune Lite {} disponível: Configurações › Sobre", &[&u.version]));
                }
                log("update-found", json!({ "version": u.version, "url": u.url, "signed": !u.signature.is_empty() }));
                let notes = u.notes.lines().next().unwrap_or("").trim().to_string();
                self.ui.set_upd_text(if notes.is_empty() { trf("Versão {} disponível", &[&u.version]) } else { trf("Versão {} disponível: {}", &[&u.version, &notes]) }.into());
                self.ui.set_upd_state(3);
                PENDING_UPDATE.with(|p| *p.borrow_mut() = Some(u));
            }
            Ok(None) => {
                log("update-none", json!({}));
                self.ui.set_upd_text(trf("Você já está na versão mais recente ({})", &[crate::updater::VERSION]).into());
                self.ui.set_upd_state(2);
            }
            Err(e) => {
                log("update-error", json!({ "stage": "check", "e": e }));
                self.ui.set_upd_text(trf("Não deu para procurar: {}", &[&e]).into());
                self.ui.set_upd_state(5);
            }
        }
    }

    pub fn update_install(&self) {
        let Some(u) = PENDING_UPDATE.with(|p| p.borrow_mut().take()) else { return };
        self.ui.set_upd_state(4);
        self.ui.set_upd_text(trf("Baixando a versão {} e conferindo a assinatura…", &[&u.version]).into());
        log("update-install", json!({ "version": u.version }));
        std::thread::spawn(move || {
            let r = crate::updater::download(&Self::upd_agent(), &u, crate::updater::pubkey());
            if let Ok(p) = &r {
                let p = p.to_string_lossy().to_string();
                let _ = slint::invoke_from_event_loop(move || log("update-verified", json!({ "path": p })));
            }
            // Spawning can block (AV scan of a fresh exe): keep it off the UI thread.
            let r = r.and_then(|p| crate::updater::launch(&p).map(|_| p));
            let _ = slint::invoke_from_event_loop(move || with_app(|a| match r {
                Ok(p) => {
                    log("update-launch", json!({ "path": p.to_string_lossy() }));
                    quit();
                }
                Err(e) => {
                    log("update-error", json!({ "stage": "install", "e": e }));
                    a.ui.set_upd_text(trf("Atualização recusada: {}", &[&e]).into());
                    a.ui.set_upd_state(5);
                }
            }));
        });
    }
}

/// Leaves cleanly: the WebView2 is dropped first so its processes exit with us.
pub fn quit() {
    log("quit", json!({}));
    with_app(|a| {
        a.player.borrow_mut().take();
        a.login.borrow_mut().take();
        a.probe.borrow_mut().take();
        a.tray.borrow_mut().take();
        a.mini.borrow_mut().take();
    });
    let _ = slint::quit_event_loop();
}

// ---------------- test script ----------------

/// "wait:5;search:q;filter:1;act:1,0,0;waitplay:60;seek:0.98;next;prev;toggle;vol:0.5;expand:1;
///  theme:3;hide;show;scroll:6;queue:3;mark:name;quit". `mark:NAME` is a screenshot cue for run.ps1.
fn run_script(app: Rc<App>, steps: Rc<Vec<String>>, i: usize) {
    let Some(step) = steps.get(i).cloned() else { return };
    let (cmd, a) = step.split_once(':').unwrap_or((step.as_str(), ""));
    let a = a.to_string();
    log("script", json!({ "step": step }));
    let next = {
        let (app, steps) = (app.clone(), steps.clone());
        move |delay: f64| Timer::single_shot(Duration::from_secs_f64(delay), move || run_script(app, steps, i + 1))
    };
    let num = |k: usize| a.split(',').nth(k).and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
    match cmd {
        "wait" => return next(num(0).max(0.0)),
        "mark" | "markl" | "markm" => return next(5.0),
        "home" => {
            app.ui.set_page(0);
            app.load_home();
        }
        "page" => {
            app.ui.set_expanded(false);
            app.ui.set_page(num(0) as i32);
        }
        "click" => {
            // Synthetic left click at logical (x, y): goes through Slint's real hit-testing.
            use slint::platform::{PointerEventButton, WindowEvent};
            // Negative coordinates count from the right / bottom edge of the window.
            let w = app.ui.window();
            let size = w.size().to_logical(w.scale_factor());
            let (x, y) = (num(0) as f32, num(1) as f32);
            let position = slint::LogicalPosition::new(if x < 0.0 { size.width + x } else { x }, if y < 0.0 { size.height + y } else { y });
            w.dispatch_event(WindowEvent::PointerMoved { position });
            w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            log("click", json!({ "x": position.x, "y": position.y, "expanded": app.ui.get_expanded(), "page": app.ui.get_page() }));
        }
        "search" => {
            app.ui.set_query(a.clone().into());
            app.do_search(a);
        }
        "filter" => app.set_filter(num(0) as i32),
        "open" => {
            // open:BROWSE_ID,kind
            let mut it = a.split(',');
            let id = it.next().unwrap_or("").to_string();
            let kind = it.next().unwrap_or("list").to_string();
            app.open_page(json!({ "browseId": id, "kind": kind, "title": "" }), true);
        }
        "back" => app.back(),
        "dumpbrowse" => {
            let api = app.api.clone();
            let id = a.clone();
            std::thread::spawn(move || {
                let r = api.call("browse", json!({ "browseId": id }));
                let _ = std::fs::write(std::env::temp_dir().join("ytl-browse.json"), r.map(|v| v.to_string()).unwrap_or_else(|e| e));
            });
        }
        "dumpnext" => {
            // raw "next" answer for a video id, to a file (test driver)
            let api = app.api.clone();
            let id = a.clone();
            std::thread::spawn(move || {
                let r = api.call("next", json!({ "videoId": id, "playlistId": format!("RDAMVM{id}"), "isAudioOnly": true }));
                let _ = std::fs::write(std::env::temp_dir().join("ytl-next.json"), r.map(|v| v.to_string()).unwrap_or_else(|e| e));
            });
        }
        "playid" => app.start_radio(json!({ "kind": "song", "videoId": a, "title": a })),
        "dplay" => app.detail_play(num(0) as i32),
        "more" => app.more(num(0) as i32, num(1) as usize),
        "playitem" => app.play_item(num(0) as i32, num(1) as usize, num(2) as usize),
        "libtab" => app.set_lib_tab(num(0) as i32),
        "nptab" => app.set_np_tab(num(0) as i32),
        "artist" => app.open_artist(),
        "detaily" => app.ui.set_detail_y(num(0) as f32),
        "searchy" => app.ui.set_search_y(num(0) as f32),
        "liby" => app.ui.set_lib_y(num(0) as f32),
        "libmock" => {
            // Fictional library content (no login in tests): checks the grid / rows layout only.
            app.st.borrow_mut().logged = true;
            app.ui.set_logged(true);
            app.ui.set_page(LIBRARY);
            let grid = num(0) != 0.0;
            let items: Vec<Value> = (1..=11).map(|i| if grid {
                json!({ "kind": "playlist", "title": format!("Playlist de Teste {i}"), "subtitle": "Usuário Fictício • 12 músicas", "browseId": format!("VLmock{i}") })
            } else {
                json!({ "kind": "song", "title": format!("Faixa Inventada {i}"), "artist": "Banda Fictícia", "album": "Álbum Imaginário", "videoId": format!("mockvid{i:04}"), "duration": "3:21" })
            }).collect();
            app.ui.set_lib_msg("".into());
            app.fill(LIBRARY, vec![json!({ "title": if grid { "" } else { "Hoje" }, "type": if grid { "grid" } else { "rows" }, "items": items })]);
        }
        "libreal" => {
            app.st.borrow_mut().logged = false;
            app.ui.set_logged(false);
            app.ui.set_page(LIBRARY);
            app.load_library();
        }
        "act" => app.activate(num(0) as i32, num(1) as usize, num(2) as usize),
        "queue" => app.play_index(num(0) as usize),
        "next" => app.step(1),
        "prev" => app.prev(),
        "toggle" => app.toggle(),
        "seek" => app.seek(num(0) as f32),
        "vol" => app.set_volume(num(0) as f32),
        "expand" => {
            app.ui.set_expanded(num(0) != 0.0);
            app.lyrics_clock();
        }
        "sety" => app.ui.set_settings_y(num(0) as f32),
        "dumpsearch" => {
            let d = app.search.data.borrow();
            log("dumpsearch", json!(d.iter().map(|sh| json!({ "title": sh["title"], "items": sh["items"].as_array().map(|a| a.iter().take(12)
                .map(|x| format!("{} | {} | {}", x["kind"].as_str().unwrap_or(""), x["title"].as_str().unwrap_or(""),
                    if x["kind"] == "song" { row_sub(x) } else { x["subtitle"].as_str().unwrap_or("").to_string() })).collect::<Vec<_>>()) })).collect::<Vec<_>>()));
        }
        "dumppage" => {
            let d = app.detail.data.borrow();
            log("dumppage", json!({ "meta": { "kind": app.detail_meta.borrow()["kind"], "tracks": app.detail_meta.borrow()["tracks"] },
                "shelves": d.iter().map(|sh| json!({ "title": sh["title"], "type": sh["type"], "n": sh["items"].as_array().map(|a| a.len()),
                "first": sh["items"][0]["title"], "sub": if sh["items"][0]["kind"] == "song" { json!(row_sub(&sh["items"][0])) } else { sh["items"][0]["subtitle"].clone() } })).collect::<Vec<_>>() }));
        }
        "state" => log("state", json!({ "expanded": app.ui.get_expanded(), "page": app.ui.get_page(), "playing": app.st.borrow().playing,
            "vol": app.st.borrow().volume, "t": app.st.borrow().t, "w": app.ui.window().size().width, "h": app.ui.window().size().height })),
        "theme" => app.set_theme(num(0) as usize),
        "login" => app.login(),
        "loginclose" => app.close_login(),
        "logout" => app.logout(),
        "like" => app.like(),
        "dislike" => app.dislike(),
        "discord" => app.set_discord(num(0) != 0.0),
        "dbar" => app.set_discord_bar(num(0) as i32),
        "autostart" => app.set_autostart(num(0) != 0.0),
        "hotkey" => app.hotkey(a.trim()),
        // hkedit:row  hkkey:K,ctrl,alt,shift (K: a letter, "space", "right", "left", "esc", "f5")
        "hkedit" => app.hk_edit(num(0) as i32),
        "hkkey" => {
            let k = a.split(',').next().unwrap_or("").trim();
            let t = match k {
                "space" => " ".to_string(),
                "right" => "\u{F703}".into(),
                "left" => "\u{F702}".into(),
                "esc" => "\u{1b}".into(),
                f if f.starts_with('f') && f.len() > 1 => char::from_u32(0xF703 + f[1..].parse::<u32>().unwrap_or(1)).map(String::from).unwrap_or_default(),
                x => x.to_string(),
            };
            app.hk_key(&t, num(1) != 0.0, num(2) != 0.0, num(3) != 0.0);
        }
        "prefer" => app.set_prefer_video(num(0) != 0.0),
        "gpu" => app.set_gpu_off(num(0) != 0.0),
        "lang" => app.set_lang(num(0) as i32),
        "prepmock" => {
            // Fictional tracks: an ATV/OMV pair given as primary+counterpart, a duplicate by title+artist
            // in the other version, an exact duplicate id and a banned id.
            let t = |id: &str, title: &str, artist: &str, mvt: &str| json!({ "kind": "song", "videoId": id, "title": title, "artist": artist, "mvt": mvt });
            let mut a = t("mockATV0001", "Canção Teste", "Banda Fictícia", "ATV");
            a["alt"] = t("mockOMV0001", "Canção Teste (Clipe Oficial)", "Banda Fictícia", "OMV");
            let q = vec![a, t("mockATV0002", "Outra Faixa", "Grupo Inventado", "ATV"),
                t("mockOMV0002", "Outra Faixa (Official Video)", "Grupo Inventado", "OMV"),
                t("mockATV0002", "Outra Faixa", "Grupo Inventado", "ATV"),
                t("mockBAN0001", "Faixa Banida", "Ninguém", "ATV"),
                t("mockOMV0003", "Só Clipe", "Artista X", "OMV")];
            app.st.borrow_mut().banned.insert("mockBAN0001".into());
            let out = app.prep_queue(q, &[]);
            app.st.borrow_mut().banned.remove("mockBAN0001");
            log("prepmock", json!({ "prefer_video": app.st.borrow().prefer_video, "ids": out.iter().map(|x| x["videoId"].clone()).collect::<Vec<_>>() }));
        }
        "dump" => log("dump", json!({ "settings": *app.settings.borrow(), "rating": app.st.borrow().rating, "logged": app.st.borrow().logged,
            "queue": app.st.borrow().queue.iter().take(25).map(|x| json!({"t": x["title"], "a": song_sub(x), "mvt": x["mvt"], "alt": x["alt"]["mvt"]})).collect::<Vec<_>>(),
            "autostart_reg": autostart_on() })),
        "qmove" => app.queue_move(num(0) as usize, num(1) as usize),
        "qrm" => app.queue_remove(num(0) as usize),
        "shuffle" => {
            if (num(0) != 0.0) != app.st.borrow().shuffle {
                app.toggle_shuffle();
            }
        }
        "repeat" => {
            let want = num(0).clamp(0.0, 2.0) as u8;
            while app.st.borrow().repeat != want {
                app.cycle_repeat();
            }
        }
        "qdump" => log("qdump", json!({ "idx": app.st.borrow().idx, "shuffle": app.st.borrow().shuffle, "repeat": app.st.borrow().repeat,
            "q": app.st.borrow().queue.iter().map(|x| x["title"].as_str().unwrap_or("").chars().take(24).collect::<String>()).collect::<Vec<_>>() })),
        "mini" => {
            // mini:1 = open pinned (stays open without focus, for screenshots), mini:0 = close.
            if num(0) != 0.0 {
                app.mini_pinned.set(true);
                if app.mini.borrow().is_none() {
                    app.toggle_mini(None);
                }
            } else {
                app.mini_pinned.set(false);
                app.close_mini("script");
            }
        }
        "miniact" => app.mini_act(&a),
        "minisize" => {
            // minisize:W,H (logical) - test driver / screenshots
            if let Some(m) = app.mini.borrow().as_ref() {
                m.win.window().set_size(slint::LogicalSize::new(num(0) as f32, num(1) as f32));
                // fully on screen (a part off the screen is not painted, so screenshots get black edges)
                m.win.window().set_position(slint::PhysicalPosition::new(120, 80));
            }
        }
        "fxmini" => app.set_fx(1, num(0) as i32),
        "qlast" => {
            let n = app.st.borrow().queue.len();
            if n > 0 {
                app.play_index(n - 1);
            }
        }
        "miniclick" => {
            // Synthetic click at logical (x, y) in the mini player (real Slint hit-testing).
            use slint::platform::{PointerEventButton, WindowEvent};
            let m = app.mini.borrow();
            if let Some(m) = m.as_ref() {
                let position = slint::LogicalPosition::new(num(0) as f32, num(1) as f32);
                let w = m.win.window();
                w.dispatch_event(WindowEvent::PointerMoved { position });
                w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
                log("miniclick", json!({ "x": position.x, "y": position.y }));
            }
        }
        "fakead" => {
            // Test-only stale-ad simulations inside the hidden page (fictional, never touches a real ad):
            // 1 = leftover "ad-showing" class while the track plays, 2 = a visible leftover ad overlay only,
            // 3 = ad class with the video clock frozen (playbackRate 0), 0 = undo all.
            let js = match num(0) as i32 {
                1 => "(()=>{const m=document.getElementById('movie_player');m&&m.classList.add('ad-showing');})()",
                2 => "(()=>{let d=document.getElementById('__fake_ov');if(!d){d=document.createElement('div');d.id='__fake_ov';d.className='ytp-ad-player-overlay';d.style.cssText='position:fixed;left:0;top:0;width:50px;height:50px;background:red;z-index:9';document.body.appendChild(d);}})()",
                3 => "(()=>{const m=document.getElementById('movie_player');m&&m.classList.add('ad-showing');const v=document.querySelector('video');if(v)v.playbackRate=0;})()",
                _ => "(()=>{const m=document.getElementById('movie_player');m&&m.classList.remove('ad-showing');const d=document.getElementById('__fake_ov');d&&d.remove();const v=document.querySelector('video');if(v)v.playbackRate=1;})()",
            };
            if let Some(p) = app.player.borrow().as_ref() {
                p.eval(js);
            }
        }
        "minimock" => {
            // Fictional ad on the mini player only (visual check, no real ad).
            FAKE_MINI_AD.store(num(0) != 0.0, std::sync::atomic::Ordering::Relaxed);
            app.mini_sync();
        }
        "move" => {
            // Synthetic pointer move (hover) at logical (x, y) in the main window.
            use slint::platform::WindowEvent;
            let w = app.ui.window();
            let size = w.size().to_logical(w.scale_factor());
            let (x, y) = (num(0) as f32, num(1) as f32);
            let position = slint::LogicalPosition::new(if x < 0.0 { size.width + x } else { x }, if y < 0.0 { size.height + y } else { y });
            w.dispatch_event(WindowEvent::PointerMoved { position });
        }
        "updcheck" => app.update_check(),
        "updinstall" => app.update_install(),
        "fadems" => FADE_MS.store(num(0).max(1.0) as u32, std::sync::atomic::Ordering::Relaxed),
        "fakeskip" => {
            let on = num(0) != 0.0;
            FAKE_SKIP.store(on, std::sync::atomic::Ordering::Relaxed);
            app.ui.set_ad(on);
            app.ui.set_can_skip(on);
            app.toast_sync();
        }
        "hide" => {
            let _ = app.ui.hide();
            log("window", json!({ "visible": false }));
        }
        "show" => app.show_window(),
        "tray" => app.tray_cmd(match a.as_str() {
            "mini" => TrayCmd::Mini(None),
            "toggle" => TrayCmd::Toggle,
            "next" => TrayCmd::Next,
            "prev" => TrayCmd::Prev,
            "quit" => TrayCmd::Quit,
            _ => TrayCmd::Show,
        }),
        "waitplay" => {
            // Waits until the wanted track is really playing (not an ad), up to N seconds.
            let deadline = Instant::now() + Duration::from_secs_f64(num(0).max(1.0));
            let t = Rc::new(Timer::default());
            let t2 = t.clone();
            let (app2, steps2) = (app.clone(), steps.clone());
            t.start(TimerMode::Repeated, Duration::from_millis(500), move || {
                let ok = {
                    let st = app2.st.borrow();
                    st.playing && !st.ad && st.t > 1.0
                };
                if ok || Instant::now() > deadline {
                    log("waitplay", json!({ "ok": ok }));
                    t2.stop();
                    let (a, s) = (app2.clone(), steps2.clone());
                    Timer::single_shot(Duration::from_millis(10), move || run_script(a, s, i + 1));
                }
            });
            std::mem::forget(t);
            return;
        }
        "waitskip" => {
            // Waits until YouTube offers "skip" on an ad (only to screenshot the button; never clicks it).
            let deadline = Instant::now() + Duration::from_secs_f64(num(0).max(1.0));
            let t = Rc::new(Timer::default());
            let t2 = t.clone();
            let (app2, steps2) = (app.clone(), steps.clone());
            t.start(TimerMode::Repeated, Duration::from_millis(300), move || {
                let ok = app2.ui.get_can_skip();
                if ok || Instant::now() > deadline {
                    log("waitskip", json!({ "ok": ok }));
                    t2.stop();
                    let (a, s) = (app2.clone(), steps2.clone());
                    Timer::single_shot(Duration::from_millis(10), move || run_script(a, s, i + 1));
                }
            });
            std::mem::forget(t);
            return;
        }
        "scroll" => {
            let (app2, steps2) = (app.clone(), steps.clone());
            return scroll_test(&app, num(0).max(1.0), Box::new(move || run_script(app2, steps2, i + 1)));
        }
        "quit" => return quit(),
        _ => log("script-unknown", json!({ "step": step })),
    }
    next(0.0)
}

/// Scroll benchmark: moves the current page's viewport every 16 ms and records tick gaps. Rendering
/// runs on the same thread, so the gaps approximate frame times.
fn scroll_test(app: &Rc<App>, secs: f64, done: Box<dyn FnOnce()>) {
    let t = Rc::new(Timer::default());
    let t2 = t.clone();
    let app = app.clone();
    let start = Instant::now();
    let last = Cell::new(Instant::now());
    let gaps: RefCell<Vec<f64>> = RefCell::new(Vec::new());
    let dir = Cell::new(-1.0f32);
    let done = RefCell::new(Some(done));
    t.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let now = Instant::now();
        gaps.borrow_mut().push((now - last.get()).as_secs_f64() * 1000.0);
        last.set(now);
        let home = app.ui.get_page() == 0;
        let y = if home { app.ui.get_home_y() } else { app.ui.get_search_y() };
        let mut y = y + dir.get() * 12.0;
        if y < -2600.0 {
            dir.set(1.0);
        }
        if y > 0.0 {
            y = 0.0;
            dir.set(-1.0);
        }
        if home { app.ui.set_home_y(y) } else { app.ui.set_search_y(y) }
        if start.elapsed().as_secs_f64() >= secs {
            t2.stop();
            let mut g = gaps.borrow().clone();
            g.remove(0);
            g.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = g.len().max(1);
            let mean = g.iter().sum::<f64>() / n as f64;
            let pct = |q: f64| g.get(((n as f64 - 1.0) * q) as usize).copied().unwrap_or(0.0);
            log("scroll", json!({ "frames": n, "mean_ms": mean, "p50": pct(0.5), "p95": pct(0.95), "p99": pct(0.99),
                "max": g.last(), "over33": g.iter().filter(|x| **x > 33.4).count(), "fps": 1000.0 / mean }));
            if let Some(d) = done.borrow_mut().take() {
                d();
            }
        }
    });
    std::mem::forget(t);
}

// ---------------- startup ----------------

/// Theme card names in the current language (presets, then "follow the cover").
fn theme_names() -> Vec<String> {
    PRESETS.iter().map(|p| tr(p.0)).chain([tr("Seguir a música")]).collect()
}

pub fn run() {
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
    ui.set_lang_index(crate::i18n::LANGS.iter().position(|l| *l == lang).map(|i| i as i32 + 1).unwrap_or(0));
    pl::GPU_OFF.store(settings["player_gpu_off"].as_bool().unwrap_or(true), std::sync::atomic::Ordering::Relaxed);
    let discord = Discord::start(settings["discord"].as_bool().unwrap_or(true), discord::Bar::from_str(settings["discord_bar"].as_str().unwrap_or("full")));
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
        discord,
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
        mini_pinned: Cell::new(false),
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
    cb!(on_detail_play, |a, k: i32| a.detail_play(k));
    cb!(on_open_artist, |a| a.open_artist());
    cb!(on_set_np_tab, |a, i: i32| a.set_np_tab(i));
    cb!(on_activate, |a, p: i32, s: i32, i: i32| a.activate(p, s as usize, i as usize));
    cb!(on_copy_link, |a, p: i32, s: i32, i: i32| a.copy_link(p, s as usize, i as usize));
    cb!(on_play_queue, |a, i: i32| a.play_index(i as usize));
    cb!(on_queue_move, |a, f: i32, t: i32| a.queue_move(f.max(0) as usize, t.max(0) as usize));
    cb!(on_queue_remove, |a, i: i32| a.queue_remove(i.max(0) as usize));
    cb!(on_toggle_shuffle, |a| a.toggle_shuffle());
    cb!(on_cycle_repeat, |a| a.cycle_repeat());
    cb!(on_toggle, |a| a.toggle());
    cb!(on_next, |a| a.step(1));
    cb!(on_prev, |a| a.prev());
    cb!(on_seek, |a, f: f32| a.seek(f));
    cb!(on_set_volume, |a, f: f32| a.set_volume(f));
    cb!(on_set_skip_mode, |a, m: i32| a.set_skip_mode(m));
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
    cb!(on_set_autostart, |a, v: bool| a.set_autostart(v));
    cb!(on_set_hotkeys, |a, v: bool| a.set_hotkeys(v));
    cb!(on_hk_edit, |a, i: i32| a.hk_edit(i));
    cb!(on_hk_key, |a, t: SharedString, c: bool, al: bool, sh: bool| a.hk_key(&t, c, al, sh));
    cb!(on_hk_reset, |a| a.hk_reset());
    cb!(on_set_prefer_video, |a, v: bool| a.set_prefer_video(v));
    cb!(on_set_gpu_off, |a, v: bool| a.set_gpu_off(v));
    cb!(on_update_check, |a| a.update_check());
    cb!(on_update_install, |a| a.update_install());
    app.ui.set_app_version(crate::updater::VERSION.into());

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
    if app.ui.get_fx_main() > 0 {
        if let Some(h) = crate::player::hwnd_of(app.ui.window()) {
            crate::fx::apply(h, app.ui.get_fx_main());
        }
    }
    app.set_card_size(settings["card_size"].as_i64().unwrap_or(1).clamp(0, 2) as i32);
    app.ui.set_gpu_off(pl::GPU_OFF.load(std::sync::atomic::Ordering::Relaxed));
    let auto = autostart_on();
    app.ui.set_autostart(auto);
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
    app.discord_config();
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
    slint::run_event_loop_until_quit().unwrap();
    APP.with(|a| *a.borrow_mut() = None);
}
