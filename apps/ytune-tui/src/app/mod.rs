// Elm-like core: State + Msg -> update -> Vec<Effect>. No I/O here; main.rs runs the effects
// (InnerTube calls, player commands, cover downloads, config saves) and feeds results back as Msg.
pub mod actions;
pub mod extensions;
pub mod folders;
pub mod local;
pub mod settings;
pub mod playback;
pub mod queue;
pub mod remote;
pub mod results;
pub mod news;
pub mod save;
pub mod scrobble;
pub mod setup;
pub mod together;

use crate::config::Config;
use crate::input::keymap::{Action, Keymap};
use crate::input::TextInput;
use crate::model::ListView;
use crate::player::PCmd;
use crate::ui::theme::{self, ThemeState};
use queue::Queue;
use ratatui::crossterm::event::{KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ytune_core::covers::Picture;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Home = 0,
    Search = 1,
    Library = 2,
    Settings = 3,
    /// "Ouvir junto" (only with the background service: it holds the room)
    Together = 4,
}

/// What the center panel shows (the first entries of the nav panel), without the service.
pub const SCREENS: [Screen; 4] = [Screen::Home, Screen::Search, Screen::Library, Screen::Settings];
/// The same with the background service (client mode): plus "Ouvir junto".
pub const SCREENS_REMOTE: [Screen; 5] = [Screen::Home, Screen::Search, Screen::Library, Screen::Settings, Screen::Together];

/// The bordered panels of the layout; one has the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Nav,
    Main,
    Queue,
    Lyrics,
    Now,
}

/// Tab order.
pub const FOCUS_ORDER: [Focus; 5] = [Focus::Nav, Focus::Main, Focus::Queue, Focus::Lyrics, Focus::Now];

/// Browse (nav + center, plus a compact Tocando strip while something plays) or the full-screen
/// Now Playing view (big cover + one Fila/Letra panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Browse,
    Now,
}

/// Layout by terminal width: wide shows every panel, medium hides Letra (toggle), narrow shows only
/// the focused panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    Wide,
    Medium,
    Narrow,
}

impl Screen {
    pub fn label(self) -> String {
        use ytune_core::i18n::tr;
        match self {
            Screen::Home => tr("Início"),
            Screen::Search => tr("Buscar"),
            Screen::Library => tr("Biblioteca"),
            Screen::Settings => tr("Configurações"),
            Screen::Together => format!("{} (BETA)", tr("Ouvir junto")),
        }
    }
}

pub enum Msg {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize(u16, u16),
    Tick,
    /// `{ev, p}` from the player thread (bridge events and the TUI's own player events)
    Player(Value),
    Loaded(Req, Result<Value, String>),
    Cover(String, Result<Arc<Picture>, String>),
    /// update check: the newest version on the feed, when newer than this build
    Update(Result<Option<String>, String>),
    /// client mode: an event from the background service (see service::proto)
    Remote(Value),
    /// no terminal UI connected: the service fetched the playing cover for the Discord badge colour
    Badge(String, Result<usize, String>),
    /// a command from the system media controls (media keys, OS media panel, MPRIS)
    Media(ytune_media::MediaCmd),
    /// "O que há de novo": the news document (the download, else the cache; None: neither)
    News(Option<String>),
    /// a news picture downloaded (None: failed)
    NewsImage(String, Option<news::NewsPic>),
    /// Configurações > Extensões: the store, the catalog or an action's result
    Ext(extensions::ExtMsg),
    /// diag build: the export zip was written (its path) or failed
    DiagExported(Result<std::path::PathBuf, String>),
}

/// Which list a ListMore page goes to (stale answers are dropped).
#[derive(Clone, Debug, PartialEq)]
pub enum MoreTarget {
    Search(u64),
    Library(usize),
    Page(u64),
}

