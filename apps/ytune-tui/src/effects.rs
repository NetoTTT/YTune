// Effect runner: everything with I/O. Results come back to the loop as Msg.
use crate::app::{Effect, Msg, Req};
use crate::player::{self, PlayerHandle};
use serde_json::{json, Value};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use ytune_core::innertube::Api;

pub struct Runner {
    pub api: Api,
    pub agent: ureq::Agent,
    pub tx: Sender<Msg>,
    pub player: Option<PlayerHandle>,
    /// inside the service: no covers, browsing or setup; config writes only playback settings
    pub headless: bool,
    /// InnerTube requests fail at once (tests)
    pub offline: bool,
    pub persist: bool,
    pub fake_player: bool,
    pub journal: Option<crate::player::fake::Journal>,
    /// client mode: commands go to the service through this link
    pub remote: Option<crate::service::client::Link>,
    /// Discord presence, system media controls and the ListenBrainz worker (ytune-service): only
    /// where playback happens (the service, or --standalone; never the client)
    pub integrations: ytune_service::integrations::Integrations,
}

impl Runner {
    /// No integration runs yet: see `start_integrations`.
    pub fn new(tx: Sender<Msg>) -> Runner {
        let agent = agent();
        // worker output (media keys, scrobble events) comes back into the loop like any input;
        // the Mutex makes the Sender usable from the platform threads
        let etx = std::sync::Mutex::new(tx.clone());
        let emit: ytune_service::integrations::Emit = Arc::new(move |ev| {
            use ytune_service::integrations::IntegrationEv as E;
            let m = match ev {
                E::Media(c) => Msg::Media(c),
                E::Scrobble(p) => Msg::Player(json!({ "ev": "tui-scrobble", "p": p })),
            };
            let _ = etx.lock().map(|t| t.send(m));
        });
        let integrations = ytune_service::integrations::Integrations::new(emit, ytune_media::Config { dbus_name: "ytune_tui", display_name: "YTune TUI" });
        Runner { api: Api::new(agent.clone()), agent, tx, player: None, headless: false, offline: false, persist: true, fake_player: false, journal: None, remote: None, integrations }
    }

    /// The process that plays (service or --standalone): Discord, scrobbler and media controls as
    /// enabled; `media` false keeps the OS media controls untouched (tests).
    pub fn start_integrations(&mut self, cfg: &crate::config::Config, discord: bool, scrobble: bool, media: bool) {
        if discord {
            self.integrations.start_discord(cfg.discord_presence, &cfg.discord_bar);
        }
        if scrobble {
            self.integrations.start_scrobbler(cfg.scrobble);
        }
        self.integrations.set_media_owner(media);
        self.integrations.media_config(cfg.media_controls);
    }
}

/// Requests the service never makes (browsing belongs to the client).
fn browse_only(req: &Req) -> bool {
    matches!(req, Req::Home | Req::Search { .. } | Req::Suggest { .. } | Req::Page { .. } | Req::Library { .. } | Req::ListMore { .. } | Req::Lyrics { .. } | Req::NavPlaylists)
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into()
}

/// A cover from the CDN, or the one inside a local song.
fn cover(agent: &ureq::Agent, url: &str, px: u32) -> Result<ytune_core::covers::Picture, String> {
    match url.strip_prefix(ytune_service::local::COVER) {
        Some(path) => ytune_service::local::cover(path, px),
        None => ytune_core::covers::fetch(agent, url, px),
    }
}

/// The songs of each music folder, one list per folder. A folder that cannot be read gives no
/// songs; only when none of them can is it an error.
fn scan_folders(dirs: &[String]) -> Result<Value, String> {
    let mut err = None;
    let lists: Vec<Value> = dirs
        .iter()
        .map(|d| {
            ytune_service::local::scan(d).unwrap_or_else(|e| {
                err.get_or_insert(e);
                json!([])
            })
        })
        .collect();
    match err {
        Some(e) if lists.iter().all(|l| l.as_array().is_some_and(Vec::is_empty)) => Err(e),
        _ => Ok(Value::Array(lists)),
    }
}

