// tui.toml: theme, covers, language, ad notice, key overrides. Created with commented defaults.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// "cover" (follow the cover art) or "fixed"
    pub theme: String,
    /// dark | light | mono
    pub preset: String,
    /// Optional custom colours for theme = "fixed" ("#rrggbb"): accent, fg, dim, bg.
    pub colors: BTreeMap<String, String>,
    /// "terminal" keeps the terminal's own background
    pub background: String,
    /// auto | halfblocks | off
    pub covers: String,
    /// auto | pt | en | es | de | fr | it
    pub language: String,
    /// auto | lite | unicode | ascii (auto = unicode for now)
    pub icons: String,
    /// Opt-in, like the desktop app: presses YouTube's own Skip button once YouTube offers it.
    pub auto_skip_ads: bool,
    pub discord_presence: bool,
    /// System media controls: media keys and the OS media panel (SMTC on Windows, MPRIS on Linux).
    pub media_controls: bool,
    /// Discord time bar: full (progress) | elapsed | none
    pub discord_bar: String,
    /// Prefer the music (audio) version over the music video when YouTube has both.
    pub prefer_video: bool,
    /// Show the ad chip (countdown / Pular) in the progress line.
    pub ad_notice: bool,
    /// Discord liked badge, as the desktop app: [style (0 heart, 1 star), colour (0 = follow the
    /// music, n = discord::BADGE_GRADIENTS[n - 1])].
    pub discord_badge: [usize; 2],
    /// Scrobbling to ListenBrainz (the login lives in the shared data folder, not here).
    pub scrobble: bool,
    /// Listen together (v5): the room sees which of its listed songs this account liked.
    pub room_likes: bool,
    /// The queue / radio skips tracks YouTube labels "made with AI" (done by the service).
    pub skip_ai: bool,
    /// Alpha: the service checks each track for YouTube's "made with AI" label (badge + `skip_ai`).
    pub ai_scan: bool,
    /// Lyrics from other sources (LRCLIB) when YouTube Music has none.
    pub lyrics_fallback: bool,
    /// Tagged local songs go to Discord, ListenBrainz and the bot history (done by the service).
    pub local_share: bool,
    /// Local songs without a cover get one from MusicBrainz / the Cover Art Archive (tags only).
    pub local_art: bool,
    /// Background service: minutes with nothing playing before it drops the hidden web player to
    /// free memory (the next play brings it back on the same track and position); 0 = never.
    pub idle_minutes: u32,
    /// 0..100
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: u8,
    pub sidebar: bool,
    /// Folders with the user's own music (Library > Local), picked in the app.
    pub local_dirs: Vec<String>,
    /// Older files: one folder. Read only, moved into `local_dirs` by `parse`.
    #[serde(skip_serializing)]
    pub local_dir: String,
    /// Home song shelves as carousels of song cards: "first" (the first song shelf), "grid_all"
    /// (every song shelf) or "off" (two-line rows)
    pub song_shelves: String,
    /// icons = "auto" where the font cannot be checked: the answer to "do you see a rounded ▶?"
    /// ("yes" / "no", empty: not asked yet)
    pub icons_check: String,
    /// Windows: the "install the ytune / yt commands?" question was answered (asked once)
    pub cmd_asked: bool,
    /// Windows: "replace the installed copy with this one?" answered no, for this version
    pub replace_declined: String,
    /// "O que há de novo": the last version whose news was offered (empty: fresh install)
    pub news_seen: String,
    /// Pill cap shape (icons_gen::CAP_VARIANTS): 5 = flatter round end, no seam/step in kitty, Alacritty, VTE, foot and Windows Terminal. Env YTUNE_CAPS overrides. Not in the UI.
    pub caps_variant: u8,
    /// not saved: tui.toml already existed when this run started (the app was used before)
    pub existed: bool,
    pub keys: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: "cover".into(),
            preset: "mono".into(),
            colors: BTreeMap::new(),
            background: "theme".into(),
            covers: "auto".into(),
            language: "auto".into(),
            icons: "auto".into(),
            auto_skip_ads: true,
            discord_presence: true,
            media_controls: true,
            discord_bar: "full".into(),
            prefer_video: false,
            ad_notice: false,
            discord_badge: [0, 0],
            scrobble: false,
            room_likes: true,
            skip_ai: false,
            ai_scan: false,
            lyrics_fallback: true,
            local_share: true,
            local_art: true,
            idle_minutes: ytune_service::policy::DEFAULT_IDLE_MINUTES,
            volume: 80,
            shuffle: false,
            repeat: 0,
            sidebar: true,
            local_dirs: vec![],
            local_dir: String::new(),
            song_shelves: "first".into(),
            icons_check: String::new(),
            cmd_asked: false,
            replace_declined: String::new(),
            news_seen: String::new(),
            caps_variant: 5,
            existed: false,
            keys: BTreeMap::new(),
        }
    }
}

