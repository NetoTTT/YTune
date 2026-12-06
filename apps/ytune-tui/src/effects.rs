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
    pub discord: Option<ytune_core::discord::Discord>,
    /// inside the service: no covers, browsing or setup; config writes only playback settings
    pub headless: bool,
    /// InnerTube requests fail at once (tests)
    pub offline: bool,
    pub persist: bool,
    pub fake_player: bool,
    pub journal: Option<crate::player::fake::Journal>,
    /// client mode: commands go to the service through this link
    pub remote: Option<crate::service::client::Link>,
    /// Last.fm / ListenBrainz worker: only where playback happens (service, or --standalone)
    pub scrobbler: Option<ytune_core::scrobble::Scrobbler>,
    /// this process owns the system media controls (the service, or --standalone; never the client)
    pub media_owner: bool,
    pub media: Option<ytune_media::Media>,
}

impl Runner {
    pub fn new(tx: Sender<Msg>, discord: Option<ytune_core::discord::Discord>) -> Runner {
        let agent = agent();
        Runner { api: Api::new(agent.clone()), agent, tx, player: None, discord, headless: false, offline: false, persist: true, fake_player: false, journal: None, remote: None, scrobbler: None, media_owner: false, media: None }
    }

    /// Starts the scrobble worker; its events come back as `tui-scrobble` player events.
    pub fn start_scrobbler(&mut self, on: bool) {
        let tx = self.tx.clone();
        let s = ytune_core::scrobble::Scrobbler::start(on, move |ev| {
            let _ = tx.send(Msg::Player(json!({ "ev": "tui-scrobble", "p": crate::app::scrobble::event_json(&ev) })));
        });
        let _ = self.tx.send(Msg::Player(json!({ "ev": "tui-scrobble", "p": crate::app::scrobble::status_json(&s.status()) })));
        self.scrobbler = Some(s);
    }
}

/// Opens a link in the default browser (the Last.fm authorisation page).
pub fn open_url(url: &str) {
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    if let Err(e) = r {
        ytune_core::log::log("error", json!({ "where": "open-url", "e": e.to_string() }));
    }
}

/// Requests the service never makes (browsing belongs to the client).
fn browse_only(req: &Req) -> bool {
    matches!(req, Req::Home | Req::Search { .. } | Req::Suggest { .. } | Req::Page { .. } | Req::Library { .. } | Req::ListMore { .. } | Req::Lyrics { .. } | Req::NavPlaylists)
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into()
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
        Req::Radio { song, .. } => api.next(song["videoId"].as_str(), None, None),
        Req::List { x, .. } => {
            let mut pl = x["playlistId"].as_str().map(String::from);
            let mut page_songs = Vec::new();
            if pl.is_none() {
                let id = x["browseId"].as_str().ok_or("no id")?;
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
                    return Ok(json!({ "queue": q, "cont": info["continuation"] }));
                }
            }
            if page_songs.is_empty() {
                Err("no tracks".into())
            } else {
                Ok(json!({ "queue": page_songs, "cont": null }))
            }
        }
        Req::More { vid, cont, .. } => api.next(Some(vid), None, Some(cont)),
        Req::ListMore { endpoint, token, .. } => api.more(endpoint, token),
        Req::Lyrics { vid } => match api.lyrics_id(vid)? {
            Some(id) => api.lyrics(&id),
            None => Ok(Value::Null),
        },
        Req::Rating { vid } => api.next(Some(vid), None, None),
        Req::Rate { vid, action, .. } => api.rate(vid, action).map(|_| Value::Null),
        Req::Account => api.account(),
        Req::NavPlaylists => api.page(crate::model::LIB_TABS[0].0),
        Req::PlayQuery { q, .. } => {
            let sh = api.search(q, Some("songs"))?;
            Ok(sh.iter().flat_map(|s| s["items"].as_array().cloned().unwrap_or_default()).find(|x| x["kind"] == "song").unwrap_or(Value::Null))
        }
    }
}