/// Runs one InnerTube request (blocking; called on a worker thread).
pub fn run_req(api: &Api, req: &Req) -> Result<Value, String> {
    match req {
        Req::Home => api.home(4).map(Value::from),
        Req::Search { q, filter, .. } => {
            let f = crate::model::SEARCH_FILTERS[*filter].0;
            api.search(q, if f.is_empty() { None } else { Some(f) }).map(Value::from)
        }
        Req::Suggest { q, .. } => api.suggest(q).map(|v| json!(v)),
        Req::Page { x, .. } => api.page(x["browseId"].as_str().ok_or("no id")?),
        Req::Library { tab } => api.page(crate::model::LIB_TABS[*tab].0),
        Req::Local { dirs } => scan_folders(dirs),
        Req::Radio { song, .. } => api.next(song["videoId"].as_str(), None, None),
        Req::List { x, .. } => api.list_queue(x),
        Req::More { vid, cont, .. } => api.next(Some(vid), None, Some(cont)),
        Req::ListMore { endpoint, token, .. } => api.more(endpoint, token),
        Req::Lyrics { vid, x, fallback } => api.lyrics_for(vid, &ytune_core::item::track_of(vid, x), *fallback),
        Req::Rating { vid } => api.next(Some(vid), None, None),
        Req::Rate { vid, action, .. } => api.rate(vid, action).map(|_| Value::Null),
        Req::Account => api.account(),
        Req::NavPlaylists => api.page(crate::model::LIB_TABS[0].0),
        Req::PlayQuery { q, .. } => api.first_song(q),
    }
}

impl Runner {
    /// System media controls on / off; only in the process that owns them.
    pub fn media_config(&mut self, on: bool) {
        if self.remote.is_none() {
            self.integrations.media_config(on);
        }
    }

    /// Pushes the track / play state to the system media controls when it changed.
    pub fn media_sync(&mut self, st: &crate::app::State) {
        if self.integrations.has_media() {
            self.integrations.media_sync(st.media_info().as_ref());
        }
    }