/// Background InnerTube requests. Sequence/generation numbers drop stale answers.
#[derive(Clone, Debug)]
pub enum Req {
    Home,
    Search { seq: u64, q: String, filter: usize },
    Suggest { seq: u64, q: String },
    Page { seq: u64, x: Value },
    Library { tab: usize },
    /// the songs of each folder of `local_dirs`
    Local { dirs: Vec<String> },
    Radio { gen: u64, song: Value },
    List { gen: u64, x: Value },
    More { gen: u64, vid: String, cont: String },
    /// next page of a long list (filtered search, library tab, playlist page)
    ListMore { target: MoreTarget, endpoint: &'static str, token: String },
    /// `x`: the queue item (title/artist/album/duration for the LRCLIB fallback); `fallback`:
    /// "Buscar letras em outras fontes"
    Lyrics { vid: String, x: Value, fallback: bool },
    Rating { vid: String },
    Rate { vid: String, action: String, undo: String },
    Account,
    /// the signed-in user's playlists for the nav panel
    NavPlaylists,
    PlayQuery { gen: u64, q: String },
}

#[derive(Debug)]
pub enum Effect {
    Fetch(Req),
    Player(PCmd),
    StartPlayer,
    Cover(String),
    /// the playing track's cover at Now Playing size (HIRES_PX)
    CoverHi(String),
    /// a card's cover: small (THUMB_PX), shares the cover cache
    Thumb(String),
    /// no terminal UI connected: fetch the playing cover only to pick the Discord badge colour
    BadgeColor(String),
    /// Configurações > Atualizações: check the update feed
    CheckUpdate,
    /// "O que há de novo": download the news (falls back to the cache), answered with Msg::News
    FetchNews,
    /// download a news picture (answered with Msg::NewsImage)
    NewsImage(String),
    /// Discord worker on/off and its time bar ("full" | "elapsed" | "none")
    DiscordConfig(bool, String),
    SaveConfig,
    SetCookies(ytune_core::player::Cookies),
    YtCfg(Value),
    Logout,
    Presence(ytune_core::discord::Presence),
    /// system media controls on/off (Configurações > Integrações)
    MediaConfig(bool),
    Clear,
    /// icon font setup screen: install, patch terminal settings, copy the command
    Setup(setup::SetupOp),
    /// client mode: a command for the background service, `{cmd, args}`
    Remote(Value),
    /// ListenBrainz worker (see app::scrobble)
    Scrobble(scrobble::ScrobbleFx),
    /// text to the clipboard through the terminal (OSC 52)
    Clipboard(String),
    /// Configurações > Extensões (answered with Msg::Ext)
    Ext(extensions::ExtOp),
    /// diag build: write the diagnostic zip off the UI thread (answered with Msg::DiagExported)
    DiagExport,
}

#[derive(Debug, PartialEq, Clone)]
pub enum PlayerState {
    Off,
    Starting,
    Ready,
    /// No web player: the reason is shown when something should play.
    BrowseOnly(String),
}

#[derive(Debug)]
pub enum Overlay {
    None,
    Help(usize),
    /// command line and the selected match
    Palette(TextInput, usize),
    ConfirmQuit,
    ConfirmLogout,
    /// listen together, host in "requests" mode: play this now or add it to the room queue
    Pick(together::Pick),
    /// "Salvar": the played part of the queue into a playlist
    Save(save::SaveDlg),
    /// "O que há de novo": release announcements
    News(news::NewsView),
    /// Extensões: install / remove / restart, waiting for y/n
    ExtConfirm(extensions::ExtAsk),
    /// Library > Local: the folder browser that adds music folders
    Folders(folders::FolderBrowser),
    /// Library > Local: take this folder out of `local_dirs`? (y/n)
    ConfirmRemoveFolder(usize),
}

/// Album / playlist / artist page on the back stack.
#[derive(Debug, Default)]
pub struct PageView {
    pub seq: u64,
    pub x: Value,
    pub header: Value,
    pub list: ListView,
    /// shelf holding the page's track list (plays as a list, not a radio)
    pub tracks: Option<usize>,
    /// a header button to press once the page has loaded (the search's top result: Rádio / Aleatório)
    pub auto: Option<String>,
    /// the track list's first page came back empty: when to ask once more (None: not waiting)
    pub retry_at: Option<Instant>,
    /// that second try was already made
    pub retried: bool,
}

#[derive(Debug, Default)]
pub struct SearchState {
    pub input: TextInput,
    pub editing: bool,
    pub filter: usize,
    pub query: String,
    pub list: ListView,
    pub seq: u64,
    pub suggestions: Vec<String>,
    pub sugg_sel: Option<usize>,
    pub sugg_seq: u64,
    pub sugg_due: Option<Instant>,
    /// "Tudo": the top result shown as the page's header
    pub top: Option<Value>,
}

#[derive(Debug, Default)]
pub struct LibState {
    pub tab: usize,
    pub list: ListView,
    pub loaded_for: Option<usize>,
    /// Playlists tab: the search field's text, whether it is being typed in, and the
    /// unfiltered shelves (`list` shows them filtered by `filter`)
    pub filter: crate::input::TextInput,
    pub filtering: bool,
    pub all: Vec<serde_json::Value>,
    /// Local: the folder shown and played (an index in `local_dirs`), None = every folder
    pub local_scope: Option<usize>,
}

/// The songs of the music folders, scanned once per run (and again on reload or a folder change).
#[derive(Debug, Default, Clone)]
pub struct LocalSongs {
    /// per folder, in `local_dirs` order
    pub by_dir: Vec<Vec<Value>>,
    /// every folder together, by artist then title, each file once (folders may hold each other)
    pub all: Vec<Value>,
}

impl LocalSongs {
    /// From the scan's answer: one list per folder.
    pub fn from_scan(v: &Value) -> LocalSongs {
        let by_dir: Vec<Vec<Value>> = v.as_array().map(|a| a.iter().map(|d| d.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        let mut all: Vec<Value> = by_dir.iter().flatten().filter(|x| seen.insert(x["videoId"].as_str().unwrap_or("").to_string())).cloned().collect();
        let key = |x: &Value, k: &str| ytune_core::item::fold(x[k].as_str().unwrap_or(""));
        all.sort_by_cached_key(|x| (key(x, "artist"), key(x, "title"), key(x, "path")));
        LocalSongs { by_dir, all }
    }

    /// The songs of a scope (None: every folder).
    pub fn of(&self, scope: Option<usize>) -> &[Value] {
        match scope {
            Some(i) => self.by_dir.get(i).map(Vec::as_slice).unwrap_or(&[]),
            None => &self.all,
        }
    }
}

#[derive(Debug, Default)]
pub struct Lyrics {
    pub vid: String,
    /// (text, start ms)
    pub lines: Vec<(String, Option<u64>)>,
    pub synced: bool,
    pub source: String,
    pub msg: String,
    pub scroll: Cell<usize>,
    pub manual: bool,
    /// synced: the line ↑/↓ picked (Enter seeks to it)
    pub sel: Option<usize>,
}

/// What the hidden player reports about the current track.
#[derive(Debug)]
pub struct Now {
    pub want: String,
    /// the track played before `want` (its late player events are ignored)
    pub prev: String,
    /// after a web player restart: (track, seconds) to seek back to once it plays again
    pub resume: Option<(String, f64)>,
    pub t: f64,
    pub dur: f64,
    pub t_at: Option<Instant>,
    pub playing: bool,
    pub ad: bool,
    pub can_skip: bool,
    /// (seconds until YouTube offers Skip, seconds left in the ad), -1 = unknown
    pub ad_cd: (i32, i32),
    /// the ad's own clock: (seconds in, its length), from yt-time while an ad plays
    pub ad_pos: (f64, f64),
    pub ended_for: String,
    pub started: Option<Instant>,
    pub seek_hold: Option<(f64, Instant)>,
    pub volume: u8,
    pub muted: bool,
    pub rating: String,
    /// YouTube labels the playing track "made with AI" (from the service)
    pub ai: bool,
    pub auto_skip: (u32, Option<Instant>),
    pub stale_check: Option<(Instant, String, f64)>,
    pub err_check: Option<(Instant, String, f64)>,
    pub presence: Option<ytune_core::discord::Presence>,
}

impl Default for Now {
    fn default() -> Self {
        Now {
            want: String::new(),
            prev: String::new(),
            resume: None,
            t: 0.0,
            dur: 0.0,
            t_at: None,
            playing: false,
            ad: false,
            can_skip: false,
            ad_cd: (-1, -1),
            ad_pos: (0.0, 0.0),
            ended_for: String::new(),
            started: None,
            seek_hold: None,
            volume: 80,
            muted: false,
            rating: "none".into(),
            ai: false,
            auto_skip: (0, None),
            stale_check: None,
            err_check: None,
            presence: None,
        }
    }
}

impl Now {
    /// Position now, moving on from the last report while playing.
    pub fn pos(&self) -> f64 {
        let t = match (self.playing && !self.ad, self.t_at) {
            (true, Some(at)) => self.t + at.elapsed().as_secs_f64(),
            _ => self.t,
        };
        if self.dur > 0.0 { t.min(self.dur) } else { t }
    }
}

/// Images are drawn again once the list view has not moved for this long.
pub const SCROLL_SETTLE: Duration = Duration::from_millis(80);
/// Decoded covers kept in memory (RGBA): about 170 card thumbnails at 300 px, or 50 at 544 px.
pub const COVER_CACHE_BYTES: usize = 64 << 20;

/// Images are drawn again once the terminal size has not changed for this long.
pub const RESIZE_SETTLE: Duration = Duration::from_millis(200);

/// Card thumbnails: pixels per side (bigger than any card box's cover, which is scaled to fit).
pub const THUMB_PX: u32 = 300;
/// The cover the service fetches only to pick the Discord badge colour: no UI is open to read it.
pub const BADGE_PX: u32 = 96;
/// page / search header covers
pub const COVER_PX: u32 = 544;
/// Now Playing's cover (its box is often wider than 544 px)
pub const HIRES_PX: u32 = 1200;
/// A card thumbnail fetch that has not answered by then frees its slot.
pub const THUMB_TIMEOUT: Duration = Duration::from_secs(15);

pub enum CoverSlot {
    Loading,
    Ready(Arc<Picture>),
    Failed,
}

/// Clickable areas of the last frame (written while drawing).
#[derive(Default, Clone, Debug)]
pub struct Hits {
    /// nav entries: 0..3 screens, 3.. playlists
    pub nav: Vec<(Rect, usize)>,
    /// panel rects (click focuses)
    pub panels: Vec<(Rect, Focus)>,
    /// main list (rect, scroll offset)
    pub list: Option<(Rect, usize)>,
    pub queue: Option<(Rect, usize)>,
    /// Now Playing: the rect reserved for the cover and the text block under it (never overlap)
    pub cover: Option<Rect>,
    pub now_text: Option<Rect>,
    /// Fila / Letra tabs in the Now Playing side panel
    pub tabs: Vec<(Rect, Focus)>,
    pub filters: Vec<(Rect, usize)>,
    pub lib_tabs: Vec<(Rect, usize)>,
    /// Library > Playlists: the search field
    pub lib_filter: Option<Rect>,
    pub suggestions: Vec<(Rect, usize)>,
    pub search_input: Option<Rect>,
    pub progress: Option<Rect>,
    pub volume: Option<Rect>,
    /// the "NNN%" after the volume slider (a click types the value)
    pub vol_pct: Option<Rect>,
    pub buttons: Vec<(Rect, Action)>,
    /// synced lyrics rows on screen: (row rect, line index); a click seeks to that line
    pub lyrics: Vec<(Rect, usize)>,
    /// card covers on screen this frame (fetched after the frame, see State::card_cover_fx)
    pub card_covers: Vec<String>,
    /// album / playlist page header buttons: (rect, action row in the page list)
    pub page_actions: Vec<(Rect, usize)>,
    /// Configurações: (rect, row, option; None = the row's button)
    pub settings: Vec<(Rect, usize, Option<usize>)>,
    /// "Ouvir junto": its buttons, rule lines and member rows
    pub together: Vec<(Rect, together::TogetherHit)>,
    /// "Salvar fila" modal: its columns, search, buttons and options
    pub save: Vec<(Rect, save::SaveHit)>,
    /// the folder browser
    pub folders: Vec<(Rect, folders::FolderHit)>,
    /// Library > Local: scope pills and folder buttons
    pub local: Vec<(Rect, folders::LocalHit)>,
}

pub struct State {
    pub cfg: Config,
    pub keymap: Keymap,
    pub screen: Screen,
    pub focus: Focus,
    /// nav panel cursor: 0..3 screens, then playlists
    pub nav_sel: usize,
    pub nav_off: Cell<usize>,
    pub nav_playlists: Vec<Value>,
    pub view: View,
    /// tab of the Now Playing side panel: Focus::Queue or Focus::Lyrics
    pub now_tab: Focus,
    /// Now Playing was opened for a list still loading (the queue is empty for a moment)
    pub view_wait: bool,
    pub pages: Vec<PageView>,
    pub home: ListView,
    pub search: SearchState,
    pub library: LibState,
    /// scanned once per run (None: not yet)
    pub local_songs: Option<LocalSongs>,
    pub queue: Queue,
    pub qsel: usize,
    pub qoff: Cell<usize>,
    /// the queue view was scrolled with the wheel: drawing does not snap it back to the cursor
    pub queue_free: Cell<bool>,
    /// a wheel step was taken since the last frame (bursts of wheel events count once)
    pub wheel_used: bool,
    /// (cover url, loaded) the theme was last derived from
    pub theme_src: (String, bool),
    /// last terminal size change: images wait until the size settles
    pub resize_at: Option<Instant>,
    /// badge gradient nearest to the playing cover (Discord liked badge, colour "follow the music")
    pub badge_auto: usize,
    /// a terminal UI is subscribed to the service: it picks the badge colour from the cover it shows
    pub ui_connected: bool,
    /// the service owns a Discord worker (with no UI it picks the badge colour itself)
    pub discord_worker: bool,
    /// (cover URL, badge colour) already picked, so going back to a track does not fetch again
    badge_cache: Vec<(String, usize)>,
    /// cover URL being fetched for the badge colour
    badge_pending: Option<String>,
    /// last (cover URL, colour) the UI sent to the service
    badge_sent: Option<(String, usize)>,
    /// Configurações: cursor and the last update check
    pub settings: settings::SettingsState,
    /// Configurações > Extensões
    pub ext: extensions::ExtState,
    /// last time the list view moved (images wait until it rests for SCROLL_SETTLE)
    pub scroll_at: Option<Instant>,
    view_sig: u64,
    /// arrival order of covers (the cache drops the oldest when it is over COVER_CACHE_BYTES)
    cover_seq: HashMap<String, u64>,
    cover_n: u64,
    pub now: Now,
    pub lyrics: Lyrics,
    pub overlay: Overlay,
    pub toast: Option<(String, Instant)>,
    /// a newer TUI release (the footer and Configurações offer to install it)
    pub update_ready: Option<String>,
    /// "O que há de novo": the news document known (download or cache)
    pub news_doc: Option<String>,
    /// open the news overlay once it arrives (the first run after an update)
    pub news_pending: bool,
    /// the news pictures by URL (None: downloading or failed)
    pub news_pics: HashMap<String, Option<news::NewsPic>>,
    pub theme: ThemeState,
    pub covers: HashMap<String, CoverSlot>,
    /// card thumbnails being fetched (at most MAX_THUMB_FETCHES at a time)
    pub thumbs_pending: std::collections::HashMap<String, Instant>,
    /// covers asked for again at a bigger size (a card's small one was cached), with that size
    pub big_req: std::collections::HashMap<String, u32>,
    pub cover_url: String,
    /// terminal graphics protocol for real cover images (None: half blocks)
    pub gfx: Option<crate::ui::gfx::Gfx>,
    pub logged: bool,
    /// `logged` comes from the service's memory of the last sign-in (its player has not read the
    /// cookies yet): shown as signed in, but no session cookies here until it has.
    pub logged_remembered: bool,
    /// client mode: when the service's cookies were last asked for (they are re-asked every
    /// COOKIES_REASK, since Google rotates session cookies and an old copy browses signed out)
    pub cookies_asked: Instant,
    pub account: String,
    pub player: PlayerState,
    pub width: u16,
    pub height: u16,
    pub hits: RefCell<Hits>,
    pub last_click: Option<(Instant, u16, u16)>,
    pub drag: Option<&'static str>,
    /// the volume percentage being typed: (digits, untouched: the first digit replaces them)
    pub vol_edit: Option<(String, bool)>,
    pub quit: bool,
    pub dirty: bool,
    /// the terminal changed size: the loop repaints everything and drops encoded images
    pub resized: bool,
    pub seq: u64,
    pub login_open: bool,
    /// icons = "auto": the startup found the icon font active in this terminal
    pub lite_auto: bool,
    /// what the icon visual check's answer is saved against (fontsetup::check_key)
    pub icons_key: String,
    /// --unicode: Unicode icons for this run (not saved)
    pub force_unicode: bool,
    /// the icon font setup screen, shown instead of the app
    pub setup: Option<setup::Setup>,
    /// the pending update check is the startup one: say nothing unless there is a newer version
    pub update_quiet: bool,
    /// runs inside the background service: no covers, lyrics or browsing
    pub headless: bool,
    /// client of the background service: playback state is mirrored, actions become commands
    pub remote: bool,
    /// service hibernation: the web player was dropped while idle; the next play recreates it
    pub hibernating: bool,
    /// the Discord presence was cleared after a long pause: stays cleared until playback resumes
    pub presence_idle: bool,
    /// listening time of the playing track (only where playback happens, with scrobbling on)
    pub tracker: ytune_core::scrobble::Tracker,
    /// ListenBrainz login and queue, for Configurações
    pub scrobble: scrobble::ScrobbleView,
    /// tests: the wall clock the tracker sees (None = Instant::now())
    pub scrobble_now: Option<Instant>,
    /// "Ouvir junto": the room the service is in (client mode)
    pub together: together::Together,
}

pub fn cmd_str(op: &str, extra: &str) -> String {
    if extra.is_empty() { format!("{{op:'{op}'}}") } else { format!("{{op:'{op}',{extra}}}") }
}

/// Client mode: how often the service's session cookies are fetched again.
pub const COOKIES_REASK: Duration = Duration::from_secs(600);
/// Client mode: how soon to ask again when the service had no cookies yet behind a remembered sign-in.
pub const COOKIES_RETRY: Duration = Duration::from_secs(3);

impl State {
    pub fn new(cfg: Config, browse_only: Option<String>) -> (State, Vec<String>) {
        let (keymap, errors) = Keymap::new(&cfg.keys);
        crate::model::set_ai_scan(cfg.ai_scan);
        let palette = if cfg.theme == "fixed" { fixed_palette(&cfg) } else { theme::mono() };
        let mut queue = Queue::default();
        queue.prefer_video = cfg.prefer_video;
        queue.shuffle = cfg.shuffle;
        queue.repeat = cfg.repeat.min(2);
        let now = Now { volume: cfg.volume.min(100), ..Default::default() };
        let st = State {
            keymap,
            screen: Screen::Home,
            focus: Focus::Main,
            nav_sel: 0,
            nav_off: Cell::new(0),
            nav_playlists: vec![],
            view: View::Browse,
            now_tab: Focus::Queue,
            view_wait: false,
            pages: vec![],
            home: ListView { loading: true, ..Default::default() },
            search: SearchState::default(),
            library: LibState::default(),
            local_songs: None,
            queue,
            qsel: 0,
            qoff: Cell::new(0),
            queue_free: Cell::new(false),
            wheel_used: false,
            theme_src: (String::new(), false),
            resize_at: None,
            badge_auto: ytune_core::discord::BADGE_NEUTRAL,
            ui_connected: false,
            discord_worker: false,
            badge_cache: vec![],
            badge_pending: None,
            badge_sent: None,
            settings: Default::default(),
            ext: Default::default(),
            scroll_at: None,
            view_sig: 0,
            cover_seq: HashMap::new(),
            cover_n: 0,
            now,
            lyrics: Lyrics::default(),
            overlay: Overlay::None,
            toast: None,
            update_ready: None,
            news_doc: None,
            news_pending: false,
            news_pics: HashMap::new(),
            theme: ThemeState::new(palette, cfg.background == "terminal"),
            covers: HashMap::new(),
            thumbs_pending: Default::default(),
            big_req: Default::default(),
            cover_url: String::new(),
            gfx: None,
            logged: false,
            logged_remembered: false,
            cookies_asked: Instant::now(),
            account: String::new(),
            player: match browse_only {
                Some(r) => PlayerState::BrowseOnly(r),
                None => PlayerState::Off,
            },
            width: 100,
            height: 30,
            hits: RefCell::new(Hits::default()),
            vol_edit: None,
            last_click: None,
            drag: None,
            quit: false,
            dirty: true,
            resized: false,
            seq: 0,
            login_open: false,
            lite_auto: false,
            icons_key: String::new(),
            force_unicode: false,
            setup: None,
            update_quiet: false,
            headless: false,
            remote: false,
            hibernating: false,
            presence_idle: false,
            tracker: Default::default(),
            scrobble: Default::default(),
            scrobble_now: None,
            together: Default::default(),
            cfg,
        };
        (st, errors)
    }

    /// First effects: home, and the player (its profile holds the Google session cookies).
    pub fn init(&mut self) -> Vec<Effect> {
        let mut fx = if self.headless { vec![] } else { vec![Effect::Fetch(Req::Home)] };
        if self.remote {
            return fx;
        }
        if self.player == PlayerState::Off {
            self.player = PlayerState::Starting;
            fx.push(Effect::StartPlayer);
        }
        fx
    }

    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    pub fn toast(&mut self, s: impl Into<String>) {
        let s = s.into();
        if ytune_core::diag::on() {
            crate::diag::toast(&s);
        }
        self.toast = Some((s, Instant::now()));
    }

    pub fn layout_mode(&self) -> LayoutMode {
        if self.width >= 120 {
            LayoutMode::Wide
        } else if self.width >= 80 {
            LayoutMode::Medium
        } else {
            LayoutMode::Narrow
        }
    }

    /// Something is in the queue (the Tocando strip / Now Playing view exist).
    pub fn has_track(&self) -> bool {
        !self.queue.items.is_empty()
    }

    /// Panels that can take the focus in the current view.
    pub fn panel_visible(&self, f: Focus) -> bool {
        match self.view {
            View::Browse => match f {
                Focus::Nav => self.cfg.sidebar || self.layout_mode() == LayoutMode::Narrow,
                Focus::Main => true,
                Focus::Now => self.has_track(),
                Focus::Queue | Focus::Lyrics => false,
            },
            View::Now => matches!(f, Focus::Now | Focus::Queue | Focus::Lyrics),
        }
    }

    /// Keeps view and focus consistent: no track -> Browse (state A); a hidden focus -> a visible one.
    pub fn fix_view(&mut self) {
        if self.has_track() {
            self.view_wait = false;
        } else if !self.view_wait {
            self.view = View::Browse;
        }
        if !self.panel_visible(self.focus) {
            self.focus = if self.view == View::Now { Focus::Now } else { Focus::Main };
        }
    }

    /// Opens the Now Playing view (`tab`: focus that side tab instead of the player).
    pub fn open_now(&mut self, tab: Option<Focus>) -> Vec<Effect> {
        if !self.has_track() && !self.view_wait {
            return vec![];
        }
        self.view = View::Now;
        self.search.editing = false;
        match tab {
            Some(t) => {
                self.now_tab = t;
                self.focus = t;
                if t == Focus::Lyrics {
                    return self.load_lyrics();
                }
            }
            None => self.focus = Focus::Now,
        }
        vec![]
    }

    /// Back to browsing (state B).
    pub fn close_now(&mut self) {
        self.view = View::Browse;
        self.focus = Focus::Main;
    }

    pub fn cycle_focus(&mut self, d: isize) {
        let n = FOCUS_ORDER.len() as isize;
        let mut i = FOCUS_ORDER.iter().position(|f| *f == self.focus).unwrap_or(1) as isize;
        for _ in 0..n {
            i = (i + d).rem_euclid(n);
            if self.panel_visible(FOCUS_ORDER[i as usize]) {
                break;
            }
        }
        self.focus = FOCUS_ORDER[i as usize];
    }

    /// How soon the loop should wake up without input; None = sleep until something happens.
    pub fn tick_rate(&self) -> Option<Duration> {
        if self.news_animating() {
            return Some(Duration::from_millis(40));
        }
        if self.theme.animating() {
            return Some(Duration::from_millis(33));
        }
        if self.resize_at.is_some() {
            return Some(Duration::from_millis(50));
        }
        if self.scroll_at.is_some() {
            return Some(Duration::from_millis(30));
        }
        if self.gfx.as_ref().map(|g| g.busy()).unwrap_or(false) {
            return Some(Duration::from_millis(20));
        }
        if !self.thumbs_pending.is_empty() {
            return Some(Duration::from_secs(1));
        }
        if self.pages.iter().any(|p| p.retry_at.is_some()) {
            return Some(Duration::from_millis(250));
        }
        if self.search.sugg_due.is_some() {
            return Some(Duration::from_millis(50));
        }
        if (self.now.playing && !self.now.want.is_empty()) || self.now.ad {
            return Some(Duration::from_millis(250));
        }
        if self.toast.is_some() || self.now.stale_check.is_some() || self.now.err_check.is_some() || !self.keymap.pending_label().is_empty() {
            return Some(Duration::from_millis(500));
        }
        None
    }

    /// The next page of the current list when the cursor or the view is within a few items of its end.
    pub fn load_more_if_near_end(&mut self) -> Vec<Effect> {
        let target = if let Some(p) = self.pages.last() {
            MoreTarget::Page(p.seq)
        } else {
            match self.screen {
                Screen::Search => MoreTarget::Search(self.search.seq),
                Screen::Library => MoreTarget::Library(self.library.tab),
                _ => return vec![],
            }
        };
        let endpoint = if matches!(target, MoreTarget::Search(_)) { "search" } else { "browse" };
        let h = self.hits.borrow().list.map(|(r, _)| r.height as usize);
        let Some(l) = self.current_list_mut() else { return vec![] };
        // the cursor within 5 items of the end, or the view (as last drawn) within 5 lines of it
        let view_end = h.map(|h| l.offset.get() + h + 5 >= l.lines().len()).unwrap_or(false);
        if l.more_loading || l.loading || !(l.items_after_sel() <= 5 || view_end) {
            return vec![];
        }
        let Some(token) = l.more.clone() else { return vec![] };
        l.more_loading = true;
        vec![Effect::Fetch(Req::ListMore { target, endpoint, token })]
    }

    /// Start of a batch of queued events: the wheel may take one step again. Called every loop
    /// turn, so a wheel event that did not lead to a frame can never block the next ones.
    pub fn begin_batch(&mut self) {
        self.wheel_used = false;
    }

    /// Images wait: the window is being resized or the list is scrolling.
    pub fn images_held(&self) -> bool {
        self.resizing() || self.scroll_at.map(|t| t.elapsed() < SCROLL_SETTLE).unwrap_or(false)
    }

    /// After a frame: did the visible part of the list move (scroll, carousel, page)? Starts the
    /// scroll hold.
    pub fn view_moved(&mut self) -> bool {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.view as u8, self.screen as u8, self.pages.len(), self.width, self.height).hash(&mut h);
        if let Some(l) = self.current_list() {
            l.offset.get().hash(&mut h);
            let mut offs: Vec<(usize, usize)> = l.card_off.borrow().iter().map(|(a, b)| (*a, *b)).collect();
            offs.sort();
            offs.hash(&mut h);
        }
        let sig = h.finish();
        let moved = sig != self.view_sig && self.view_sig != 0;
        self.view_sig = sig;
        if moved {
            self.scroll_at = Some(Instant::now());
        }
        moved
    }

    /// The cover pipeline's numbers for tui-gfx.log.
    pub fn gfx_stats(&self) -> String {
        let ready = self.covers.values().filter(|c| matches!(c, CoverSlot::Ready(_))).count();
        let failed = self.covers.values().filter(|c| matches!(c, CoverSlot::Failed)).count();
        let (enc, enc_b, queued, placed) = self.gfx.as_ref().map(|g| (g.encoded_len(), g.encoded_bytes(), g.queued_len(), g.placed_len())).unwrap_or_default();
        let [s_new, s_moved, s_reset, s_damaged] = self.gfx.as_ref().map(|g| g.sends()).unwrap_or_default();
        format!(
            "stats fetching={} covers={} ready={ready} failed={failed} cover_mb={:.1} encoded={enc} encoded_mb={:.1} encoding={queued} placed={placed} sent_new={s_new} sent_moved={s_moved} sent_reset={s_reset} sent_damaged={s_damaged}",
            self.thumbs_pending.len(),
            self.covers.len(),
            self.cover_bytes() as f64 / 1048576.0,
            enc_b as f64 / 1048576.0
        )
    }

    fn cover_bytes(&self) -> usize {
        self.covers.values().map(|c| if let CoverSlot::Ready(p) = c { p.rgba.len() } else { 0 }).sum()
    }

    /// The terminal was resized less than RESIZE_SETTLE ago.
    pub fn resizing(&self) -> bool {
        self.resize_at.map(|t| t.elapsed() < RESIZE_SETTLE).unwrap_or(false)
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        self.dirty = true;
        let fx = self.update_inner(msg);
        self.fix_view();
        self.sync_theme();
        let mut fx = fx;
        fx.extend(self.load_more_if_near_end());
        // the size settled: one more frame, with the images
        if self.resize_at.is_some() && !self.resizing() {
            self.resize_at = None;
            self.dirty = true;
        }
        // the list rests: one more frame, with the images
        if self.scroll_at.map(|t| t.elapsed() >= SCROLL_SETTLE).unwrap_or(false) {
            self.scroll_at = None;
            self.dirty = true;
        }
        // encodes finished on the workers
        if self.gfx.as_ref().map(|g| g.take_more()).unwrap_or(false) {
            self.dirty = true;
        }
        fx
    }

    fn update_inner(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Key(k) => self.on_key(k),
            Msg::Mouse(m) => self.on_mouse(m),
            Msg::Paste(s) => self.on_paste(&s),
            Msg::Resize(w, h) => {
                if (w, h) != (self.width, self.height) {
                    self.resized = true;
                }
                self.width = w;
                self.height = h;
                vec![]
            }
            Msg::Tick => self.on_tick(),
            Msg::Player(v) => self.on_player(v),
            Msg::Remote(v) => self.on_remote(v),
            Msg::Media(c) => self.media_cmd(c),
            Msg::Loaded(req, r) => self.on_loaded(req, r),
            Msg::Cover(url, r) => self.on_cover(url, r),
            Msg::Badge(url, r) => self.on_badge(url, r),
            Msg::News(doc) => self.on_news(doc),
            Msg::Ext(m) => self.on_ext(m),
            Msg::DiagExported(r) => {
                self.settings.diag_note = match r {
                    Ok(p) => ytune_core::i18n::trf("Salvo em {}", &[&p.display().to_string()]),
                    Err(_) => ytune_core::i18n::tr("Não deu para criar o arquivo de diagnóstico"),
                };
                vec![]
            }
            Msg::NewsImage(url, pic) => {
                self.news_pics.insert(url, pic);
                vec![]
            }
            Msg::Update(r) => {
                if std::mem::take(&mut self.update_quiet) && !matches!(r, Ok(Some(_))) {
                    return vec![];
                }
                if let Ok(Some(v)) = &r {
                    self.update_ready = Some(v.clone());
                }
                let note = match r {
                    Ok(Some(v)) => ytune_core::i18n::trf("Nova versão disponível: {}", &[&v]),
                    Ok(None) => ytune_core::i18n::tr("Você está na versão mais recente."),
                    Err(e) => ytune_core::i18n::trf("Não deu para verificar: {}", &[&e]),
                };
                self.settings.update_note = note.clone();
                self.toast(note);
                vec![]
            }
        }
    }

