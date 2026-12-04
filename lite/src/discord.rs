// Discord Rich Presence, ported from YTune Lite's discord.rs (same client id). Native "Listening" card
// with the cover, start/end timestamps and a "liked" badge. A worker thread owns the IPC connection,
// reconnects every 15 s while enabled and replays the last presence after a reconnect.
use crate::log::log;
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use serde_json::json;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DISCORD_CLIENT_ID: &str = "1513965769199980634";

/// Time bar shown on the card.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bar {
    /// start + end: Discord draws the progress bar.
    Full,
    /// start only: "elapsed" counter.
    Elapsed,
    None,
}

impl Bar {
    pub fn from_str(s: &str) -> Bar {
        match s {
            "elapsed" => Bar::Elapsed,
            "none" => Bar::None,
            _ => Bar::Full,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Bar::Full => "full",
            Bar::Elapsed => "elapsed",
            Bar::None => "none",
        }
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Presence {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub thumb: String,
    pub playing: bool,
    /// Wall-clock second the track started (now - position); only meaningful while playing.
    pub start: i64,
    pub d: f64,
    pub liked: bool,
}

enum Msg {
    Update(Presence),
    Config { on: bool, bar: Bar },
}

pub struct Discord {
    tx: Sender<Msg>,
}

pub fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

/// Clamps to Discord's 2..=128 chars.
fn field(s: &str, fallback: &str) -> String {
    let s = s.trim();
    let s = if s.chars().count() > 128 {
        let mut t: String = s.chars().take(127).collect();
        t.push('\u{2026}');
        t
    } else {
        s.to_string()
    };
    if s.chars().count() < 2 { fallback.to_string() } else { s }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn send(client: &mut DiscordIpcClient, p: &Presence, bar: Bar) -> Result<(), String> {
    if p.title.is_empty() {
        return client.clear_activity().map_err(|e| format!("{e:?}"));
    }
    let thumb = if p.thumb.starts_with("https://") { p.thumb.as_str() } else { "ytmusic" };
    let mut assets = activity::Assets::new().large_image(thumb);
    if !p.playing {
        assets = assets.large_text("\u{23f8} Pausado");
    }
    // "liked" is an Art Asset of the YTune app in the Discord Developer Portal.
    if p.liked {
        assets = assets.small_image("liked").small_text("Curtida");
    }
    let details = field(&p.title, "\u{266a}");
    let state = field(&p.artist, "Artista desconhecido");
    let url = format!("https://music.youtube.com/watch?v={}", p.video_id);
    let mut act = activity::Activity::new()
        .activity_type(activity::ActivityType::Listening)
        .status_display_type(activity::StatusDisplayType::Details)
        .details(&details)
        .state(&state)
        .assets(assets);
    if p.playing && bar != Bar::None {
        let mut ts = activity::Timestamps::new().start(p.start);
        if bar == Bar::Full && p.d > 0.0 {
            ts = ts.end(p.start + p.d as i64);
        }
        act = act.timestamps(ts);
    }
    if valid_id(&p.video_id) {
        act = act.buttons(vec![activity::Button::new("Abrir no YouTube Music", &url)]);
    }
    client.set_activity(act).map_err(|e| format!("{e:?}"))
}

impl Discord {
    pub fn start(on: bool, bar: Bar) -> Discord {
        let (tx, rx) = channel::<Msg>();
        std::thread::spawn(move || {
            let (mut on, mut bar) = (on, bar);
            let mut client: Option<DiscordIpcClient> = None;
            let mut last: Option<Presence> = None;
            let mut sent: Option<(Presence, Bar)> = None;
            let mut next_try = Instant::now();
            loop {
                if on && client.is_none() && Instant::now() >= next_try {
                    let mut c = DiscordIpcClient::new(DISCORD_CLIENT_ID);
                    match c.connect() {
                        Ok(()) => {
                            log("discord", json!({ "connected": true }));
                            client = Some(c);
                            sent = None;
                        }
                        Err(e) => {
                            log("discord", json!({ "connected": false, "e": format!("{e:?}") }));
                            next_try = Instant::now() + Duration::from_secs(15);
                        }
                    }
                }
                if !on {
                    if let Some(mut c) = client.take() {
                        let _ = c.clear_activity();
                        let _ = c.close();
                        log("discord", json!({ "cleared": true }));
                    }
                    sent = None;
                }
                if let (Some(c), Some(p)) = (client.as_mut(), last.as_ref()) {
                    if sent.as_ref() != Some(&(p.clone(), bar)) {
                        match send(c, p, bar) {
                            Ok(()) => {
                                log("discord", json!({ "set": p.title, "playing": p.playing, "liked": p.liked, "bar": bar.as_str(), "start": p.start, "d": p.d }));
                                sent = Some((p.clone(), bar));
                            }
                            Err(e) => {
                                log("discord", json!({ "set_failed": e }));
                                let _ = c.close();
                                client = None;
                                next_try = Instant::now() + Duration::from_secs(15);
                            }
                        }
                    }
                }
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(Msg::Update(p)) => last = Some(p),
                    Ok(Msg::Config { on: o, bar: b }) => {
                        on = o;
                        bar = b;
                        next_try = Instant::now();
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        if let Some(mut c) = client.take() {
                            let _ = c.clear_activity();
                            let _ = c.close();
                        }
                        return;
                    }
                }
            }
        });
        Discord { tx }
    }

    pub fn update(&self, p: Presence) {
        let _ = self.tx.send(Msg::Update(p));
    }

    pub fn config(&self, on: bool, bar: Bar) {
        let _ = self.tx.send(Msg::Config { on, bar });
    }
}
