// Component pack: every icon, badge and animation the TUI draws, in three tiers so the same UI works
// everywhere. `Lite` uses YTune's own icon font ("YTune TUI Icons", assets/icons/build_icons.py,
// installed by `ytune-tui --install-icons`), with Unicode stand-ins where it has no icon yet; `Unicode` uses plain text-presentation
// symbols (no emoji: emoji width differs between terminals and breaks columns); `Ascii` is the last
// resort (conhost, serial, odd SSH clients). Colours are semantic roles, resolved by the theme.
#![allow(dead_code)]

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tier {
    Lite,
    Unicode,
    Ascii,
}

/// Semantic colour of a component; the theme maps it to the cover palette.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// main accent (cover colour): playing, liked, focused
    Accent,
    /// second accent: albums, playlists
    Accent2,
    /// readable normal text
    Fg,
    /// secondary text, inactive toggles
    Dim,
    /// ads and warnings
    Warn,
    /// confirmations
    Ok,
}

/// One icon in the three tiers. Every variant is exactly one terminal cell wide.
#[derive(Clone, Copy, Debug)]
pub struct Icon {
    pub lite: &'static str,
    pub uni: &'static str,
    pub ascii: &'static str,
}

impl Icon {
    pub const fn get(&self, t: Tier) -> &'static str {
        match t {
            Tier::Lite => self.lite,
            Tier::Unicode => self.uni,
            Tier::Ascii => self.ascii,
        }
    }
}

const fn i(lite: &'static str, uni: &'static str, ascii: &'static str) -> Icon {
    Icon { lite, uni, ascii }
}

// ---- transport ----
pub const PLAY: Icon = i("\u{F2000}", "▶", ">");
pub const PAUSE: Icon = i("\u{F2001}", "‖", "=");
pub const PREV: Icon = i("\u{F2002}", "⇤", "<");
pub const NEXT: Icon = i("\u{F2003}", "⇥", ">");
pub const SEEK_BACK: Icon = i("«", "«", "<");
pub const SEEK_FWD: Icon = i("»", "»", ">");
pub const STOP: Icon = i("■", "■", "#");

// ---- toggles ----
pub const SHUFFLE: Icon = i("\u{F2005}", "⤮", "x");
pub const REPEAT: Icon = i("\u{F2006}", "↻", "o");
/// repeat one: drawn as REPEAT plus a small "1" (see `repeat_label`)
pub const REPEAT_ONE: Icon = i("\u{F2007}", "↻", "o");

// ---- rating ----
pub const LIKE: Icon = i("\u{F2004}", "♥", "+");
pub const LIKE_OFF: Icon = i("♡", "♡", "+");
pub const DISLIKE: Icon = i("✗", "✗", "-");

// ---- volume ----
pub const VOL_MUTE: Icon = i("\u{F2015}", "◁", "m");
pub const VOL_LOW: Icon = i("\u{F2016}", "◀", "v");
pub const VOL_HIGH: Icon = i("\u{F2017}", "◀", "V");

// ---- item types (the "decalques") ----
pub const SONG: Icon = i("\u{F2008}", "♪", "s");
pub const VIDEO: Icon = i("\u{F200C}", "▷", "v");
pub const ALBUM: Icon = i("\u{F200A}", "◉", "a");
pub const PLAYLIST: Icon = i("\u{F200B}", "≣", "p");
pub const ARTIST: Icon = i("\u{F2009}", "●", "@");
pub const PODCAST: Icon = i("◎", "◎", "c");
pub const RADIO: Icon = i("≋", "≋", "r");

// ---- navigation ----
pub const HOME: Icon = i("⌂", "⌂", "h");
pub const SEARCH: Icon = i("\u{F2019}", "⌕", "/");
pub const LIBRARY: Icon = i("▤", "▤", "L");
pub const QUEUE: Icon = i("≡", "≡", "=");
pub const LYRICS: Icon = i("❝", "❝", "\"");
pub const SETTINGS: Icon = i("✱", "✱", "*");
pub const BACK: Icon = i("\u{F200F}", "←", "<");
pub const ACCOUNT: Icon = i("◐", "◐", "u");
pub const SIGN_IN: Icon = i("→", "→", ">");
pub const SIGN_OUT: Icon = i("←", "←", "<");