    /// Card thumbnails that never answered: their slot is freed (the card shows its icon).
    pub fn expire_thumbs(&mut self) -> bool {
        let stuck: Vec<String> = self.thumbs_pending.iter().filter(|(_, t)| t.elapsed() > THUMB_TIMEOUT).map(|(u, _)| u.clone()).collect();
        for u in &stuck {
            self.thumbs_pending.remove(u);
            self.covers.insert(u.clone(), CoverSlot::Failed);
        }
        !stuck.is_empty()
    }

    fn on_tick(&mut self) -> Vec<Effect> {
        let mut fx = vec![];
        if self.remote && self.logged && self.cookies_asked.elapsed() >= COOKIES_REASK {
            self.cookies_asked = Instant::now();
            if ytune_core::diag::on() {
                crate::diag::reask(self);
            }
            fx.extend(self.rc("get_cookies", json!({})));
        }
        if ytune_core::diag::on() && ytune_core::diag::every!(300_000) {
            crate::diag::heartbeat(self);
        }
        if self.expire_thumbs() {
            self.dirty = true;
        }
        if let Some((_, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            }
        }
        if let Some(due) = self.search.sugg_due {
            if due.elapsed() >= Duration::from_millis(150) {
                self.search.sugg_due = None;
                let q = self.search.input.text.trim().to_string();
                if !q.is_empty() {
                    self.search.sugg_seq += 1;
                    fx.push(Effect::Fetch(Req::Suggest { seq: self.search.sugg_seq, q }));
                }
            }
        }
        // an empty first page of a playlist: the second try (see on_loaded, ListMore)
        for p in self.pages.iter_mut() {
            if p.retry_at.is_some_and(|t| Instant::now() >= t) {
                p.retry_at = None;
                if ytune_core::diag::on() {
                    crate::diag::page_retry(p.seq, if p.list.more.is_some() { "fired" } else { "no-token" }, None);
                }
                match p.list.more.clone() {
                    Some(token) => fx.push(Effect::Fetch(Req::ListMore { target: MoreTarget::Page(p.seq), endpoint: "browse", token })),
                    None => p.list.more_loading = false,
                }
            }
        }
        fx.extend(self.playback_checks());
        fx
    }