    /// Returns true when the terminal must be cleared and fully redrawn.
    pub fn run(&mut self, fx: Vec<Effect>, cfg: &crate::config::Config) -> bool {
        let mut clear = false;
        for e in fx {
            match e {
                Effect::Fetch(req) if self.headless && browse_only(&req) => {}
                Effect::Fetch(req) if self.offline => {
                    let _ = self.tx.send(Msg::Loaded(req, Err("offline".into())));
                }
                Effect::Cover(_) | Effect::CoverHi(_) | Effect::Thumb(_) | Effect::CheckUpdate | Effect::FetchNews | Effect::NewsImage(_) | Effect::Setup(_) if self.headless => {}
                Effect::NewsImage(url) => {
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        let pic = ytune_core::news::fetch_image(&url, crate::app::news::PIC_PX).map(crate::app::news::NewsPic::new);
                        let _ = tx.send(Msg::NewsImage(url, pic));
                    });
                }
                Effect::FetchNews => {
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        // offline (or under the fake player): the last good copy
                        let doc = ytune_core::news::fetch().or_else(ytune_core::news::cached);
                        let _ = tx.send(Msg::News(doc));
                    });
                }
                Effect::Remote(v) => {
                    if let Some(l) = &self.remote {
                        l.send(v);
                    }
                }
                Effect::Fetch(req) => {
                    let (api, tx) = (self.api.clone(), self.tx.clone());
                    let diag = if ytune_core::diag::on() { crate::diag::fetch_start(&api, &req) } else { None };
                    std::thread::spawn(move || {
                        if let Some(d) = &diag {
                            ytune_core::innertube::diag_set_parent(d.id);
                        }
                        let r = run_req(&api, &req);
                        if let Some(d) = diag {
                            crate::diag::fetch_done(d, &req, &r);
                        }
                        let _ = tx.send(Msg::Loaded(req, r));
                    });
                }
                Effect::Player(c) => {
                    ytune_core::log::log("fx-player", json!({ "c": format!("{c:?}").chars().take(120).collect::<String>(), "has": self.player.is_some() }));
                    if let Some(p) = &self.player {
                        p.send(c);
                    }
                }
                Effect::StartPlayer => {
                    let tx = self.tx.clone();
                    let emit: player::Emit = Arc::new(move |v| {
                        let _ = tx.send(Msg::Player(v));
                    });
                    let started = if self.fake_player { Ok(player::fake::start(emit, self.journal.clone())) } else { player::start(ytune_core::paths::webview_dir(), player::gpu_off_setting(), emit) };
                    match started {
                        Ok(h) => self.player = Some(h),
                        Err(e) => {
                            let _ = self.tx.send(Msg::Player(json!({ "ev": "tui-player-error", "p": e })));
                        }
                    }
                }
                Effect::Cover(url) => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = cover(&agent, &url, crate::app::COVER_PX).map(Arc::new);
                        let _ = tx.send(Msg::Cover(url, r));
                    });
                }
                Effect::CoverHi(url) => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = cover(&agent, &url, crate::app::HIRES_PX).map(Arc::new);
                        let _ = tx.send(Msg::Cover(url, r));
                    });
                }
                Effect::Thumb(url) => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = ytune_core::covers::fetch(&agent, &url, crate::app::THUMB_PX).map(Arc::new);
                        let _ = tx.send(Msg::Cover(url, r));
                    });
                }
                // no UI to read the cover: a small copy, only for the Discord badge colour
                Effect::BadgeColor(_) if self.offline => {}
                Effect::BadgeColor(url) => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = ytune_core::covers::fetch(&agent, &url, crate::app::BADGE_PX)
                            .map(|p| ytune_core::discord::badge_pick(ytune_core::color::two_colours(&p.rgba)))
                            .map_err(|e| e.to_string());
                        let _ = tx.send(Msg::Badge(url, r));
                    });
                }
                Effect::DiagExport => {
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        let r = ytune_core::diag::export::export("tui", env!("CARGO_PKG_VERSION"), &[crate::config::path()], None).map(|x| x.path).map_err(|e| e.to_string());
                        let _ = tx.send(Msg::DiagExported(r));
                    });
                }
                Effect::CheckUpdate => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        // the TUI's own releases (tui-v*), not the desktop app's update feed
                        // diagnostic builds never offer an update: the normal release would silently
                        // drop the diagnostic log (see docs/DIAG.md); testers update by hand
                        if ytune_core::diag::is_diag_build() {
                            let _ = tx.send(Msg::Update(Ok(None)));
                            return;
                        }
                        let r = tui_latest(&agent).map(|v| v.filter(|v| ytune_core::updater::is_newer(v, env!("CARGO_PKG_VERSION"))));
                        let _ = tx.send(Msg::Update(r));
                    });
                }
                Effect::SaveConfig if self.headless => {
                    if self.persist {
                        // the client owns the rest of tui.toml: only playback settings are written
                        let (mut disk, _) = crate::config::load();
                        disk.volume = cfg.volume;
                        disk.shuffle = cfg.shuffle;
                        disk.repeat = cfg.repeat;
                        disk.idle_minutes = cfg.idle_minutes;
                        if let Err(e) = crate::config::save(&disk) {
                            ytune_core::log::log("error", json!({ "where": "config-save", "e": e }));
                        }
                    }
                }
                Effect::SaveConfig => {
                    if let Some(l) = &self.remote {
                        // the service takes the settings it acts on (auto skip, Discord, language...)
                        let _ = crate::config::save(cfg);
                        l.send(json!({ "cmd": "config", "args": crate::service::client::service_config(cfg) }));
                        continue;
                    }
                    if let Err(e) = crate::config::save(cfg) {
                        ytune_core::log::log("error", json!({ "where": "config-save", "e": e }));
                    }
                }
                Effect::SetCookies(c) => {
                    let mut jar = self.api.cookies.lock().unwrap();
                    if ytune_core::diag::on() {
                        crate::diag::set_cookies(&jar, &c);
                    }
                    *jar = c;
                }
                Effect::YtCfg(p) => {
                    if ytune_core::diag::on() {
                        crate::diag::ytcfg(&p);
                    }
                    let mut c = self.api.cfg.lock().unwrap();
                    c.client_version = p["clientVersion"].as_str().map(String::from).or(c.client_version.take());
                    c.visitor_data = p["visitorData"].as_str().map(String::from).or(c.visitor_data.take());
                }
                Effect::Logout => {
                    let r = match &self.player {
                        Some(p) => ytune_core::player::PlayerBackend::delete_cookies(p),
                        None => Err("player not running".into()),
                    };
                    let _ = self.tx.send(Msg::Player(json!({ "ev": "tui-logout", "p": { "ok": r.is_ok(), "e": r.err() } })));
                }
                Effect::Presence(p) => self.integrations.presence(p),
                Effect::MediaConfig(on) => self.media_config(on),
                Effect::DiscordConfig(..) if self.remote.is_some() => {}
                Effect::DiscordConfig(on, bar) => self.integrations.discord_config(on, &bar),
                // client mode: the service's worker does it (State sends those as commands)
                Effect::Scrobble(_) if self.remote.is_some() => {}
                Effect::Scrobble(op) => self.integrations.scrobble(op),
                Effect::Clear => clear = true,
                Effect::Ext(_) if self.headless || self.offline => {}
                Effect::Ext(op) => self.ext_op(op),
                Effect::Clipboard(text) => {
                    use std::io::Write;
                    let mut o = std::io::stdout();
                    let _ = o.write_all(crate::fontsetup::osc52(&text).as_bytes());
                    let _ = o.flush();
                }
                Effect::Setup(op) => {
                    use crate::app::setup::SetupOp;
                    let (name, r) = match op {
                        SetupOp::InstallFont => ("install", crate::icons_install::install()),
                        SetupOp::InstallCmd => ("cmd", crate::cmd_install::install()),
                        SetupOp::PatchWt => ("wt", crate::icons_install::patch_wt_all()),
                        SetupOp::PatchVsCode => ("vscode", crate::icons_install::patch_vscode()),
                        SetupOp::Copy(text) => {
                            use std::io::Write;
                            let mut o = std::io::stdout();
                            let _ = o.write_all(crate::fontsetup::osc52(&text).as_bytes());
                            let _ = o.flush();
                            ("copy", Ok(String::new()))
                        }
                    };
                    let (ok, msg) = match r {
                        Ok(m) => (true, m),
                        Err(e) => (false, e),
                    };
                    ytune_core::log::log("setup", json!({ "op": name, "ok": ok }));
                    let _ = self.tx.send(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": name, "ok": ok, "msg": msg } })));
                }
            }
        }
        clear
    }
}

