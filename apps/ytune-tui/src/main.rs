// YTune terminal edition. Same core and same hidden official YouTube Music web player as the desktop
// app: ads play normally and only YouTube's own Skip button is ever pressed (on user action or the
// opt-in auto skip).
mod app;
mod cmd_install;
mod config;
mod diag;
mod effects;
mod fontsetup;
mod icons_install;
mod input;
mod model;
use ytune_service::player;
mod scheme;
mod self_update;
mod service;
mod ui;

use app::{Msg, State};
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableBracketedPaste, DisableBracketedPaste, EnableMouseCapture, Event, KeyEventKind};
use ratatui::crossterm::execute;
use serde_json::{json, Value};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const USAGE: &str = "ytune-tui diag status|on|off|export [--out DIR]
ytune-tui [--log=path] [--smoke] [--play-test VIDEO_ID [seconds]] [--version] [--help]
  --standalone       terminal UI with its own player, without the background service
  --install-icons    install the icon font (and a Windows Terminal \"YTune\" shortcut profile)
    --wt-all-profiles  also add the font to every Windows Terminal profile (backup kept)
  --uninstall-icons  remove them
  --check-icons      check that the icon font is installed and used, and whether album art can show
  --install          Windows: add the ytune / yt commands (copies them to a per-user folder on the user PATH)
  --uninstall        remove them
  --unicode          plain Unicode icons for this run
  --smoke            load home + search through InnerTube and print a summary (no terminal UI)
  --play-test ID     start the hidden web player on ID and print its bridge events (default 20 s)";

fn init_i18n(lang: &str) {
    ytune_core::i18n::load(&ui::CATALOGS);
    ytune_core::i18n::set(ytune_core::i18n::resolve_terminal(lang));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // which YTune joins listen-together rooms (the service runs in this binary too)
    ytune_service::together::set_app("tui");
    // before anything can replace the file (an update from inside the TUI reopens this path)
    let exe = std::env::current_exe().unwrap_or_default();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("ytune-tui {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // the service subcommand logs as "service" (always, to logs/); the TUI itself only with --log=path
    // (test driver) or in a diag build with diagnostic.json on
    let as_service = args.iter().skip(1).find(|a| !a.starts_with("--")).is_some_and(|a| a == "service");
    ytune_core::log::init_auto(if as_service { "service" } else { "tui" }, env!("CARGO_PKG_VERSION"));
    // diag status|on|off|export [--out DIR]
    if args.get(1).is_some_and(|a| a == "diag") {
        let code = ytune_core::diag::export::cli("tui", env!("CARGO_PKG_VERSION"), &args[2..], &[config::path()]);
        ytune_core::log::flush();
        std::process::exit(code);
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}

{}

{USAGE}", service::cli::USAGE, service::ext_cli::USAGE);
        return;
    }
    let (cfg, cfg_err) = config::load();
    init_i18n(&cfg.language);
    ui::glyphs::init_experiments(cfg.caps_variant);
    if args.iter().skip(1).find(|a| !a.starts_with("--")).is_some_and(|a| a == "update") {
        std::process::exit(self_update::main(&args));
    }
    if args.iter().any(|a| a == "--check-icons") {
        // the image query needs raw mode, like at startup
        use std::io::IsTerminal;
        let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        let images = tty.then(ratatui::crossterm::terminal::enable_raw_mode).and_then(Result::ok).map(|_| {
            let g = ui::gfx::Gfx::detect();
            let _ = ratatui::crossterm::terminal::disable_raw_mode();
            match g {
                Some(g) => format!("sharp images ({})", g.name()),
                None => "block characters (this terminal does not support images)".to_string(),
            }
        });
        let (report, ok) = fontsetup::check_report(images.as_deref());
        print!("{report}");
        std::process::exit(if ok { 0 } else { 1 });
    }
    for (flag, f) in [("--install-icons", icons_install::install as fn() -> Result<String, String>), ("--uninstall-icons", icons_install::uninstall), ("--install", cmd_install::install), ("--uninstall", cmd_install::uninstall)] {
        if args.iter().any(|a| a == flag) {
            match f() {
                Ok(m) => println!("{m}"),
                Err(e) => {
                    eprintln!("ytune-tui: {e}");
                    std::process::exit(1);
                }
            }
            if flag == "--install-icons" {
                if args.iter().any(|a| a == "--wt-all-profiles") {
                    match icons_install::patch_wt_all() {
                        Ok(m) => println!("{m}"),
                        Err(e) => eprintln!("ytune-tui: {e}"),
                    }
                } else if cfg!(windows) {
                    println!("Windows Terminal: run with --wt-all-profiles to add the font to its profiles, or start ytune-tui for the setup screen.");
                }
                println!("Close the terminal (all its windows) and open it again, once.");
            }
            return;
        }
    }
    if args.iter().any(|a| a == "--discord-test") {
        // a fake "listening" card for 15 s: checks the Discord connection without the web player
        let p = ytune_core::discord::Presence {
            video_id: "dQw4w9WgXcQ".into(),
            title: "YTune TUI - Discord test".into(),
            artist: "YTune".into(),
            thumb: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg".into(),
            playing: true,
            start: ytune_core::discord::now_secs() - 30,
            d: 212.0,
            liked: true,
            badge: ytune_core::discord::badge_url(cfg.discord_badge[0], cfg.discord_badge[1].saturating_sub(1)),
        };
        let bar = ytune_core::discord::Bar::from_str(&cfg.discord_bar);
        let ok = ytune_core::discord::probe(&p, bar, std::time::Duration::from_secs(15), &mut |s| println!("[discord] {s}"));
        std::process::exit(if ok { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--smoke") {
        std::process::exit(smoke());
    }
    if let Some(i) = args.iter().position(|a| a == "--play-test") {
        let id = args.get(i + 1).cloned().unwrap_or_default();
        let secs = args.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(20);
        std::process::exit(play_test(&id, secs));
    }
    match service::cli::parse(&args) {
        Err(e) => {
            eprintln!("ytune: {e}
{}", service::cli::USAGE);
            std::process::exit(2);
        }
        Ok(Some(service::cli::Cli::Service)) => {
            let code = run_service();
            ytune_core::log::flush();
            std::process::exit(code);
        }
        Ok(Some(service::cli::Cli::Ext(c))) => {
            let mut ask = |q: &str| -> bool {
                use std::io::Write;
                print!("{q}");
                let _ = std::io::stdout().flush();
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                matches!(line.trim().to_lowercase().as_str(), "y" | "yes" | "s" | "sim" | "j" | "ja" | "o" | "oui" | "si" | "sí")
            };
            let mut say = |l: &str| println!("{l}");
            let (code, out) = service::ext_cli::run(c, &service::ipc::endpoint(), &service::daemon::spawn_detached, &mut ask, &mut say);
            if !out.is_empty() {
                if code == 0 {
                    println!("{out}");
                } else {
                    eprintln!("ytune: {out}");
                }
            }
            std::process::exit(code);
        }
        Ok(Some(c)) => {
            let json = matches!(c, service::cli::Cli::Status { json: true } | service::cli::Cli::Queue { json: true });
            let (code, out) = service::cli::run(c, &service::ipc::endpoint(), &service::daemon::spawn_detached);
            if !out.is_empty() {
                if code == 0 || json {
                    println!("{out}");
                } else {
                    eprintln!("ytune: {out}");
                }
            }
            std::process::exit(code);
        }
        Ok(None) => {}
    }
    #[cfg(windows)]
    let mut cfg = cfg;
    #[cfg(windows)]
    if let Some(code) = cmd_install::offer(&mut cfg, &args) {
        std::process::exit(code);
    }
    scheme::register_current();
    let unicode = args.iter().any(|a| a == "--unicode");
    let standalone = args.iter().any(|a| a == "--standalone");
    if let Err(e) = run(cfg, cfg_err, unicode, standalone) {
        eprintln!("ytune-tui: {e}");
        std::process::exit(1);
    }
    if self_update::requested() {
        std::process::exit(self_update::after_tui(&exe, &args));
    }
}

/// icons = "auto": the icon font when this terminal draws it, else the setup screen (capable
/// terminals) or Unicode (basic ones, silently).
fn icon_font_setup(st: &mut State) {
    use fontsetup::FontState;
    // an update brought a new icon font: install it quietly over the old one (per user, no admin) and
    // keep the user's earlier visual check; open terminals only see it after a restart
    if icons_install::outdated() {
        let old_key = fontsetup::check_key(&fontsetup::probe());
        let r = icons_install::update_quiet();
        ytune_core::log::log("icons", json!({ "auto_update": r.is_ok() }));
        if r.is_ok() {
            let new_key = fontsetup::check_key(&fontsetup::probe());
            if let Some((answer, k)) = st.cfg.icons_check.clone().split_once(':') {
                if k == old_key {
                    st.cfg.icons_check = format!("{answer}:{new_key}");
                    let _ = config::save(&st.cfg);
                }
            }
            st.toast(ytune_core::i18n::tr("Ícones do YTune atualizados: reinicie o terminal para ver os novos"));
        }
    }
    let p = fontsetup::probe();
    let key = fontsetup::check_key(&p);
    let (state, why) = fontsetup::resolve(&p, &st.cfg.icons_check, &key);
    st.icons_key = key;
    ytune_core::log::log("icons", json!({ "term": format!("{:?}", p.term), "capable": p.capable, "installed": p.installed, "face": p.wt_face, "before_install": p.wt_before_install, "state": format!("{state:?}"), "reason": why }));
    st.lite_auto = state == FontState::Active;
    #[cfg(windows)]
    let wt = p.term == Some(fontsetup::Term::WindowsTerminal) && !fontsetup::wt_settings_paths(std::path::Path::new(&std::env::var("LOCALAPPDATA").unwrap_or_default())).is_empty();
    #[cfg(not(windows))]
    let wt = false;
    st.setup = app::setup::Setup::for_state(state, wt, fontsetup::vscode_settings_path().is_some());
    let want_cmd = cfg!(windows) && !st.cfg.cmd_asked && !cmd_install::installed();
    if let Some(s) = st.setup.as_mut() {
        s.cmd = want_cmd;
    } else if want_cmd {
        // terminals without the font setup (PowerShell's console, basic tier) still get the commands question
        st.setup = Some(app::setup::Setup::cmd_only());
    }
}

fn summary(shelves: &[Value]) -> String {
    shelves
        .iter()
        .map(|s| format!("{} ({})", s["title"].as_str().unwrap_or("-"), s["items"].as_array().map(|a| a.len()).unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Headless check of the InnerTube path the UI uses: home, search (+filter), suggestions, a page, lyrics.
fn smoke() -> i32 {
    let api = ytune_core::innertube::Api::new(effects::agent());
    let mut fails = 0;
    let mut step = |name: &str, r: Result<String, String>| match r {
        Ok(s) => println!("ok   {name}: {s}"),
        Err(e) => {
            fails += 1;
            println!("FAIL {name}: {e}");
        }
    };
    let t0 = Instant::now();
    let home = api.home(1);
    step("home", home.as_ref().map(|h| format!("{} shelves: {}", h.len(), summary(h))).map_err(|e| e.clone()));
    let all = api.search("daft punk", None).map(model::group_all);
    step("search all", all.as_ref().map(|h| summary(h)).map_err(|e| e.clone()));
    let songs = api.search("daft punk", Some("songs"));
    let first_song = songs.as_ref().ok().and_then(|s| s.iter().flat_map(|x| x["items"].as_array().cloned().unwrap_or_default()).find(|x| x["kind"] == "song"));
    step(
        "search songs",
        songs.as_ref().map(|_| first_song.as_ref().map(|x| format!("first: {} — {} [{}]", x["title"], model::song_sub(x), x["videoId"])).unwrap_or("no songs".into())).map_err(|e| e.clone()),
    );
    step("suggest", api.suggest("daft p").map(|v| v.join(", ")));
    let album = api.search("discovery daft punk", Some("albums")).ok().and_then(|s| s.iter().flat_map(|x| x["items"].as_array().cloned().unwrap_or_default()).find(|x| x["browseId"].is_string()));
    match album {
        Some(a) => step(
            "page",
            api.page(a["browseId"].as_str().unwrap()).map(|p| format!("{} — shelves: {}", p["header"]["title"], summary(p["shelves"].as_array().map(|v| v.as_slice()).unwrap_or(&[])))),
        ),
        None => step("page", Err("no album found".into())),
    }
    if let Some(s) = &first_song {
        let vid = s["videoId"].as_str().unwrap_or("");
        step("radio", api.next(Some(vid), None, None).map(|i| format!("{} tracks, continuation: {}", i["queue"].as_array().map(|a| a.len()).unwrap_or(0), i["continuation"].is_string())));
        step(
            "lyrics",
            api.lyrics_id(vid).and_then(|id| match id {
                Some(id) => api.lyrics(&id).map(|l| format!("synced={} lines={} source={}", l["synced"], l["lines"].as_array().map(|a| a.len()).unwrap_or(0), l["source"])),
                None => Ok("track has no lyrics".into()),
            }),
        );
    }
    // the Home screen as the UI draws it, from the real answer
    if let Ok(h) = &home {
        let (mut st, _) = State::new(config::Config::default(), Some("smoke".into()));
        st.update(Msg::Loaded(app::Req::Home, Ok(Value::from(h.clone()))));
        st.toast = None;
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        let _ = t.draw(|f| ui::draw(f, &st));
        let buf = t.backend().buffer().clone();
        println!("--- home screen (100x24) ---");
        for y in 0..24 {
            let line: String = (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect();
            println!("{}", line.trim_end());
        }
    }
    println!("{} in {:.1} s", if fails == 0 { "SMOKE OK" } else { "SMOKE FAILED" }, t0.elapsed().as_secs_f32());
    if fails == 0 { 0 } else { 1 }
}

/// Starts the hidden player on `id` and prints what the bridge reports. Nothing is skipped or muted.
fn play_test(id: &str, secs: u64) -> i32 {
    if id.len() != 11 {
        eprintln!("--play-test needs an 11-character video id");
        return 2;
    }
    let (tx, rx) = mpsc::channel::<Value>();
    let emit: player::Emit = std::sync::Arc::new(move |v| {
        let _ = tx.send(v);
    });
    let gpu_off = player::gpu_off_setting();
    println!("data dir: {}  gpu_off={gpu_off}  gui_running={}", ytune_core::paths::webview_dir().display(), player::gui_running());
    let h = match player::start(ytune_core::paths::webview_dir(), gpu_off, emit) {
        Ok(h) => h,
        Err(e) => {
            println!("player failed: {e}");
            return 1;
        }
    };
    let t0 = Instant::now();
    let (mut ready, mut times, mut playing_seen, mut last_t) = (false, 0, false, 0.0f64);
    while t0.elapsed() < Duration::from_secs(secs) {
        let Ok(v) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
        let ev = v["ev"].as_str().unwrap_or("?");
        let p = &v["p"];
        let el = t0.elapsed().as_secs_f32();
        match ev {
            "tui-ready" if !ready => {
                ready = true;
                println!("[{el:5.1}] tui-ready {} -> load {id}", p["url"]);
                h.send(player::PCmd::Load(id.to_string()));
                h.send(player::PCmd::Cookies);
            }
            "tui-cookies" => println!(
                "[{el:5.1}] cookies ok={} count={} logged={}",
                p["ok"],
                p["cookies"].as_object().map(|o| o.len()).unwrap_or(0),
                p["cookies"].as_object().map(|o| o.contains_key("SAPISID") || o.contains_key("__Secure-3PAPISID")).unwrap_or(false)
            ),
            "yt-time" => {
                times += 1;
                let t = p["t"].as_f64().unwrap_or(0.0);
                if p["s"].as_i64() == Some(1) && !p["ad"].as_bool().unwrap_or(false) && t > last_t {
                    playing_seen = true;
                }
                last_t = t;
                println!("[{el:5.1}] yt-time t={:.1} d={:.1} s={} ad={} id={} vol={}", t, p["d"].as_f64().unwrap_or(0.0), p["s"], p["ad"], p["id"], p["v"]);
            }
            "yt-log" => println!("[{el:5.1}] yt-log {}", p.as_str().unwrap_or("")),
            _ => println!("[{el:5.1}] {ev} {}", serde_json::to_string(p).unwrap_or_default().chars().take(200).collect::<String>()),
        }
    }
    h.send(player::PCmd::Cmd(app::cmd_str("pauseVideo", "")));
    std::thread::sleep(Duration::from_millis(300));
    drop(h);
    println!("{} (yt-time events: {times})", if playing_seen { "PLAY-TEST OK: playback advanced" } else { "PLAY-TEST: no advancing playback seen" });
    if playing_seen { 0 } else { 1 }
}

/// The background service (`ytune service`, normally started detached by `ytune on`).
fn run_service() -> i32 {
    match service::server::run(service::ipc::endpoint(), player::fake_requested()) {
        Ok(()) => 0,
        // `on` raced another start: that one serves
        Err(service::server::StartError::AlreadyRunning) => 0,
        Err(service::server::StartError::Other(e)) => {
            ytune_core::log::log("error", json!({ "where": "service", "e": e }));
            1
        }
    }
}

fn run(cfg: config::Config, cfg_err: Option<String>, unicode: bool, standalone: bool) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Msg>();
    let (mut st, key_errors) = State::new(cfg, None);
    st.force_unicode = unicode;
    // client mode: the service plays; this process browses and mirrors it
    let link = if standalone {
        None
    } else {
        let ep = service::ipc::endpoint();
        // whichever binary started the service (this one, `ytune-lite`), it is the one to use
        ytune_service::client::ensure_service(&ep, &service::daemon::spawn_detached, service::client::NEEDS)?;
        service::client::subscribe(&ep, tx.clone())?;
        st.remote = true;
        let link = service::client::Link::start(ep, tx.clone());
        // the service acts on this front end's settings (shared with the desktop: the last one wins)
        link.send(json!({ "cmd": "config", "args": service::client::service_config(&st.cfg) }));
        Some(link)
    };
    if ytune_core::diag::on() {
        diag::mode(&st, standalone);
    }
    if st.cfg.icons == "auto" && !unicode {
        icon_font_setup(&mut st);
    }
    if let Some(e) = cfg_err.or_else(|| key_errors.first().cloned()) {
        st.toast(e);
    } else if standalone && player::gui_running() {
        // both can play on the shared profile; only warn
        st.toast("The YTune desktop app is open too: pause it there to avoid two songs at once".to_string());
    }
    let mut runner = effects::Runner::new(tx.clone());
    runner.remote = link;
    // standalone: this process plays, so it runs Discord, the scrobbler and the system media
    // controls (in client mode the service does). Like the desktop app the Discord worker always
    // runs; the setting turns it on / off.
    if standalone {
        runner.start_integrations(&st.cfg, true, true, true);
    }

    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste);
    let size = terminal.size().map_err(|e| e.to_string())?;
    st.width = size.width;
    // before the input thread starts: the query reads the terminal's answer from stdin
    if st.cfg.covers == "auto" {
        st.gfx = ui::gfx::Gfx::detect();
        let gfx_info = json!({ "proto": st.gfx.as_ref().map(|g| g.name()), "font": st.gfx.as_ref().map(|g| g.font_size()), "size": [size.width, size.height] });
        ytune_core::log::log("gfx", gfx_info.clone());
        // always kept next to tui.toml when images are on, so a run without --log can be checked
        if st.gfx.is_some() {
            if let Some(dir) = config::path().parent() {
                let line = format!("{} {}
", ytune_core::discord::now_secs(), gfx_info);
                let _ = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("tui-gfx.log")).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
            }
        }
    }
    st.height = size.height;

    // input thread: blocking reads, forwarded to the loop
    let itx = tx.clone();
    std::thread::spawn(move || loop {
        let m = match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => Msg::Key(k),
            Ok(Event::Mouse(m)) => Msg::Mouse(m),
            Ok(Event::Resize(w, h)) => Msg::Resize(w, h),
            Ok(Event::Paste(s)) => Msg::Paste(s),
            Ok(_) => continue,
            Err(_) => break,
        };
        if itx.send(m).is_err() {
            break;
        }
    });

    // test driver: --keys="wait:5;/;type:daft punk;enter;wait:3;enter" feeds keystrokes to the loop
    let keys = ytune_core::log::arg("keys", "");
    if !keys.is_empty() {
        let ktx = tx.clone();
        std::thread::spawn(move || feed_keys(&keys, &ktx));
    }

    let logging = !ytune_core::log::arg("log", "").is_empty();
    let mut last_frame_log = Instant::now();
    let mut fx = st.init();
    // a quiet update check at startup: only a newer version shows (a toast and in Configurações)
    st.update_quiet = true;
    fx.push(app::Effect::CheckUpdate);
    // "O que há de novo": once after an update (never on a fresh install)
    fx.extend(st.news_start());
    runner.run(fx, &st.cfg);
    let result = (|| -> Result<(), String> {
        let mut pending_msg: Option<Msg> = None;
        let mut last_gfx_stats = Instant::now();
        loop {
            // a size change (event, or one the terminal never reported): re-layout from scratch,
            // wiping old cells and image pixels
            if let Ok(sz) = terminal.size() {
                if (sz.width, sz.height) != (st.width, st.height) || st.resized {
                    st.width = sz.width;
                    st.height = sz.height;
                    st.resized = false;
                    let _ = terminal.autoresize();
                    // everything goes: text, image pixels (also the scrollback), every image place
                    {
                        use std::io::Write;
                        let mut out = std::io::stdout();
                        let _ = write!(out, "[2J[3J");
                        let _ = out.flush();
                    }
                    clear_all(&mut terminal).map_err(|e| e.to_string())?;
                    if let Some(g) = &st.gfx {
                        g.reset();
                    }
                    st.resize_at = Some(Instant::now());
                    st.dirty = true;
                }
            }
            if st.dirty || st.theme.animating() {
                // images wait while the window is resized or the list is scrolling; frames drawn then
                // reserve nothing, so their cells are plain text (which also wipes old pixels)
                if let Some(g) = &st.gfx {
                    g.set_hold(st.images_held());
                }
                let bg = match st.theme.theme().bg {
                    ratatui::style::Color::Rgb(r, g, b) => Some((r, g, b)),
                    _ => None,
                };
                // one synchronized update: the text (ratatui's diff), then the images, nothing after
                let mut sync_out = std::io::stdout();
                let mut drawn = Ok(());
                let _ = ui::gfx::synced(&mut sync_out, |o| {
                    match terminal.draw(|f| ui::draw(f, &st)) {
                        Ok(frame) => {
                            // test driver: what the player rows actually show (every 3 s)
                            if logging && last_frame_log.elapsed() >= Duration::from_secs(3) {
                                last_frame_log = Instant::now();
                                let b = frame.buffer;
                                let rows: Vec<String> = (0..b.area.height)
                                    .map(|y| (0..b.area.width).map(|x| b[(x, y)].symbol()).collect::<String>())
                                    .filter(|l| l.contains('●') || l.contains('⏮'))
                                    .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                                    .collect();
                                ytune_core::log::log("frame", json!({ "view": format!("{:?}", st.view), "rows": rows }));
                            }
                        }
                        Err(e) => drawn = Err(e.to_string()),
                    }
                    if let Some(g) = &st.gfx {
                        g.emit(o, bg)?;
                    }
                    Ok(())
                });
                drawn?;
                st.dirty = false;
                st.wheel_used = false;
                // the list moved: hold the images until it rests (one more frame without them now)
                if st.view_moved() {
                    st.dirty = true;
                }
                // encodes finished (or more to do): another frame
                if st.gfx.as_ref().map(|g| g.take_more()).unwrap_or(false) {
                    st.dirty = true;
                }
                // cover pipeline stats to tui-gfx.log every 3 s while covers are on their way
                let busy = !st.thumbs_pending.is_empty() || st.gfx.as_ref().map(|g| g.busy()).unwrap_or(false);
                if busy && last_gfx_stats.elapsed() >= Duration::from_secs(3) {
                    last_gfx_stats = Instant::now();
                    ui::gfx::gfx_log(&st.gfx_stats());
                }
                // covers for the cards the frame showed
                let fx = st.card_cover_fx();
                if !fx.is_empty() {
                    runner.run(fx, &st.cfg);
                }
            }
            if st.quit {
                return Ok(());
            }
            // a frame asked for another one (images over the encode budget): draw it before waiting
            if st.dirty && st.gfx.is_some() && !st.images_held() {
                match rx.try_recv() {
                    Ok(m) => pending_msg = Some(m),
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(e) => return Err(e.to_string()),
                }
            }
            let msg = match pending_msg.take() {
                Some(m) => m,
                None => match st.tick_rate() {
                    Some(d) => match rx.recv_timeout(d) {
                        Ok(m) => m,
                        Err(mpsc::RecvTimeoutError::Timeout) => Msg::Tick,
                        Err(e) => return Err(e.to_string()),
                    },
                    None => rx.recv().map_err(|e| e.to_string())?,
                },
            };
            let mut fx = Vec::new();
            let mut next = Some(msg);
            // one wheel step per batch of queued events (a notch arrives as a burst)
            st.begin_batch();
            // drain what is already queued before drawing again
            while let Some(m) = next.take().or_else(|| rx.try_recv().ok()) {
                if let Msg::Player(v) = &m {
                    if v["ev"] == "tui-cookies" {
                        // whether the shared profile had a session: names and values are never logged
                        let n = v["p"]["cookies"].as_object().map(|o| o.len()).unwrap_or(0);
                        let logged = serde_json::from_value::<ytune_core::player::Cookies>(v["p"]["cookies"].clone()).map(|c| ytune_core::player::is_logged(&c)).unwrap_or(false);
                        ytune_core::log::log("p:tui-cookies", json!({ "ok": v["p"]["ok"], "count": n, "logged": logged, "e": v["p"]["e"] }));
                    } else if v["ev"] != "yt-time" || (if logging { v["p"]["t"].as_f64().is_some_and(|t| t.fract() < 0.26) } else { ytune_core::diag::every!(30_000) }) {
                        ytune_core::log::log(&format!("p:{}", v["ev"].as_str().unwrap_or("?")), v["p"].clone());
                    }
                }
                if let (Msg::Player(v), Some(p)) = (&m, &runner.player) {
                    if v["ev"] == "tui-cookies" {
                        let c = serde_json::from_value(v["p"]["cookies"].clone()).map_err(|e| e.to_string());
                        p.deliver_cookies(if v["p"]["ok"] == true { c } else { Err(v["p"]["e"].as_str().unwrap_or("?").into()) });
                    }
                }
                let is_key = matches!(m, Msg::Key(_));
                let player_ev = match &m {
                    Msg::Player(v) if v["ev"] == "yt-time" || v["ev"] == "yt-state" => Some(v["ev"].as_str().unwrap_or("").to_string()),
                    _ => None,
                };
                fx.extend(st.update(m));
                // what the Tocando view will show after each player event
                // after every yt-time only for the test driver (--log); otherwise state changes
                // and one yt-time every 30 s
                if let Some(ev) = player_ev.filter(|e| logging || e != "yt-time" || ytune_core::diag::every!(30_000)) {
                    let (t, d) = st.time_text();
                    ytune_core::log::log(
                        "now",
                        json!({ "after": ev, "t": t, "d": d, "playing": st.now.playing, "want": st.now.want, "prev": st.now.prev, "queue": st.queue.items.len() }),
                    );
                }
                if is_key {
                    ytune_core::log::log("ui", json!({ "focus": format!("{:?}", st.focus), "screen": format!("{:?}", st.screen), "pages": st.pages.len() }));
                }
            }
            let clear = runner.run(fx, &st.cfg);
            runner.media_sync(&st);
            if clear {
                clear_all(&mut terminal).map_err(|e| e.to_string())?;
                if let Some(g) = &st.gfx {
                    g.reset();
                }
                st.dirty = true;
            }
        }
    })();
    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    if let Some(p) = runner.player.take() {
        p.send(player::PCmd::Cmd(app::cmd_str("pauseVideo", "")));
        drop(p);
        std::thread::sleep(Duration::from_millis(200));
    }
    ytune_core::log::log("quit", json!({}));
    ytune_core::log::flush();
    if !standalone && result.is_ok() && !self_update::requested() {
        // closing the UI leaves the service playing: say how to stop it
        let cmd = if cfg!(windows) && !cmd_install::installed() { "ytune-tui off" } else { "ytune off" };
        println!("{}", ytune_core::i18n::trf("A música continua em segundo plano. Para parar: {}", &[&cmd]));
    }
    result
}

/// Wipes the screen and forces the next frame to redraw every cell. Not `Terminal::clear`: that one
/// asks the terminal where the cursor is first (a CPR query, 2 s timeout), and a terminal busy with a
/// resize (foot/niri on maximize) may not answer in time: "The cursor position could not be read
/// within a normal duration" closed the app. A fullscreen `resize` clears without asking.
fn clear_all<B: ratatui::backend::Backend>(terminal: &mut ratatui::Terminal<B>) -> Result<(), B::Error> {
    let area = terminal.size()?;
    terminal.resize(ratatui::layout::Rect::new(0, 0, area.width, area.height))
}

#[cfg(test)]
mod clear_tests {
    use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
    use ratatui::buffer::Cell;
    use ratatui::layout::{Position, Size};

    /// a terminal that never answers the cursor position query
    struct Mute(TestBackend);
    fn mute() -> std::io::Error {
        std::io::Error::other("The cursor position could not be read within a normal duration")
    }
    fn ok<T>(r: Result<T, std::convert::Infallible>) -> std::io::Result<T> {
        Ok(r.unwrap_or_else(|e| match e {}))
    }
    impl Backend for Mute {
        type Error = std::io::Error;
        fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, c: I) -> std::io::Result<()> { ok(self.0.draw(c)) }
        fn hide_cursor(&mut self) -> std::io::Result<()> { ok(self.0.hide_cursor()) }
        fn show_cursor(&mut self) -> std::io::Result<()> { ok(self.0.show_cursor()) }
        fn get_cursor_position(&mut self) -> std::io::Result<Position> { Err(mute()) }
        fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> std::io::Result<()> { ok(self.0.set_cursor_position(p)) }
        fn clear(&mut self) -> std::io::Result<()> { ok(self.0.clear()) }
        fn clear_region(&mut self, t: ClearType) -> std::io::Result<()> { ok(self.0.clear_region(t)) }
        fn size(&self) -> std::io::Result<Size> { ok(self.0.size()) }
        fn window_size(&mut self) -> std::io::Result<WindowSize> { ok(self.0.window_size()) }
        fn flush(&mut self) -> std::io::Result<()> { ok(Backend::flush(&mut self.0)) }
    }

    #[test]
    fn clear_never_asks_the_cursor_position() {
        let mut t = ratatui::Terminal::new(Mute(TestBackend::new(20, 4))).unwrap();
        t.draw(|f| f.render_widget(ratatui::widgets::Paragraph::new("hello"), f.area())).unwrap();
        assert!(t.clear().is_err(), "ratatui's clear queries the cursor (why clear_all exists)");
        super::clear_all(&mut t).unwrap();
        // the screen is wiped and the next frame redraws everything (the back buffer was reset)
        assert!(t.backend().0.buffer().content.iter().all(|c| c.symbol() == " "));
        t.draw(|f| f.render_widget(ratatui::widgets::Paragraph::new("hello"), f.area())).unwrap();
        assert_eq!(t.backend().0.buffer()[(0, 0)].symbol(), "h");
    }
}

fn feed_keys(script: &str, tx: &mpsc::Sender<Msg>) {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let key = |c: KeyCode| Msg::Key(KeyEvent::new(c, KeyModifiers::NONE));
    for step in script.split(';').filter(|s| !s.is_empty()) {
        let msgs: Vec<Msg> = if let Some(n) = step.strip_prefix("wait:") {
            std::thread::sleep(Duration::from_secs_f64(n.parse().unwrap_or(1.0)));
            continue;
        } else if let Some(t) = step.strip_prefix("type:") {
            t.chars().map(|c| key(KeyCode::Char(c))).collect()
        } else {
            vec![key(match step {
                "enter" => KeyCode::Enter,
                "esc" => KeyCode::Esc,
                "space" => KeyCode::Char(' '),
                "tab" => KeyCode::Tab,
                "backtab" => KeyCode::BackTab,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                s => KeyCode::Char(s.chars().next().unwrap_or(' ')),
            })]
        };
        ytune_core::log::log("key", json!({ "step": step }));
        for m in msgs {
            if tx.send(m).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

#[cfg(test)]
mod snapshots;