    /// Thumbnails of the cards in the center list's carousels (all of them, cheap: urls only).
    fn visible_card_urls(&self) -> std::collections::HashSet<String> {
        let Some(l) = self.current_list() else { return Default::default() };
        l.card_sections().iter().flat_map(|(f, c)| (*f..f + c).filter_map(|r| l.item_at(r)).map(crate::model::art_thumb)).collect()
    }

    /// After a frame: fetches the covers of the cards on screen that are not cached yet, a few at a
    /// time (the next ones start as these arrive and the list redraws).
    pub fn card_cover_fx(&mut self) -> Vec<Effect> {
        const MAX_THUMB_FETCHES: usize = 4;
        let want = std::mem::take(&mut self.hits.borrow_mut().card_covers);
        let mut fx = vec![];
        for url in want {
            if self.thumbs_pending.len() >= MAX_THUMB_FETCHES {
                // the rest on a later frame (each arrival redraws)
                break;
            }
            if self.covers.contains_key(&url) {
                continue;
            }
            self.covers.insert(url.clone(), CoverSlot::Loading);
            self.thumbs_pending.insert(url.clone(), Instant::now());
            fx.push(Effect::Thumb(url));
        }
        fx
    }

    /// A cover for a big place (Now Playing, a page / search header) at `px`: fetched when missing,
    /// fetched again when only a card's small one is cached (shown meanwhile, replaced on arrival).
    pub fn want_cover(&mut self, url: &str, px: u32) -> Option<Effect> {
        if url.is_empty() {
            return None;
        }
        let eff = |u: String| if px > COVER_PX { Effect::CoverHi(u) } else { Effect::Cover(u) };
        match self.covers.get(url) {
            None => {
                self.covers.insert(url.to_string(), CoverSlot::Loading);
                self.big_req.insert(url.to_string(), px);
                Some(eff(url.to_string()))
            }
            Some(CoverSlot::Ready(p)) if p.side * 4 < px * 3 && self.big_req.get(url).map(|r| *r < px).unwrap_or(true) => {
                self.big_req.insert(url.to_string(), px);
                Some(eff(url.to_string()))
            }
            _ => None,
        }
    }

