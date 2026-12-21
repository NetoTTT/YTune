// Component library: small pieces built from glyphs (glyphs.rs) and theme colours, returned as spans
// plus their width so callers can place them in titles and record click areas. With the YTune icon
// font, pills get real rounded ends (CAP_LEFT/CAP_RIGHT fill the whole cell); Unicode falls back to
// half blocks, ASCII to padding.
#![allow(dead_code)] // examples/components.rs includes this file without using every piece
use super::glyphs::{self, Tier};
use super::theme::Theme;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub struct Piece {
    pub spans: Vec<Span<'static>>,
    pub width: u16,
}

impl Piece {
    fn new() -> Piece {
        Piece { spans: vec![], width: 0 }
    }

    fn push(&mut self, s: impl Into<String>, style: Style) {
        let s = s.into();
        self.width += s.width() as u16;
        self.spans.push(Span::styled(s, style));
    }

    fn append(&mut self, p: Piece) {
        self.width += p.width;
        self.spans.extend(p.spans);
    }
}

/// `label` on a `fill` background with rounded ends, drawn over `base` (the panel/border background).
pub fn pill(label: &str, fg: Color, fill: Color, base: Color, t: Tier, bold: bool) -> Piece {
    let mut p = Piece::new();
    let cap = Style::default().fg(fill).bg(base);
    let mut body = Style::default().fg(fg).bg(fill);
    if bold {
        body = body.add_modifier(Modifier::BOLD);
    }
    // no fill (an unselected option over the terminal's own background): plain padding, no caps
    // (a cap in Reset would be drawn in the terminal's default foreground)
    let (l, r) = if fill == Color::Reset { (" ", " ") } else { glyphs::caps(t) };
    p.push(l, if t == Tier::Ascii || fill == Color::Reset { body } else { cap });
    p.push(label.to_string(), body);
    p.push(r, if t == Tier::Ascii || fill == Color::Reset { body } else { cap });
    p
}

/// Tab strip: the active tab is a filled pill (accent when the strip has focus), the others plain
/// dimmed labels of the same width, so tabs do not shift when switching. Returns the piece and each
/// tab's (offset, width) inside it for click areas.
pub fn tabs(names: &[String], active: usize, focused: bool, th: &Theme, t: Tier) -> (Piece, Vec<(u16, u16)>) {
    let mut p = Piece::new();
    let mut areas = vec![];
    for (i, n) in names.iter().enumerate() {
        if i > 0 {
            p.push(" ", Style::default().bg(th.bg));
        }
        let start = p.width;
        if i == active {
            let fill = if focused { th.accent } else { th.fg };
            p.append(pill(n, th.on(fill), fill, th.bg, t, true));
        } else {
            p.push(format!(" {n} "), Style::default().fg(th.dim).bg(th.bg));
        }
        areas.push((start, p.width - start));
    }
    (p, areas)
}

/// Button: `label` on a filled pill (`fill`: the accent for the main action, the panel colour for
/// the others), then its key as a dim keycap, like the back button.
pub fn button(label: &str, keys: &str, fill: Color, th: &Theme, t: Tier) -> Piece {
    let mut p = pill(label, th.on(fill), fill, th.bg, t, fill == th.accent);
    if !keys.is_empty() {
        p.push(" ", Style::default());
        p.append(key(keys, th.dim, t));
    }
    p
}

/// Back button: a quiet pill with the back arrow and where it goes, then its key as a dim keycap.
pub fn back_button(label: &str, keys: &str, th: &Theme, t: Tier) -> Piece {
    let mut p = pill(&format!("{} {label}", glyphs::BACK.get(t)), th.on(th.panel), th.panel, th.bg, t, false);
    if !keys.is_empty() {
        p.push(" ", Style::default());
        p.append(key(keys, th.dim, t));
    }
    p
}