const TEMPLATE: &str = r##"# YTune terminal edition settings. Delete this file to get the defaults back.
theme = "cover"          # "cover" follows the cover art; "fixed" uses `preset` / [colors]
preset = "mono"          # the Mono theme (with theme = "fixed"); covers fall back to it
background = "theme"     # "terminal" keeps your terminal background (transparency)
covers = "auto"          # auto | halfblocks | off
language = "auto"        # auto | pt | en | es | de | fr | it
icons = "auto"           # auto | lite | unicode | ascii. lite = YTune TUI Icons font (ytune-tui --install-icons).
                         # auto picks lite when the font is installed and the terminal uses it (Windows:
                         # only inside the "YTune" Windows Terminal profile; Linux: font installed), else unicode
auto_skip_ads = true     # presses YouTube's own Skip button once YouTube offers it (never blocks ads)
discord_presence = true  # the song on your Discord profile (Discord desktop app)
media_controls = true  # media keys and the system media panel (Windows) / MPRIS (Linux)
discord_bar = "full"     # full | elapsed | none
prefer_video = false     # play the music video instead of the song when both exist
ad_notice = false        # show the ad chip instead of skipping (auto_skip_ads and ad_notice exclude each other)
discord_badge = [0, 0]   # Discord liked badge: [0 heart | 1 star, 0 = colour of the music | 1..75 a gradient]
scrobble = false         # send what you listen to ListenBrainz (connect it in Settings)
room_likes = true        # listen together: the room sees which of its listed songs you liked
skip_ai = false          # skip tracks YouTube labels "made with AI" when the queue or radio reaches them (needs ai_scan)
ai_scan = false          # alpha: check each track for YouTube's "made with AI" label (~350 KB per track; may be wrong)
lyrics_fallback = true   # lyrics from LRCLIB (lrclib.net) when YouTube Music has none
local_share = true       # tagged local songs go to Discord, ListenBrainz and the bot history (title, artist, album only)
local_art = true         # covers for local songs without one from MusicBrainz / Cover Art Archive (sends artist, album, title)
idle_minutes = 10        # background service: free the hidden player after this many idle minutes (0 = never)
volume = 80
shuffle = false
repeat = 0               # 0 off, 1 all, 2 one
sidebar = true
local_dirs = []          # your own music folders (Library > Local, "Configurar pastas"), e.g. ["~/Music"]
song_shelves = "first"   # Home song shelves as song cards: "first" | "grid_all" | "off" (rows)

[colors]                 # used with theme = "fixed"
# accent = "#c9674a"
# fg = "#f3ead4"
# dim = "#b9b39f"
# bg = "#1b2621"

[keys]                   # key = "action" | "command:<palette command>" | "none"
# "ctrl+n" = "next"
# "x" = "command:vol 50"
# "q" = "none"
"##;

pub fn path() -> PathBuf {
    if let Ok(p) = std::env::var("YTUNE_TUI_CONFIG") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    let base = dirs::config_dir().map(|d| d.join(ytune_core::paths::APP_ID));
    #[cfg(not(windows))]
    let base = dirs::config_dir().map(|d| d.join("ytune"));
    base.unwrap_or_else(|| PathBuf::from(".")).join("tui.toml")
}

