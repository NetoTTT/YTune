use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use tauri::{Emitter, Manager};

pub const DISCORD_CLIENT_ID: &str = "1513965769199980634";

// Clamp a string to Discord's 2–128 char requirement, truncating with ellipsis if needed.
fn discord_field(s: &str, fallback: &str) -> String {
    let s = s.trim();
    let s = if s.chars().count() > 128 {
        let mut t: String = s.chars().take(127).collect();
        t.push('…');
        t
    } else {
        s.to_string()
    };
    if s.chars().count() < 2 { fallback.to_string() } else { s }
}

fn progress_bar(current: f64, total: f64, style: u8) -> String {
    let (filled, empty) = match style {
        1 => ('▰', '▱'),
        2 => ('▬', '▭'),
        3 => ('●', '○'),
        4 => ('■', '□'),
        _ => ('▰', '▱'),
    };
    let pct = if total > 0.0 { (current / total).clamp(0.0, 1.0) } else { 0.0 };
    const W: usize = 15;
    let dot = ((pct * W as f64).round() as usize).min(W - 1);
    let bar: String = (0..W).map(|i| {
        if i < dot { filled } else if i == dot { '●' } else { empty }
    }).collect();
    let fmt = |s: f64| format!("{}:{:02}", s as u64 / 60, s as u64 % 60);
    format!("{} {} {}", fmt(current), bar, fmt(total))
}

// Strips 4-digit year segments (e.g. "Piano Glow • La Foule • 2024" → "Piano Glow • La Foule")
fn strip_year(s: &str) -> String {
    let parts: Vec<&str> = s.split('•')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty() && !p.chars().all(|c| c.is_ascii_digit()))
        .collect();
    parts.join(" • ")
}

// Removes view/like count segments from YTM's subtitle field (e.g. "803 mil visualizações")
fn clean_artist(raw: &str) -> String {
    const STAT_KEYWORDS: &[&str] = &["visualiza", "marca", "gostei", "views", "likes"];
    raw.lines()
        .flat_map(|line| line.split('•'))
        .map(|s| s.trim().trim_matches('"').trim())
        .filter(|s| {
            !s.is_empty()
            && !STAT_KEYWORDS.iter().any(|kw| s.to_lowercase().contains(kw))
        })
        .collect::<Vec<_>>()
        .join(" • ")
}

pub struct DiscordState(pub Mutex<Option<DiscordIpcClient>>);

// (title, song_start_ts, last_discord_update_unix, last_playing, last_thumbnail, last_liked)
pub struct DiscordTrackState(pub Mutex<(String, i64, i64, bool, String, bool)>);