/// Small status chip ("synced", "AD 0:12", "E"): a pill in a role colour.
pub fn chip(text: &str, fg: Color, fill: Color, th: &Theme, t: Tier) -> Piece {
    pill(text, fg, fill, th.bg, t, false)
}

/// Text in the desktop app's "YTune Brush" letters (from the icon font); characters the font lacks
/// stay as they are. Only with the font (Lite tier). One letter per cell, so widths do not change.
pub fn brush(text: &str, t: Tier) -> String {
    if t != Tier::Lite {
        return text.to_string();
    }
    text.chars()
        .map(|c| if super::icons_gen::BRUSH_CHARS.contains(c) { char::from_u32(super::icons_gen::BRUSH_BASE + c as u32).unwrap_or(c) } else { c })
        .collect()
}

/// The terminal draws a glyph wider than its cell into the next cells. Kitty scales / clips
/// fallback-font glyphs to their cell, which breaks the big two-row letters.
pub fn glyph_spill_ok() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        if cfg!(test) {
            return true;
        }
        let kitty = std::env::var_os("KITTY_WINDOW_ID").is_some() || std::env::var("TERM").map(|t| t == "xterm-kitty").unwrap_or(false);
        !kitty
    })
}

/// Big two-row section title in the YTune Brush letters (Lite tier only): each letter is 2 cells
/// (the glyph + a blank it spills into), top half on the first row, bottom half on the second, same
/// columns; a space is 2 blank cells. Characters the font lacks stay on the top row. Width = 2*chars.
pub fn big_title(text: &str, color: Color, t: Tier) -> Option<(Piece, Piece)> {
    if t != Tier::Lite || !glyph_spill_ok() {
        return None;
    }
    use super::icons_gen::{BIG_BOTTOM, BIG_TOP, BRUSH_CHARS};
    // a wide (CJK) character has no brush glyph and would turn into "?": the normal title instead
    if text.chars().any(|c| !BRUSH_CHARS.contains(c) && c.width().unwrap_or(1) != 1) {
        return None;
    }
    let (mut top, mut bot) = (String::new(), String::new());
    for c in text.chars() {
        if BRUSH_CHARS.contains(c) {
            top.push(char::from_u32(BIG_TOP + c as u32).unwrap_or(c));
            bot.push(char::from_u32(BIG_BOTTOM + c as u32).unwrap_or(' '));
        } else if c.width().unwrap_or(1) == 1 {
            top.push(c);
            bot.push(' ');
        } else {
            top.push('?');
            bot.push(' ');
        }
        top.push(' ');
        bot.push(' ');
    }
    let st = Style::default().fg(color).add_modifier(Modifier::BOLD);
    let (mut a, mut b) = (Piece::new(), Piece::new());
    a.push(top, st);
    b.push(bot, st);
    Some((a, b))
}

/// Panel title: a bold label, accent when the panel has focus.
pub fn title(text: &str, focused: bool, th: &Theme) -> Piece {
    let mut p = Piece::new();
    let st = Style::default().fg(if focused { th.accent } else { th.fg }).add_modifier(Modifier::BOLD);
    p.push(format!(" {text} "), st);
    p
}

/// Slider (progress or volume) in the YTune style: lit part in `color`, the rest in the panel tone.
pub fn slider(w: u16, f: f64, color: Color, th: &Theme, t: Tier) -> Piece {
    let mut p = Piece::new();
    for (s, lit) in glyphs::slider(w as usize, f, t) {
        p.push(s, Style::default().fg(if lit { color } else { th.panel }));
    }
    p
}

/// Volume: speaker icon for the level, a short slider and the percentage.
pub fn volume(w: u16, v: u8, muted: bool, th: &Theme, t: Tier) -> Piece {
    let mut p = Piece::new();
    p.push(format!("{}  ", glyphs::volume_icon(v, muted).get(t)), Style::default().fg(th.fg));
    p.append(slider(w, v as f64 / 100.0, if muted { th.dim } else { th.accent }, th, t));
    p.push(format!(" {v:>3}%"), Style::default().fg(th.dim));
    p
}

