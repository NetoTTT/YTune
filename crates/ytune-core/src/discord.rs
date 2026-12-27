// Discord Rich Presence (same client id as YTune Lite). Native "Listening" card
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
    /// Image shown in the corner of the cover when liked (a badge URL on the YTune site).
    pub badge: String,
}

/// Liked badges hosted with the site (site/badges, made by a script from real album covers): heart and
/// star in 75 gradients. 0..12 centred on hue k * 30, 12 silver (colourless covers), 13 graphite, then
/// colour pairs clustered from covers, ordered by hue.
pub const BADGE_NEUTRAL: usize = 12;
pub const BADGE_GRADIENTS: [[u32; 2]; 75] = [
    [0xe64ca6, 0xe6a64c],
    [0xe64c59, 0xd9e64c],
    [0xe68c4c, 0x8ce64c],
    [0xe6d94c, 0x4ce659],
    [0xa6e64c, 0x4ce6a6],
    [0x59e64c, 0x4cd9e6],
    [0x4ce68c, 0x4c8ce6],
    [0x4ce6d9, 0x594ce6],
    [0x4ca6e6, 0xa64ce6],
    [0x4c59e6, 0xe64cd9],
    [0x8c4ce6, 0xe64c8c],
    [0xd94ce6, 0xe6594c],
    [0xe8eaee, 0x969ca8],
    [0x6e7480, 0x242830],
    [0xf06b7d, 0x5892d8],
    [0xcf304c, 0x3934d8],
    [0xcf4630, 0x0f32f0],
    [0xfbcd60, 0x61a6da],
    [0xe0b07b, 0xb548d4],
    [0xe0ac7b, 0xbacf30],
    [0xe7a26d, 0x2c72da],
    [0xdea372, 0xf40b13],
    [0xe29b69, 0xe0507a],
    [0xdd8d6f, 0x36c1d0],
    [0xea943e, 0xde2e85],
    [0xd4873a, 0x2584da],
    [0xd88437, 0x304ad8],
    [0xd08338, 0x30cf4d],
    [0xea8615, 0x83cf30],
    [0xd17e34, 0xd42b43],
    [0xfe8201, 0xfe0106],
    [0xd97c2c, 0xed1223],
    [0xe7d85f, 0xe3553e],
    [0xd9ce5c, 0x74cf30],
    [0xe9d728, 0x60e97a],
    [0xe2ca36, 0x2538e2],
    [0xfade05, 0x12ed23],
    [0xeade15, 0xf10e6a],
    [0xf1c718, 0xec2f17],
    [0xddc729, 0x307dcf],
    [0xc5d926, 0xd28532],
    [0xd4c42b, 0xcf5730],
    [0x7feb14, 0xf1280e],
    [0x71cdea, 0x3052cf],
    [0x6bc4dc, 0xd75828],
    [0x0cf3d6, 0x1185ee],
    [0x0fc8f0, 0xdb752c],
    [0x14c5eb, 0xdc318b],
    [0x2eaed7, 0xd65136],
    [0x7baae0, 0xd8409f],
    [0x5ea8e2, 0xd09633],
    [0x2fb8ef, 0xc61be4],
    [0x22aedd, 0x30cf49],
    [0x3f90d6, 0xe42281],
    [0x2d8ed8, 0xd16e32],
    [0x308cd4, 0xd43a35],
    [0x2d80d2, 0x0c04fb],
    [0x197ae6, 0x4c30cf],
    [0x9d30cf, 0xd13a86],
    [0x8230cf, 0xcf6230],
    [0x822dd2, 0xf02d0f],
    [0x7f30cf, 0x304acf],
    [0x7031cf, 0xdf2045],
    [0xf940ed, 0x4c30cf],
    [0xf140ec, 0xfae105],
    [0xdc68c3, 0xd03651],
    [0xdf20da, 0x1a83e5],
    [0xbc3ed9, 0x472cda],
    [0xde21c7, 0x8228d7],
    [0xe25797, 0xc8ee11],
    [0xdc5b86, 0xcf6d30],
    [0xde28a2, 0x802dd2],
    [0xcf309b, 0xd24d3e],
    [0xd23481, 0x3557d2],
    [0xe11e7c, 0xd4582c],
];

/// Cover colour -> badge colour: same hue, lively saturation, mid lightness (as the generator script).
fn stylize(c: [f32; 3]) -> [f32; 3] {
    let (h, l, s) = crate::color::to_hls(c);
    crate::color::from_hls(h, l.clamp(0.5, 0.68), s.max(0.62))
}