    pub fn on_cover(&mut self, url: String, r: Result<Arc<Picture>, String>) -> Vec<Effect> {
        let mut fx = vec![];
        let url_key = url.clone();
        self.thumbs_pending.remove(&url);
        let have = match self.covers.get(&url) {
            Some(CoverSlot::Ready(p)) => p.side,
            _ => 0,
        };
        match r {
            // a smaller copy arriving late never replaces a bigger one
            Ok(p) if p.side < have => {}
            Ok(p) => {
                if url == self.cover_url {
                    if self.remote {
                        // the service owns Discord: hand it the colour picked from the cover the UI shows
                        let hue = ytune_core::discord::badge_pick(ytune_core::color::two_colours(&p.rgba));
                        let sent = matches!(&self.badge_sent, Some((u, h)) if u == &url && *h == hue);
                        if !sent {
                            self.badge_sent = Some((url.clone(), hue));
                            fx.extend(self.rc("badge", json!({ "url": url, "hue": hue })));
                        }
                    } else {
                        fx.extend(self.presence_fx(Some(&p.rgba)));
                    }
                }
                self.covers.insert(url, CoverSlot::Ready(p));
            }
            Err(_) if have > 0 => {}
            Err(_) => {
                self.covers.insert(url, CoverSlot::Failed);
            }
        }
        // bounded by bytes: drop the oldest decoded covers, never the playing / theme cover, the
        // ones in flight or the cards of the current list
        self.cover_n += 1;
        self.cover_seq.insert(url_key, self.cover_n);
        if self.cover_bytes() > COVER_CACHE_BYTES || self.covers.len() > 400 {
            let keep = [self.cover_url.clone(), self.theme_source()];
            let on_screen = self.visible_card_urls();
            let mut old: Vec<(u64, String)> = self
                .covers
                .keys()
                .filter(|k| !keep.contains(k) && !self.thumbs_pending.contains_key(*k) && !on_screen.contains(*k))
                .map(|k| (self.cover_seq.get(k).copied().unwrap_or(0), k.clone()))
                .collect();
            old.sort();
            for (_, k) in old {
                if self.cover_bytes() <= COVER_CACHE_BYTES * 3 / 4 && self.covers.len() <= 300 {
                    break;
                }
                self.covers.remove(&k);
                self.cover_seq.remove(&k);
            }
        }
        fx
    }