// ---- actions / states ----
pub const ADD: Icon = i("+", "+", "+");
pub const REMOVE: Icon = i("×", "×", "x");
pub const CHECK: Icon = i("✓", "✓", "v");
pub const LINK: Icon = i("⧉", "⧉", "&");
/// copy the playing song's link (now-playing button)
pub const COPY: Icon = i("\u{F201B}", "⧉", "&");
pub const CLOCK: Icon = i("◷", "◷", "t");
pub const DOT: Icon = i("•", "•", "*");
pub const CHEVRON: Icon = i("›", "›", ">");
pub const EXPAND: Icon = i("\u{F2018}", "⤢", "^");
pub const SWAP: Icon = i("\u{F201A}", "⇄", "~");

// ---- pill caps (components.rs): fill the whole cell height ----
pub const CAP_LEFT: Icon = i("\u{F200D}", "▐", "[");
pub const CAP_RIGHT: Icon = i("\u{F200E}", "▌", "]");
pub const SEP: Icon = i("\u{F2010}", "·", "|");

// ---- pill cap / keycap experiment (test builds): which cap shape the font tier draws ----
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
static CAPS_VARIANT: AtomicU8 = AtomicU8::new(0);
static KEYCAPS_SPLIT: AtomicBool = AtomicBool::new(false);

/// Picks the cap variant (env YTUNE_CAPS=0..N wins over tui.toml `caps_variant`) and the keycap
/// mode (split: 2-3 cell keycaps as one 1-cell glyph per cell; see `keycaps_split_for`). Called once at start.
pub fn init_experiments(cfg_caps: u8) {
    let caps = std::env::var("YTUNE_CAPS").ok().and_then(|v| v.trim().parse::<u8>().ok()).unwrap_or(cfg_caps);
    CAPS_VARIANT.store(caps, Ordering::Relaxed);
    let env = |k: &str| std::env::var(k).ok();
    KEYCAPS_SPLIT.store(keycaps_split_for(env("YTUNE_KEYCAPS").as_deref(), env("TERM").as_deref(), env("TERM_PROGRAM").as_deref()), Ordering::Relaxed);
}

/// Split keycaps: env YTUNE_KEYCAPS=split|whole wins; otherwise split only in foot (TERM foot /
/// foot-extra, or TERM_PROGRAM foot), which squeezes a 2-3 cell wide glyph into one cell.
pub fn keycaps_split_for(over: Option<&str>, term: Option<&str>, term_program: Option<&str>) -> bool {
    match over.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("split") => return true,
        Some("whole") => return false,
        _ => {}
    }
    let foot = |v: Option<&str>| v.is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("foot"));
    foot(term) || foot(term_program)
}

#[cfg(test)]
mod keycaps_tests {
    use super::keycaps_split_for as keycaps_split;

    #[test]
    fn split_in_foot_unless_overridden() {
        assert!(keycaps_split(None, Some("foot"), None));
        assert!(keycaps_split(None, Some("foot-extra"), None));
        assert!(keycaps_split(None, Some("xterm-256color"), Some("foot")));
        assert!(!keycaps_split(None, Some("xterm-kitty"), None));
        assert!(!keycaps_split(None, Some("xterm-256color"), Some("WezTerm")));
        assert!(!keycaps_split(None, None, None));
        assert!(!keycaps_split(Some("whole"), Some("foot"), None));
        assert!(keycaps_split(Some("split"), Some("alacritty"), None));
        assert!(keycaps_split(Some(" Split "), None, None));
        // an unknown value falls back to detection
        assert!(keycaps_split(Some("x"), Some("foot"), None));
    }
}

/// (left, right) cap of variant `v` in tier `t`; unknown variants fall back to 0 (CAP_LEFT/CAP_RIGHT).
pub fn cap_pair(v: u8, t: Tier) -> (&'static str, &'static str) {
    match t {
        Tier::Lite => super::icons_gen::CAP_VARIANTS.get(v as usize).copied().unwrap_or((CAP_LEFT.lite, CAP_RIGHT.lite)),
        _ => (CAP_LEFT.get(t), CAP_RIGHT.get(t)),
    }
}

/// The pill caps in use (the one place pills read CAP_LEFT / CAP_RIGHT).
pub fn caps(t: Tier) -> (&'static str, &'static str) {
    cap_pair(CAPS_VARIANT.load(Ordering::Relaxed), t)
}

pub fn keycaps_split() -> bool {
    KEYCAPS_SPLIT.load(Ordering::Relaxed)
}

// ---- slider pieces (progress, volume): a slim track that joins across cells ----
pub const TRACK: Icon = i("\u{F2011}", "━", "=");
pub const TRACK_LEFT: Icon = i("\u{F2012}", "━", "=");
pub const TRACK_RIGHT: Icon = i("\u{F2013}", "━", "=");
pub const KNOB: Icon = i("\u{F2014}", "●", "o");