fn unpack(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32, ((c >> 8) & 255) as f32, (c & 255) as f32]
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// "Follow the music": the gradient closest to the cover's one or two main colours.
pub fn badge_pick(two: Option<([f32; 3], Option<[f32; 3]>)>) -> usize {
    let Some((a, b)) = two else { return BADGE_NEUTRAL };
    let Some(b) = b else {
        let (h, _, _) = crate::color::to_hls(a);
        return ((h / 30.0).round() as usize) % 12;
    };
    let (a, b) = (stylize(a), stylize(b));
    (0..BADGE_GRADIENTS.len())
        .filter(|&i| i != 12 && i != 13)
        .min_by(|&i, &j| {
            let d = |k: usize| {
                let (e0, e1) = (unpack(BADGE_GRADIENTS[k][0]), unpack(BADGE_GRADIENTS[k][1]));
                (dist(a, e0) + dist(b, e1)).min(dist(a, e1) + dist(b, e0))
            };
            d(i).partial_cmp(&d(j)).unwrap()
        })
        .unwrap_or(BADGE_NEUTRAL)
}

pub const BADGE_STYLES: [&str; 2] = ["heart", "star"];

pub fn badge_url(style: usize, hue: usize) -> String {
    format!("https://netottt.github.io/YTune/badges/{}-{}.png", BADGE_STYLES[style.min(1)], hue % BADGE_GRADIENTS.len())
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
    // no cover: the YTune logo from the site (the app has no art asset for it)
    let thumb = if p.thumb.starts_with("https://") { p.thumb.as_str() } else { "https://netottt.github.io/YTune/art/discord-icon.png" };
    let mut assets = activity::Assets::new().large_image(thumb);
    if !p.playing {
        assets = assets.large_text("\u{23f8} Pausado");
    }
    if p.liked {
        assets = assets.small_image(if p.badge.is_empty() { "liked" } else { p.badge.as_str() }).small_text(crate::i18n::tr("Curtida"));
    }
    let details = field(&p.title, "\u{266a}");
    let state = field(&p.artist, &crate::i18n::tr("Artista desconhecido"));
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
    let open = crate::i18n::tr("Abrir no YouTube Music");
    if valid_id(&p.video_id) {
        act = act.buttons(vec![activity::Button::new(&open, &url)]);
    }
    client.set_activity(act).map_err(|e| format!("{e:?}"))
}

/// Diagnostic: connects, sends `p`, keeps it `hold` long, clears; every step reported through `say`
/// (for the apps' `--discord-test`; does not touch the worker).
pub fn probe(p: &Presence, bar: Bar, hold: Duration, say: &mut dyn FnMut(String)) -> bool {
    say(format!("client id {DISCORD_CLIENT_ID}"));
    #[cfg(windows)]
    {
        let found: Vec<String> = (0..10).map(|i| format!(r"\\.\pipe\discord-ipc-{i}")).filter(|p| std::path::Path::new(p).exists()).collect();
        say(format!("IPC pipes present: {found:?}"));
    }
    let mut c = DiscordIpcClient::new(DISCORD_CLIENT_ID);
    match c.connect() {
        Ok(()) => say("connect + handshake: ok".into()),
        Err(e) => {
            say(format!("connect failed: {e:?} (is the Discord desktop app running, same user, not as admin?)"));
            return false;
        }
    }
    say(format!("activity: details={:?} state={:?} large_image={:?} playing={} liked={} badge={:?} start={} d={} bar={}", p.title, p.artist, p.thumb, p.playing, p.liked, p.badge, p.start, p.d, bar.as_str()));
    let ok = match send(&mut c, p, bar) {
        Ok(()) => {
            say("set_activity: ok (look at your Discord profile now)".into());
            true
        }
        Err(e) => {
            say(format!("set_activity failed: {e}"));
            false
        }
    };
    std::thread::sleep(hold);
    match c.clear_activity() {
        Ok(()) => say("clear_activity: ok".into()),
        Err(e) => say(format!("clear_activity failed: {e:?}")),
    }
    let _ = c.close();
    ok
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
            let mut last_send = Instant::now() - Duration::from_secs(60);
            const GAP: Duration = Duration::from_millis(4500);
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
                let mut wait = Duration::from_secs(5);
                if let (Some(c), Some(p)) = (client.as_mut(), last.as_ref()) {
                    let due = sent.as_ref() != Some(&(p.clone(), bar));
                    if due && last_send.elapsed() < GAP {
                        wait = GAP - last_send.elapsed();
                    } else if due {
                        last_send = Instant::now();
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
                match rx.recv_timeout(wait) {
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