    /// Applies the configured theme (after :theme or a cover change).
    /// Cover the "cover" theme follows: an open album / playlist page's own cover (like the desktop
    /// app), the search's top result while "Tudo" shows it as the header, else the playing track's.
    /// Now Playing always follows the playing track.
    pub fn theme_source(&self) -> String {
        if self.view == View::Now {
            return self.cover_url.clone();
        }
        if let Some(p) = self.pages.last() {
            let kind = p.x["kind"].as_str().unwrap_or("");
            if matches!(kind, "album" | "single" | "ep" | "playlist" | "mix") {
                if let Some(t) = p.header["thumb"].as_str().filter(|t| !t.is_empty()) {
                    return t.to_string();
                }
            }
        } else if self.screen == Screen::Search && self.search.filter == 0 {
            if let Some(top) = &self.search.top {
                let t = crate::model::art_thumb(top);
                if !t.is_empty() {
                    return t;
                }
            }
        }
        self.cover_url.clone()
    }

    /// Re-themes when the theme's cover changes or arrives (page opened / closed, track change).
    fn sync_theme(&mut self) {
        if self.cfg.theme != "cover" {
            return;
        }
        let src = self.theme_source();
        let ready = matches!(self.covers.get(&src), Some(CoverSlot::Ready(_)));
        if (src.clone(), ready) != self.theme_src {
            self.theme_src = (src, ready);
            self.apply_theme();
        }
    }