/// Slider of `w` cells for `f` in 0..=1, as (text, lit) runs: rounded ends, lit track up to a knob,
/// unlit track after it.
pub fn slider(w: usize, f: f64, t: Tier) -> Vec<(String, bool)> {
    if w < 3 {
        return vec![(KNOB.get(t).to_string(), true)];
    }
    let k = (f.clamp(0.0, 1.0) * (w - 1) as f64).round() as usize;
    let mut cells: Vec<(&str, bool)> = (0..w)
        .map(|i| {
            if i == k {
                (KNOB.get(t), true)
            } else if i == 0 {
                (TRACK_LEFT.get(t), true)
            } else if i == w - 1 {
                (TRACK_RIGHT.get(t), false)
            } else {
                (TRACK.get(t), i < k)
            }
        })
        .collect();
    if t != Tier::Lite {
        // without the font the unlit part reads better as a thin line
        for c in cells.iter_mut().filter(|c| !c.1) {
            c.0 = if t == Tier::Ascii { "-" } else { "─" };
        }
    }
    let mut out: Vec<(String, bool)> = vec![];
    for (s, lit) in cells {
        match out.last_mut() {
            Some(l) if l.1 == lit => l.0.push_str(s),
            _ => out.push((s.to_string(), lit)),
        }
    }
    out
}

// ---- ads ----
pub const AD: Icon = i("◆", "◆", "!");
pub const SKIP: Icon = i("»", "»", ">");

/// Item kind as the InnerTube parsers name it.
pub fn kind_icon(kind: &str) -> (Icon, Role) {
    match kind {
        "song" => (SONG, Role::Accent),
        "video" => (VIDEO, Role::Accent),
        "album" | "single" | "ep" => (ALBUM, Role::Accent2),
        "playlist" | "mix" => (PLAYLIST, Role::Accent2),
        "artist" => (ARTIST, Role::Fg),
        "podcast" | "episode" => (PODCAST, Role::Dim),
        _ => (DOT, Role::Dim),
    }
}

/// Repeat toggle: icon, label suffix and role for mode 0 (off) / 1 (all) / 2 (one).
pub fn repeat_label(mode: u8) -> (Icon, &'static str, Role) {
    match mode {
        1 => (REPEAT, "", Role::Accent),
        2 => (REPEAT_ONE, "1", Role::Accent),
        _ => (REPEAT, "", Role::Dim),
    }
}

/// Volume icon for 0..=100.
pub fn volume_icon(v: u8, muted: bool) -> Icon {
    if muted || v == 0 {
        VOL_MUTE
    } else if v < 50 {
        VOL_LOW
    } else {
        VOL_HIGH
    }
}

// ---- bars ----

/// Progress bar of `w` cells for `f` in 0..=1: filled track, knob, empty track.
pub fn progress(w: usize, f: f64, t: Tier) -> (String, String, String) {
    let (fill, knob, rest) = match t {
        Tier::Ascii => ('=', 'o', '-'),
        _ => ('━', '●', '─'),
    };
    if w == 0 {
        return Default::default();
    }
    let k = ((f.clamp(0.0, 1.0) * (w - 1) as f64).round()) as usize;
    (std::iter::repeat(fill).take(k).collect(), knob.to_string(), std::iter::repeat(rest).take(w - 1 - k).collect())
}

/// Volume meter of `w` cells with eighth-block precision (Unicode) for 0..=100.
pub fn meter(w: usize, v: u8, t: Tier) -> (String, String) {
    if t == Tier::Ascii {
        let n = (v as usize * w + 50) / 100;
        return ("|".repeat(n), ".".repeat(w - n));
    }
    const EIGHTHS: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    let total = v as usize * w * 8 / 100;
    let (full, part) = (total / 8, total % 8);
    let mut on: String = "█".repeat(full);
    if part > 0 && full < w {
        on.push(EIGHTHS[part]);
    }
    let used = full + usize::from(part > 0 && full < w);
    (on, "░".repeat(w - used))
}

/// Volume as rising steps (▁▂▃▄▅▆▇█ across `w` cells): the steps up to `v` lit, the rest dimmed.
/// Returns (lit, unlit) so the caller can colour them.
pub fn steps(w: usize, v: u8, t: Tier) -> (String, String) {
    if t == Tier::Ascii {
        return meter(w, v, t);
    }
    const B: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let lit = (v as usize * w + 50) / 100;
    let step = |i: usize| B[((i + 1) * 8 / w.max(1)).saturating_sub(1).min(7)];
    ((0..lit).map(step).collect(), (lit..w).map(step).collect())
}

// ---- animations (frame index = time / period) ----