impl Runner {
    /// System media controls on / off; only in the process that owns them.
    pub fn media_config(&mut self, on: bool) {
        if !self.media_owner || self.remote.is_some() || on == self.media.is_some() {
            return;
        }
        if !on {
            self.media = None;
            ytune_core::log::log("media", json!({ "on": false }));
            return;
        }
        // OS commands arrive on a platform thread: into the loop as Msg::Media, like any input
        let tx = std::sync::Mutex::new(self.tx.clone());
        let cfg = ytune_media::Config { dbus_name: "ytune_tui", display_name: "YTune TUI" };
        match ytune_media::Media::start(cfg, move |c| {
            let _ = tx.lock().map(|t| t.send(Msg::Media(c)));
        }) {
            Ok(m) => {
                self.media = Some(m);
                ytune_core::log::log("media", json!({ "on": true }));
            }
            Err(e) => ytune_core::log::log("error", json!({ "where": "media", "e": e })),
        }
    }

    /// Pushes the track / play state to the system media controls when it changed.
    pub fn media_sync(&mut self, st: &crate::app::State) {
        let Some(m) = self.media.as_mut() else { return };
        match st.media_info() {
            Some(i) => {
                m.update_if_changed(&i);
            }
            None => m.clear(),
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
                Effect::Cover(_) | Effect::CoverHi(_) | Effect::Thumb(_) | Effect::CheckUpdate | Effect::Setup(_) if self.headless => {}
                Effect::Remote(v) => {
                    if let Some(l) = &self.remote {
                        l.send(v);
                    }
                }
                Effect::Fetch(req) => {
                    let (api, tx) = (self.api.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = run_req(&api, &req);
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
                        let r = ytune_core::covers::fetch(&agent, &url, crate::app::COVER_PX).map(Arc::new);
                        let _ = tx.send(Msg::Cover(url, r));
                    });
                }
                Effect::CoverHi(url) => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = ytune_core::covers::fetch(&agent, &url, crate::app::HIRES_PX).map(Arc::new);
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
                Effect::CheckUpdate => {
                    let (agent, tx) = (self.agent.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        // the TUI's own releases (tui-v*), not the desktop app's update feed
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
                        if let Err(e) = crate::config::save(&disk) {
                            ytune_core::log::log("error", json!({ "where": "config-save", "e": e }));
                        }
                    }
                }
                Effect::SaveConfig => {
                    if let Some(l) = &self.remote {
                        // the service picks up auto skip, Discord, language...
                        let _ = crate::config::save(cfg);
                        l.send(json!({ "cmd": "reload_config", "args": {} }));
                        continue;
                    }
                    if let Err(e) = crate::config::save(cfg) {
                        ytune_core::log::log("error", json!({ "where": "config-save", "e": e }));
                    }
                }
                Effect::SetCookies(c) => *self.api.cookies.lock().unwrap() = c,
                Effect::YtCfg(p) => {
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
                Effect::Presence(p) => {
                    if let Some(d) = &self.discord {
                        d.update(p);
                    }
                }
                Effect::MediaConfig(on) => self.media_config(on),
                Effect::DiscordConfig(..) if self.remote.is_some() => {}
                Effect::DiscordConfig(on, bar) => {
                    if let Some(d) = &self.discord {
                        d.config(on, ytune_core::discord::Bar::from_str(&bar));
                    }
                }
                Effect::Scrobble(op) => self.scrobble(op),
                Effect::Clear => clear = true,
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

impl Runner {
    fn scrobble(&mut self, op: crate::app::scrobble::ScrobbleFx) {
        use crate::app::scrobble::{status_json, ScrobbleFx as F};
        // client mode: the service's worker does it (State sends those as commands)
        if self.remote.is_some() {
            return;
        }
        if let F::OpenUrl(u) = &op {
            open_url(u);
            return;
        }
        let Some(s) = self.scrobbler.as_mut() else { return };
        match op {
            F::Ev(ev) => s.send(ev),
            F::Enable(on) => s.set_enabled(on),
            F::LastfmConnect => s.lastfm_connect(),
            F::LastfmDisconnect => s.lastfm_disconnect(),
            F::LbConnect(t) => s.lb_connect(t),
            F::LbDisconnect => s.lb_disconnect(),
            F::Refresh => {
                let _ = self.tx.send(Msg::Player(json!({ "ev": "tui-scrobble", "p": status_json(&s.status()) })));
            }
            F::OpenUrl(_) => {}
        }
    }
}

/// The newest published YTune TUI version: the highest `tui-v*` tag in the repo's releases feed
/// (the Atom feed, not the REST API: that one allows 60 calls an hour per IP without a login).
fn tui_latest(agent: &ureq::Agent) -> Result<Option<String>, String> {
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