    pub fn apply_theme(&mut self) {
        let pal = if self.cfg.theme == "fixed" {
            fixed_palette(&self.cfg)
        } else {
            match self.covers.get(&self.theme_source()) {
                Some(CoverSlot::Ready(p)) => theme::from_cover(&p.rgba),
                // nothing to follow yet (no cover): Mono
                _ => theme::mono(),
            }
        };
        self.theme.terminal_bg = self.cfg.background == "terminal";
        self.theme.go(pal, true);
    }

    /// Discord liked badge URL for the current setting (colour 0 = follow the music).
    pub fn badge_url(&self) -> String {
        let [style, color] = self.cfg.discord_badge;
        let hue = if color > 0 { color - 1 } else { self.badge_auto };
        ytune_core::discord::badge_url(style, hue)
    }

    /// The playing track's cover, when it has one.
    fn badge_cover(&self) -> Option<String> {
        self.queue.current().map(crate::model::art_thumb).filter(|u| !u.is_empty())
    }

    fn remember_badge(&mut self, url: &str, hue: usize) {
        self.badge_cache.retain(|(u, _)| u != url);
        self.badge_cache.push((url.to_string(), hue));
        if self.badge_cache.len() > 32 {
            self.badge_cache.remove(0);
        }
    }

    /// With no UI to read the cover, the service fetches a small copy to pick the badge colour.
    fn badge_fetch_fx(&mut self) -> Vec<Effect> {
        if !self.headless || !self.discord_worker || self.ui_connected || self.cfg.discord_badge[1] != 0 {
            return vec![];
        }
        let Some(url) = self.badge_cover() else { return vec![] };
        if self.badge_pending.as_deref() == Some(url.as_str()) || self.badge_cache.iter().any(|(u, _)| u == &url) {
            return vec![];
        }
        self.badge_pending = Some(url.clone());
        vec![Effect::BadgeColor(url)]
    }