/// "Playing now" equalizer, 3 cells, period ~150 ms.
pub fn equalizer(frame: usize, t: Tier) -> &'static str {
    const U: [&str; 6] = ["▃▅▂", "▅▂▆", "▂▆▄", "▆▄▃", "▄▃▅", "▂▅▃"];
    const A: [&str; 4] = ["._:", ":._", "_:.", ".:_"];
    match t {
        Tier::Ascii => A[frame % A.len()],
        _ => U[frame % U.len()],
    }
}

/// Loading spinner, 1 cell, period ~80 ms.
pub fn spinner(frame: usize, t: Tier) -> &'static str {
    const B: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    const A: [&str; 4] = ["|", "/", "-", "\\"];
    match t {
        Tier::Ascii => A[frame % A.len()],
        _ => B[frame % B.len()],
    }
}

// ---- badges ----

/// Small label badges drawn as reverse-video chips (" E ", " AD 0:12 ", " LIVE ").
pub struct Badge {
    pub text: String,
    pub role: Role,
}

/// "Made with AI" (YouTube's label), next to the title.
pub fn ai_badge() -> Badge {
    Badge { text: "IA".into(), role: Role::Dim }
}

pub fn explicit_badge() -> Badge {
    Badge { text: "E".into(), role: Role::Dim }
}

/// Ad state: countdown until YouTube offers Skip, then the Skip chip (pressing it only clicks
/// YouTube's own button).
pub fn ad_badge(t: Tier, secs_left: Option<u32>, can_skip: bool) -> Badge {
    let text = match (can_skip, secs_left) {
        (true, _) => format!("{} {}", SKIP.get(t), ytune_core::i18n::tr("Pular")),
        (false, Some(s)) => format!("{} AD {}:{:02}", AD.get(t), s / 60, s % 60),
        (false, None) => format!("{} AD", AD.get(t)),
    };
    Badge { text, role: Role::Warn }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    const ALL: &[Icon] = &[
        PLAY, PAUSE, PREV, NEXT, SEEK_BACK, SEEK_FWD, STOP, SHUFFLE, REPEAT, REPEAT_ONE, LIKE, LIKE_OFF, DISLIKE,
        VOL_MUTE, VOL_LOW, VOL_HIGH, SONG, VIDEO, ALBUM, PLAYLIST, ARTIST, PODCAST, RADIO, HOME, SEARCH, LIBRARY,
        QUEUE, LYRICS, SETTINGS, BACK, ACCOUNT, SIGN_IN, SIGN_OUT, ADD, REMOVE, CHECK, LINK, COPY, CLOCK, DOT, CHEVRON, EXPAND, SWAP,
        AD, SKIP, CAP_LEFT, CAP_RIGHT, SEP, TRACK, TRACK_LEFT, TRACK_RIGHT, KNOB,
    ];

    #[test]
    fn cap_variants_map_to_their_codepoints() {
        use super::super::icons_gen::CAP_VARIANTS;
        assert_eq!(cap_pair(0, Tier::Lite), (CAP_LEFT.lite, CAP_RIGHT.lite));
        assert!(CAP_VARIANTS.len() >= 6);
        for v in 1..CAP_VARIANTS.len() {
            let (l, r) = cap_pair(v as u8, Tier::Lite);
            assert_eq!(l.chars().next().unwrap() as u32, 0xF2800 + 2 * v as u32, "variant {v} left");
            assert_eq!(r.chars().next().unwrap() as u32, 0xF2800 + 2 * v as u32 + 1, "variant {v} right");
            assert_eq!(l.width() + r.width(), 2);
            // other tiers ignore the experiment
            assert_eq!(cap_pair(v as u8, Tier::Unicode), (CAP_LEFT.uni, CAP_RIGHT.uni));
        }
        assert_eq!(cap_pair(200, Tier::Lite), (CAP_LEFT.lite, CAP_RIGHT.lite));
    }

    #[test]
    fn every_icon_is_one_cell() {
        for ic in ALL {
            for t in [Tier::Unicode, Tier::Ascii] {
                assert_eq!(ic.get(t).width(), 1, "{:?} {:?}", ic, t);
            }
            assert_eq!(ic.lite.chars().count(), 1, "{:?}", ic);
        }
    }

    #[test]
    fn bars_fill_exactly() {
        for w in [1, 5, 20] {
            for v in [0u8, 1, 33, 50, 99, 100] {
                let (a, b) = meter(w, v, Tier::Unicode);
                assert_eq!(a.width() + b.width(), w);
                let (a, k, b) = progress(w, v as f64 / 100.0, Tier::Unicode);
                assert_eq!(a.width() + k.width() + b.width(), w);
            }
        }
    }
}