/// `volume` with the percentage being typed: the 3-cell field inverted and underlined, the digits
/// and a "_" cursor while there is room for another one.
pub fn volume_editing(w: u16, v: u8, muted: bool, text: &str, th: &Theme, t: Tier) -> Piece {
    let mut p = Piece::new();
    p.push(format!("{}  ", glyphs::volume_icon(v, muted).get(t)), Style::default().fg(th.fg));
    p.append(slider(w, v as f64 / 100.0, if muted { th.dim } else { th.accent }, th, t));
    p.push(" ", Style::default());
    let field = if text.len() < 3 { format!("{text}_") } else { text.to_string() };
    p.push(format!("{field:<3}"), Style::default().fg(th.on(th.accent)).bg(th.accent).add_modifier(Modifier::BOLD | Modifier::UNDERLINED));
    p.push("%", Style::default().fg(th.accent));
    p
}

/// An item's title in a list row: its kind icon (note, screen, record, list, person) in the kind's
/// colour, 2 spaces (font icons spill into the next cell), the title.
pub fn item(kind: &str, title: &str, th: &Theme, t: Tier) -> Piece {
    item_on(kind, title, th.bg, th, t)
}

/// `item` drawn over a row background `base` (the selection highlight), so pill ends blend into it.
pub fn item_on(kind: &str, title: &str, base: Color, th: &Theme, t: Tier) -> Piece {
    let (ic, _) = glyphs::kind_icon(kind);
    let icon = ic.get(t);
    // pills are kept for tabs, chips and buttons; a list row is the kind icon + the title
    let _ = base;
    // icons are neutral (accent is for the selection and the playing item only)
    let fg = th.dim;
    let mut p = Piece::new();
    p.push(format!(" {icon}  "), Style::default().fg(fg));
    p.push(title.to_string(), Style::default().fg(th.fg));
    p
}

/// Colour `k` (0..=1) of the way from `a` to `b`; non-RGB colours do not mix (a at the start, b after).
pub fn mix(a: Color, b: Color, k: f32) -> Color {
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k.clamp(0.0, 1.0)).round() as u8;
            Color::Rgb(m(r1, r2), m(g1, g2), m(b1, b2))
        }
        _ if k < 0.5 => a,
        _ => b,
    }
}

/// Section divider: a fine dashed line that fades from the accent (dimmed) into the background
/// across `w` cells. Over the terminal's own background it fades into the panel tone.
pub fn divider(w: usize, th: &Theme, t: Tier) -> Piece {
    let mut p = Piece::new();
    let ch = if t == Tier::Ascii { "-" } else { "┄" };
    let end = if th.bg == Color::Reset { th.panel } else { th.bg };
    // dim overall: start a third of the way into the background already
    let start = mix(th.accent, end, 0.3);
    for i in 0..w {
        let k = if w <= 1 { 0.0 } else { i as f32 / (w - 1) as f32 };
        p.push(ch, Style::default().fg(mix(start, end, k)));
    }
    p
}