    fn on_badge(&mut self, url: String, r: Result<usize, String>) -> Vec<Effect> {
        if self.badge_pending.as_deref() == Some(url.as_str()) {
            self.badge_pending = None;
        }
        let Ok(hue) = r else { return vec![] };
        self.remember_badge(&url, hue);
        if self.badge_cover().as_deref() != Some(url.as_str()) {
            return vec![];
        }
        self.set_badge_hue(hue)
    }

    /// The badge colour picked for the playing cover (by the UI, or by the service itself).
    pub fn set_badge_hue(&mut self, hue: usize) -> Vec<Effect> {
        let hue = hue.min(ytune_core::discord::BADGE_GRADIENTS.len() - 1);
        if let Some(url) = self.badge_cover() {
            self.remember_badge(&url, hue);
        }
        if self.badge_auto == hue {
            return vec![];
        }
        self.badge_auto = hue;
        self.now.presence = None;
        self.presence_fx(None)
    }

    pub fn presence_fx(&mut self, rgba: Option<&[u8]>) -> Vec<Effect> {
        if !self.cfg.discord_presence || self.remote {
            return vec![];
        }
        let mut fx = self.badge_fetch_fx();
        let Some(x) = self.queue.current() else { return fx };
        // the liked badge, as the desktop app: the chosen style, in the chosen gradient or (auto) the
        // one nearest to the playing cover's colours
        if let Some(r) = rgba {
            self.badge_auto = ytune_core::discord::badge_pick(ytune_core::color::two_colours(r));
        }
        let liked = self.now.rating == "like";
        let p = ytune_core::discord::Presence {
            video_id: self.now.want.clone(),
            title: x["title"].as_str().unwrap_or("").into(),
            artist: crate::model::song_sub(x),
            thumb: crate::model::art_thumb(x),
            playing: self.now.playing && !self.now.ad,
            start: ytune_core::discord::now_secs() - self.now.t.max(0.0) as i64,
            d: self.now.dur,
            liked,
            badge: if liked { self.badge_url() } else { String::new() },
        };
        let same = self.now.presence.as_ref().map(|o| {
            o.video_id == p.video_id
                && o.title == p.title
                && o.playing == p.playing
                && o.liked == p.liked
                && o.badge == p.badge
                && (o.d - p.d).abs() < 1.5
                && (!p.playing || (o.start - p.start).abs() <= 2)
        });
        if same == Some(true) {
            return fx;
        }
        // cleared after a long pause: nothing until it plays again
        if self.presence_idle {
            if !p.playing {
                return fx;
            }
            self.presence_idle = false;
        }
        self.now.presence = Some(p.clone());
        fx.push(Effect::Presence(p));
        fx
    }

    pub fn save_cfg(&mut self) -> Effect {
        self.cfg.volume = self.now.volume;
        self.cfg.shuffle = self.queue.shuffle;
        self.cfg.repeat = self.queue.repeat;
        Effect::SaveConfig
    }
}

pub fn fixed_palette(cfg: &Config) -> theme::Palette {
    let mut p = theme::mono();
    let get = |k: &str| cfg.colors.get(k).and_then(|v| theme::parse_hex(v));
    if let Some(c) = get("accent") {
        p.accent = c;
    }
    if let Some(c) = get("fg") {
        p.fg = c;
    }
    if let Some(c) = get("dim") {
        p.dim = c;
    }
    if let Some(c) = get("bg") {
        p.bg = c;
        p.panel = c;
    }
    p
}

/// A song from a bare video id (link, palette): title/artist come later from its radio.
pub fn bare_song(id: &str) -> Value {
    json!({ "kind": "song", "videoId": id, "title": id })
}