pub fn start_discord_thread(handle: tauri::AppHandle) {
    std::thread::spawn(move || {
        loop {
            println!("[discord] trying to connect (client_id={})", DISCORD_CLIENT_ID);
            let mut client = DiscordIpcClient::new(DISCORD_CLIENT_ID);
            match client.connect() {
                Ok(_) => {
                    println!("[discord] connected");
                    if let Some(state) = handle.try_state::<DiscordState>() {
                        *state.0.lock().unwrap() = Some(client);
                        // Force immediate resend on reconnect so Discord shows correct state
                        if let Some(ts) = handle.try_state::<crate::DiscordTrackState>() {
                            ts.0.lock().unwrap().2 = 0;
                        }
                        loop {
                            std::thread::sleep(std::time::Duration::from_secs(5));
                            let gone = handle.try_state::<DiscordState>()
                                .map(|s| s.0.lock().unwrap().is_none())
                                .unwrap_or(true);
                            if gone {
                                println!("[discord] disconnected, will retry in 15s");
                                break;
                            }
                        }
                    }
                }
                Err(e) => println!("[discord] connect failed: {:?}, retrying in 15s", e),
            }
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    });
}

/// Last state seen from YTM, replayed to a freshly created popup (it is destroyed on hide)
pub static LAST_STATE: Mutex<Option<serde_json::Value>> = Mutex::new(None);

/// Since when YTM has been paused (or had nothing loaded); None while playing. Feeds the idle reload.
pub static PAUSED_SINCE: Mutex<Option<std::time::Instant>> = Mutex::new(None);

pub fn handle_player_state(app: &tauri::AppHandle, payload: &str) {
    let Ok(state) = serde_json::from_str::<serde_json::Value>(payload) else { return };

    let title        = state["title"].as_str().unwrap_or("").to_string();
    let artist       = clean_artist(state["artist"].as_str().unwrap_or(""));
    let playing      = state["playing"].as_bool().unwrap_or(false);
    let liked        = state["liked"].as_bool().unwrap_or(false);
    let current_time = state["currentTime"].as_f64().unwrap_or(0.0);
    let duration     = state["duration"].as_f64().unwrap_or(0.0);
    let track_url    = state["trackUrl"].as_str().unwrap_or("").to_string();
    let thumbnail    = state["thumbnail"].as_str().unwrap_or("").to_string();
    let thumbnail_discord = state["thumbnailDiscord"].as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&thumbnail)
        .to_string();

    let palette_str = match (state["paletteH"].as_array(), state["paletteS"].as_array()) {
        (Some(hs), Some(ss)) => format!("{:?}/{:?}", hs, ss),
        _ => format!("({}/{})", state["paletteH"], state["paletteS"]),
    };
    let cur_m = (current_time as u64) / 60;
    let cur_s = (current_time as u64) % 60;
    let dur_m = (duration as u64) / 60;
    let dur_s = (duration as u64) % 60;
    println!("[ytune] state: title={:?} playing={} time={}:{:02}/{}:{:02} palette={}",
        title, playing, cur_m, cur_s, dur_m, dur_s, palette_str);

    if let Ok(mut p) = PAUSED_SINCE.lock() {
        if playing { *p = None; } else if p.is_none() { *p = Some(std::time::Instant::now()); }
    }

    // Forward to tray popup
    let _ = app.emit_to("tray-popup", "player_state_changed", &state);
    if let Ok(mut last) = LAST_STATE.lock() {
        let mut light = state.clone();
        // Heavy fields are re-sent by resendFull when the popup comes back
        if let Some(o) = light.as_object_mut() { o.remove("thumbnailData"); o.remove("queue"); }
        *last = Some(light);
    }

    // Rate-limited Discord update: only when title/playing changes, or every 15s (5s with progress bar)
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let bar_style = crate::tray::discord_bar_style_get(app);
    let stale_secs: i64 = if bar_style > 0 { 5 } else { 15 };

    let should_update = if let Some(ts) = app.try_state::<DiscordTrackState>() {
        let mut t = ts.0.lock().unwrap();
        let song_changed      = t.0 != title;
        let play_changed      = t.3 != playing;
        let thumbnail_changed = t.4 != thumbnail_discord && !thumbnail_discord.is_empty();
        let liked_changed     = t.5 != liked;
        let stale             = now_unix - t.2 >= stale_secs;

        if song_changed {
            // Use now_unix as song_start to avoid stale currentTime from the previous track
            *t = (title.clone(), now_unix, now_unix, playing, thumbnail_discord.clone(), liked);
            true
        } else if play_changed || thumbnail_changed || liked_changed || stale {
            t.2 = now_unix;
            t.3 = playing;
            t.4 = thumbnail_discord.clone();
            t.5 = liked;
            true
        } else {
            false
        }
    } else {
        true
    };

    let start_ts = if let Some(ts) = app.try_state::<DiscordTrackState>() {
        ts.0.lock().unwrap().1
    } else {
        now_unix - current_time as i64
    };

    if should_update && crate::tray::discord_enabled_get(app) {
        if let Some(discord) = app.try_state::<DiscordState>() {
            let mut guard = discord.0.lock().unwrap();
            if let Some(client) = guard.as_mut() {
                let (details, state, status_line) = if bar_style > 0 && playing {
                    let artist_clean = strip_year(&artist);
                    let bar = progress_bar(current_time, duration, bar_style);
                    let sl = if liked {
                        if artist_clean.is_empty() { "❤️ Liked".to_string() }
                        else { format!("{} · ❤️ Liked", artist_clean) }
                    } else {
                        artist_clean
                    };
                    (discord_field(&title, "♪"), discord_field(&bar, "…"), sl)
                } else {
                    let sl = match (playing, liked) {
                        (false, true)  => "❤️ Liked · Paused".to_string(),
                        (false, false) => "⏸ Paused".to_string(),
                        (true,  true)  => "❤️ Liked".to_string(),
                        (true,  false) => String::new(),
                    };
                    (discord_field(&title, "♪"), discord_field(&artist, "Unknown artist"), sl)
                };

                let assets = if thumbnail_discord.starts_with("https://") {
                    println!("[discord] thumb url: {}", &thumbnail_discord[..thumbnail_discord.len().min(80)]);
                    let a = activity::Assets::new().large_image(&thumbnail_discord);
                    if status_line.is_empty() { a } else { a.large_text(&status_line) }
                } else {
                    println!("[discord] no https thumb, using fallback. thumb={:?}", &thumbnail_discord[..thumbnail_discord.len().min(30)]);
                    let a = activity::Assets::new().large_image("ytmusic");
                    if status_line.is_empty() { a } else { a.large_text(&status_line) }
                };
                let mut act = activity::Activity::new()
                    .activity_type(activity::ActivityType::Listening)
                    .status_display_type(activity::StatusDisplayType::Details)
                    .details(&details)
                    .state(&state)
                    .assets(assets);
                if playing {
                    act = act.timestamps(activity::Timestamps::new().start(start_ts));
                }

                // Build buttons (Discord allows max 2)
                let song_link_enabled = crate::tray::discord_song_link_get(app);
                let song_url = if song_link_enabled && track_url.starts_with("https://") {
                    Some(track_url.clone())
                } else {
                    None
                };
                println!("[discord] song_link_enabled={} track_url={:?} song_url={:?}",
                    song_link_enabled, &track_url[..track_url.len().min(60)], song_url.as_deref().map(|u| &u[..u.len().min(60)]));
                let mut buttons: Vec<activity::Button> = Vec::new();
                if let Some(ref url) = song_url {
                    buttons.push(activity::Button::new("Open in YouTube Music", url));
                }
                if !buttons.is_empty() {
                    act = act.buttons(buttons);
                }

                let result = client.set_activity(act);
                match result {
                    Ok(_)  => println!("[discord] set_activity ok title={:?} playing={} liked={}", title, playing, liked),
                    Err(e) => { println!("[discord] set_activity failed: {:?}", e); *guard = None; }
                }
            }
        }
    }
}