/// A keymap key label ("j", "Ctrl-d", "g g", "PgDn", "Shift-Tab") as keycaps in `color`. With the
/// icon font each key is one keycap glyph (legend cut out of a filled key) plus the blank cells it
/// spans (2 for a character, 3 for a named key); keys of a chord or sequence are a space apart.
/// Without the font: "[Ctrl-d]", "[g] [g]".
pub fn key(name: &str, color: Color, t: Tier) -> Piece {
    let mut p = Piece::new();
    let st = Style::default().fg(color);
    for (n, chord) in name.split(' ').filter(|c| !c.is_empty()).enumerate() {
        if n > 0 {
            p.push(" ", Style::default());
        }
        // modifiers first ("Ctrl-", "Alt-", "Shift-"), then the key itself ("-" alone is a key)
        let mut parts = vec![];
        let mut rest = chord;
        while let Some((m, r)) = ["Ctrl", "Alt", "Shift"].iter().find_map(|m| rest.strip_prefix(m).and_then(|r| r.strip_prefix('-')).filter(|r| !r.is_empty()).map(|r| (*m, r))) {
            parts.push(m);
            rest = r;
        }
        parts.push(rest);
        let split = glyphs::keycaps_split();
        let caps: Option<Vec<(String, u16)>> = if t == Tier::Lite { parts.iter().map(|k| keycap_glyph(k, split)).collect() } else { None };
        match caps {
            Some(g) => {
                for (i, (ch, cells)) in g.into_iter().enumerate() {
                    if i > 0 {
                        p.push(" ", Style::default());
                    }
                    let pad = cells as usize - ch.chars().count();
                    p.push(ch, st);
                    if pad > 0 {
                        p.push(" ".repeat(pad), Style::default());
                    }
                }
            }
            None => {
                let arrow = match (t, rest) {
                    (Tier::Ascii, _) => None,
                    (_, "Up") => Some("↑"),
                    (_, "Down") => Some("↓"),
                    (_, "Left") => Some("←"),
                    (_, "Right") => Some("→"),
                    _ => None,
                };
                let label = match arrow {
                    Some(a) => format!("{}{a}", &chord[..chord.len() - rest.len()]),
                    None => chord.to_string(),
                };
                p.push(format!("[{label}]"), st);
            }
        }
    }
    p
}

/// The icon font's keycap for one key and the cells it spans; None when the font has none. `split`:
/// one 1-cell glyph per cell (for terminals that clip a glyph to its cell), else one glyph + blanks.
fn keycap_glyph(k: &str, split: bool) -> Option<(String, u16)> {
    use super::icons_gen::{KEY_BASE, KEY_NAMED, KEY_NAMED_SPLIT, KEY_SPLIT_L, KEY_SPLIT_R};
    if let Some(i) = KEY_NAMED.iter().position(|(n, _, _)| *n == k) {
        let (_, g, cells) = KEY_NAMED[i];
        if split {
            let s = (0..cells as u32).filter_map(|j| char::from_u32(KEY_NAMED_SPLIT + 3 * i as u32 + j)).collect();
            return Some((s, cells));
        }
        return Some((g.to_string(), cells));
    }
    let mut cs = k.chars();
    match (cs.next(), cs.next()) {
        (Some(c), None) if c.is_ascii_graphic() && split => {
            let s = [KEY_SPLIT_L, KEY_SPLIT_R].iter().filter_map(|b| char::from_u32(b + c as u32)).collect();
            Some((s, 2))
        }
        (Some(c), None) if c.is_ascii_graphic() => char::from_u32(KEY_BASE + c as u32).map(|g| (g.to_string(), 2)),
        _ => None,
    }
}

/// A footer hint: the key's caps then the icon of what it does (+ the blank a font icon spills into).
pub fn hint(keys: &str, icon: super::glyphs::Icon, color: Color, t: Tier) -> Piece {
    let mut p = key(keys, color, t);
    if icon.get(t).is_empty() {
        return p;
    }
    p.push(" ", Style::default());
    p.push(icon.get(t), Style::default().fg(color));
    if t == Tier::Lite {
        p.push(" ", Style::default());
    }
    p
}