pub fn parse(s: &str) -> Result<Config, String> {
    let mut c: Config = toml::from_str(s).map_err(|e| e.to_string())?;
    // skipping ads and the ad notice exclude each other (older files may have both on): skip wins
    if c.auto_skip_ads && c.ad_notice {
        c.ad_notice = false;
    }
    // the Dark / Light presets were removed: files that chose them load as the cover theme (custom
    // [colors] keep "fixed" over the Mono palette)
    if c.preset != "mono" {
        if c.theme == "fixed" && c.colors.is_empty() {
            c.theme = "cover".into();
        }
        c.preset = "mono".into();
    }
    // older files had one `local_dir`: it becomes the first of `local_dirs` (written back as that)
    let old = std::mem::take(&mut c.local_dir);
    let old = old.trim();
    if !old.is_empty() && !c.local_dirs.iter().any(|d| d == old) {
        c.local_dirs.insert(0, old.to_string());
    }
    Ok(c)
}

/// Loads (creating the commented template on first run). A broken file gives the defaults plus the
/// error text for a toast.
pub fn load() -> (Config, Option<String>) {
    let p = path();
    match std::fs::read_to_string(&p) {
        Ok(s) => match parse(&s) {
            Ok(c) => (Config { existed: true, ..c }, None),
            Err(e) => (Config { existed: true, ..Config::default() }, Some(format!("tui.toml: {}", e.lines().next().unwrap_or("")))),
        },
        Err(_) => {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(&p, TEMPLATE);
            (Config::default(), None)
        }
    }
}

/// Writes the values the app changes at runtime (volume, shuffle, repeat, theme...), keeping the
/// rest of the file (comments included) where possible: only top-level `key = value` lines are
/// replaced or appended.
pub fn save(c: &Config) -> Result<(), String> {
    let p = path();
    let old = std::fs::read_to_string(&p).unwrap_or_else(|_| TEMPLATE.to_string());
    let out = merge(&old, c)?;
    std::fs::write(&p, out).map_err(|e| e.to_string())
}