/// The newest published YTune TUI version: the highest `tui-v*` tag in the repo's releases feed
/// (the Atom feed, not the REST API: that one allows 60 calls an hour per IP without a login).
pub fn tui_latest(agent: &ureq::Agent) -> Result<Option<String>, String> {
    let url = "https://github.com/NetoTTT/YTune/releases.atom";
    let mut r = agent.get(url).call().map_err(|e| e.to_string())?;
    let feed = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
    Ok(newest_tui(&feed))
}

fn newest_tui(feed: &str) -> Option<String> {
    let mut best: Option<String> = None;
    for part in feed.split("/releases/tag/tui-v").skip(1) {
        let v: String = part.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let v = v.trim_end_matches('.').to_string();
        if v.is_empty() || part[v.len()..].starts_with('-') {
            continue; // pre-release tags like tui-v0.2.0-beta
        }
        if best.as_deref().is_none_or(|b| ytune_core::updater::is_newer(&v, b)) {
            best = Some(v);
        }
    }
    best
}

#[cfg(test)]
mod tui_update_tests {
    #[test]
    fn picks_newest_tui_tag_only() {
        let feed = r#"<link href="https://github.com/NetoTTT/YTune/releases/tag/tui-v0.1.1"/>
            <link href="https://github.com/NetoTTT/YTune/releases/tag/tui-v0.2.0-beta"/>
            <link href="https://github.com/NetoTTT/YTune/releases/tag/lite-v0.1.6"/>
            <link href="https://github.com/NetoTTT/YTune/releases/tag/tui-v0.1.0"/>"#;
        assert_eq!(super::newest_tui(feed).as_deref(), Some("0.1.1"));
        assert_eq!(super::newest_tui("nothing"), None);
    }
}