/// Joins pieces with a gap, tracking each one's offset.
pub fn row(pieces: Vec<Piece>, gap: u16, th: &Theme) -> (Piece, Vec<u16>) {
    let mut out = Piece::new();
    let mut offs = vec![];
    for (i, p) in pieces.into_iter().enumerate() {
        if i > 0 && gap > 0 {
            out.push(" ".repeat(gap as usize), Style::default().bg(th.bg));
        }
        offs.push(out.width);
        out.append(p);
    }
    (out, offs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn th() -> Theme {
        Theme { accent: Color::Red, accent2: Color::Blue, fg: Color::White, dim: Color::Gray, bg: Color::Black, panel: Color::DarkGray, sel_bg: Color::DarkGray, side: Color::Black, ink: Color::Black }
    }

    #[test]
    fn widths_add_up() {
        for t in [Tier::Lite, Tier::Unicode, Tier::Ascii] {
            let p = pill("Fila", Color::Black, Color::Red, Color::Black, t, true);
            assert_eq!(p.width, 6);
            let (tb, areas) = tabs(&["Fila".into(), "Letra".into()], 1, true, &th(), t);
            assert_eq!(areas, vec![(0, 6), (7, 7)]);
            assert_eq!(tb.width, 14);
            let b = back_button("Início", "b", &th(), t);
            let kw = key("b", Color::Gray, t).width;
            assert_eq!(b.width, "← Início".width() as u16 + 2 + 1 + kw);
        }
    }

    #[test]
    fn big_title_leaves_cjk_to_the_normal_title() {
        assert!(big_title("Home", Color::White, Tier::Lite).is_some());
        assert!(big_title("首页", Color::White, Tier::Lite).is_none());
        assert!(big_title("ホーム Mix", Color::White, Tier::Lite).is_none());
    }

    fn text(p: &Piece) -> String {
        p.spans.iter().map(|s| s.content.to_string()).collect()
    }

    #[test]
    fn keycaps() {
        let c = Color::Gray;
        // font: a character key spans 2 cells, a named key 3, chords and sequences a space apart
        assert_eq!(key("j", c, Tier::Lite).width, 2);
        assert_eq!(key("PgDn", c, Tier::Lite).width, 3);
        assert_eq!(key("Ctrl-d", c, Tier::Lite).width, 3 + 1 + 2);
        assert_eq!(key("g g", c, Tier::Lite).width, 5);
        assert_eq!(key("Shift-Tab", c, Tier::Lite).width, 7);
        assert_eq!(key("-", c, Tier::Lite).width, 2);
        assert_eq!(key("Up", c, Tier::Lite).width, 2);
        assert_eq!(text(&key("j", c, Tier::Lite)).chars().next().unwrap() as u32, super::super::icons_gen::KEY_BASE + 'j' as u32);
        // no glyph for it: the bracket fallback
        assert_eq!(text(&key("Insert", c, Tier::Lite)), "[Insert]");
        assert_eq!(text(&key("g g", c, Tier::Unicode)), "[g] [g]");
        assert_eq!(text(&key("Ctrl-Up", c, Tier::Unicode)), "[Ctrl-↑]");
        assert_eq!(text(&key("Ctrl-d", c, Tier::Ascii)), "[Ctrl-d]");
    }

    #[test]
    fn split_keycaps_use_one_glyph_per_cell() {
        use super::super::icons_gen::{KEY_NAMED_SPLIT, KEY_SPLIT_L, KEY_SPLIT_R};
        let (s, cells) = keycap_glyph("j", true).unwrap();
        assert_eq!(cells, 2);
        assert_eq!(s.chars().map(|c| c as u32).collect::<Vec<_>>(), vec![KEY_SPLIT_L + 'j' as u32, KEY_SPLIT_R + 'j' as u32]);
        let (s, cells) = keycap_glyph("Enter", true).unwrap();
        assert_eq!(cells, 3);
        assert_eq!(s.chars().map(|c| c as u32).collect::<Vec<_>>(), vec![KEY_NAMED_SPLIT, KEY_NAMED_SPLIT + 1, KEY_NAMED_SPLIT + 2]);
        assert_eq!(s.width(), 3);
        assert_eq!(keycap_glyph("Up", true).unwrap().0.chars().count(), 2);
        assert_eq!(keycap_glyph("j", false).unwrap().0.chars().count(), 1);
    }
}