/// `old` (a tui.toml) with the app's values written in.
pub fn merge(old: &str, c: &Config) -> Result<String, String> {
    let vals: Vec<(&str, String)> = vec![
        ("theme", format!("{:?}", c.theme)),
        ("preset", format!("{:?}", c.preset)),
        ("covers", format!("{:?}", c.covers)),
        ("language", format!("{:?}", c.language)),
        ("volume", c.volume.to_string()),
        ("idle_minutes", c.idle_minutes.to_string()),
        ("shuffle", c.shuffle.to_string()),
        ("repeat", c.repeat.to_string()),
        ("sidebar", c.sidebar.to_string()),
        ("icons_check", format!("{:?}", c.icons_check)),
        ("cmd_asked", c.cmd_asked.to_string()),
        ("replace_declined", format!("{:?}", c.replace_declined)),
        ("news_seen", format!("{:?}", c.news_seen)),
        // everything Configurações changes
        ("background", format!("{:?}", c.background)),
        ("icons", format!("{:?}", c.icons)),
        ("auto_skip_ads", c.auto_skip_ads.to_string()),
        ("ad_notice", c.ad_notice.to_string()),
        ("prefer_video", c.prefer_video.to_string()),
        ("discord_presence", c.discord_presence.to_string()),
        ("media_controls", c.media_controls.to_string()),
        ("room_likes", c.room_likes.to_string()),
        ("skip_ai", c.skip_ai.to_string()),
        ("ai_scan", c.ai_scan.to_string()),
        ("local_share", c.local_share.to_string()),
        ("local_art", c.local_art.to_string()),
        ("discord_bar", format!("{:?}", c.discord_bar)),
        ("discord_badge", format!("[{}, {}]", c.discord_badge[0], c.discord_badge[1])),
        ("local_dirs", toml::Value::Array(c.local_dirs.iter().map(|d| toml::Value::String(d.clone())).collect()).to_string()),
    ];
    let key_of = |l: &str| l.split('=').next().map(|x| x.trim().to_string()).unwrap_or_default();
    let mut lines: Vec<String> = old.lines().map(String::from).collect();
    let mut first_table = lines.iter().position(|l| l.trim_start().starts_with('[')).unwrap_or(lines.len());
    // the old single folder is now in `local_dirs`
    let mut i = 0;
    while i < first_table {
        if key_of(&lines[i]) == "local_dir" && !lines[i].trim_start().starts_with('#') {
            lines.remove(i);
            first_table -= 1;
        } else {
            i += 1;
        }
    }
    for (k, v) in vals {
        let found = lines[..first_table].iter().position(|l| l.split('=').next().map(|x| x.trim() == k).unwrap_or(false) && !l.trim_start().starts_with('#'));
        match found {
            Some(i) => {
                let comment = lines[i].find(" #").map(|p| lines[i][p..].to_string()).unwrap_or_default();
                lines[i] = format!("{k} = {v}{}", if comment.is_empty() { String::new() } else { format!("    {}", comment.trim_start()) });
            }
            None => lines.insert(first_table.min(lines.len()), format!("{k} = {v}")),
        }
    }
    let out = lines.join("\n") + "\n";
    parse(&out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_the_file() {
        let c = Config {
            icons: "lite".into(),
            background: "terminal".into(),
            auto_skip_ads: false,
            ad_notice: true,
            prefer_video: true,
            discord_presence: false,
            media_controls: false,
            room_likes: false,
            skip_ai: true,
            ai_scan: true,
            local_share: false,
            local_art: false,
            discord_bar: "elapsed".into(),
            discord_badge: [1, 7],
            volume: 33,
            ..Config::default()
        };
        let back = parse(&merge(TEMPLATE, &c).unwrap()).unwrap();
        assert_eq!(back, c);
        // both ad options on (an older file): skipping wins
        let both = parse("auto_skip_ads = true\nad_notice = true\n").unwrap();
        assert!(both.auto_skip_ads && !both.ad_notice);
    }

    #[test]
    fn local_dir_moves_into_local_dirs() {
        // an older file: its folder is kept, and written back as the new key only
        let old = "volume = 50\nlocal_dir = \"~/Music\"   # mine\n[keys]\n";
        let c = parse(old).unwrap();
        assert_eq!((c.local_dirs.clone(), c.local_dir.as_str()), (vec!["~/Music".to_string()], ""));
        let out = merge(old, &c).unwrap();
        assert!(!out.contains("local_dir ") && !out.contains("local_dir="), "{out}");
        assert_eq!(parse(&out).unwrap().local_dirs, ["~/Music"]);
        // both keys: no duplicate; a blank old key adds nothing
        assert_eq!(parse("local_dir = \"/a\"\nlocal_dirs = [\"/b\", \"/a\"]\n").unwrap().local_dirs, ["/b", "/a"]);
        assert_eq!(parse("local_dir = \"/a\"\nlocal_dirs = [\"/b\"]\n").unwrap().local_dirs, ["/a", "/b"]);
        assert!(parse("local_dir = \" \"\n").unwrap().local_dirs.is_empty());
        // Windows paths and other characters survive the file
        let c = Config { local_dirs: vec![r"C:\Users\Zoë\Música".into(), "/mnt/\"q\"".into()], ..Config::default() };
        assert_eq!(parse(&merge(TEMPLATE, &c).unwrap()).unwrap().local_dirs, c.local_dirs);
    }

    #[test]
    fn template_parses_to_defaults() {
        assert_eq!(parse(TEMPLATE).unwrap(), Config::default());
    }

    #[test]
    fn keys_table() {
        let c = parse("[keys]\n\"ctrl+n\" = \"next\"\n\"x\" = \"command:vol 50\"\n").unwrap();
        assert_eq!(c.keys["x"], "command:vol 50");
        assert_eq!(c.theme, "cover");
    }
}