impl Runner {
    /// Configurações > Extensões: file and network work off the UI thread, answered with Msg::Ext
    /// (each action ends with the store read again, so the page and the restart line follow).
    fn ext_op(&self, op: crate::app::extensions::ExtOp) {
        use crate::app::extensions::{ExtMsg, ExtOp};
        use ytune_core::ext;
        use ytune_core::i18n::{tr, trf};
        let tx = self.tx.clone();
        let remote = self.remote.is_some();
        std::thread::spawn(move || {
            let ep = crate::service::ipc::endpoint();
            let ep2 = ep.clone();
            let state = move || {
                // the player that plays: the service (client mode) or this process (--standalone)
                use crate::app::extensions::Player;
                let player = if remote {
                    crate::service::ext_cli::player_state(&ep2)
                } else {
                    #[cfg(windows)]
                    let e = ytune_service::player::ext::effective();
                    #[cfg(not(windows))]
                    let e: Option<String> = None;
                    e.map(Player::Running).unwrap_or(Player::NotRunning)
                };
                Msg::Ext(ExtMsg::State { master: ext::master_on(), reg: ext::Registry::load(), player })
            };
            let agent = || -> ureq::Agent { ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(120))).build().into() };
            let failed = |e: String| trf("Falhou: {}", &[&e]);
            let done = match op {
                ExtOp::Load => None,
                ExtOp::FetchCatalog => {
                    let r: Result<Vec<ext::CatalogExt>, String> = ext::fetch_catalog(&agent()).map(|c| c.visible(ext::os_name(), env!("CARGO_PKG_VERSION")).into_iter().cloned().collect());
                    let _ = tx.send(Msg::Ext(ExtMsg::Catalog(r)));
                    return;
                }
                ExtOp::Master(on) => Some(ext::set_master(on).err().map(failed).unwrap_or_default()),
                ExtOp::Toggle(id, on) => Some(match ext::set_enabled(&ext::root(), &id, on) {
                    // switched on with the master switch off: nothing changes in the player
                    Ok(()) if on && !ext::master_on() => tr("As extensões estão desligadas: ligue \"Ativar extensões\" acima"),
                    Ok(()) => String::new(),
                    Err(e) => failed(e),
                }),
                ExtOp::Remove(id) => {
                    let name = ext::Registry::load().get(&id).map(|e| e.name.clone()).unwrap_or_else(|| id.clone());
                    Some(match ext::uninstall(&ext::root(), &id) {
                        Ok(()) => trf("{} removida.", &[&name]),
                        Err(e) => failed(e),
                    })
                }
                ExtOp::Install(x) => Some(match ext::install_from_catalog(&agent(), &x) {
                    Ok(e) => {
                        let _ = ext::set_enabled(&ext::root(), &e.id, true);
                        if !ext::master_on() && ext::set_master(true).is_ok() {
                            format!("{} {}", trf("{} instalada", &[&e.name]), tr("Extensões ligadas (estavam desligadas)."))
                        } else {
                            trf("{} instalada", &[&e.name])
                        }
                    }
                    Err(e) => failed(e),
                }),
                ExtOp::Restart => {
                    // the service saves what plays and the next one resumes it; this UI's link
                    // reconnects on its own
                    let r = ytune_service::client::stop_for_update(&ep).and_then(|_| crate::service::cli::ensure_running(&ep, &crate::service::daemon::spawn_detached));
                    Some(match r {
                        Ok(_) => tr("Player reiniciado."),
                        Err(e) => failed(e),
                    })
                }
            };
            if let Some(line) = done {
                let _ = tx.send(Msg::Ext(ExtMsg::Done(line)));
            }
            let _ = tx.send(state());
        });
    }
}
