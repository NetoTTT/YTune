// Terminal palette: from the cover (ytune_core::color) or a fixed preset, with a short transition.
use ratatui::style::Color;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub [f32; 3]);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub accent: Rgb,
    pub accent2: Rgb,
    pub fg: Rgb,
    pub dim: Rgb,
    pub bg: Rgb,
    pub panel: Rgb,
}

pub const TRANSITION: Duration = Duration::from_millis(300);

fn hex(v: u32) -> Rgb {
    Rgb(ytune_core::color::rgb(v))
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok().map(hex)).flatten()
}

/// Mono: the fixed theme, and what the cover theme shows while there is no cover.
pub fn mono() -> Palette {
    Palette { accent: hex(0xffffff), accent2: hex(0xc0c0c0), fg: hex(0xdddddd), dim: hex(0x8a8a8a), bg: hex(0x101010), panel: hex(0x202020) }
}

/// Core palette (a1, a2, a3, bg, panel, panel2, paper, paper2, ink, inkmute, text, muted, onacc, edge).
pub fn from_core(p: &ytune_core::color::Palette) -> Palette {
    Palette { accent: Rgb(p[0]), accent2: Rgb(p[1]), fg: Rgb(p[10]), dim: Rgb(p[11]), bg: Rgb(p[3]), panel: Rgb(p[5]) }
}

/// Palette following a cover picture (RGBA).
pub fn from_cover(rgba: &[u8]) -> Palette {
    let acc = ytune_core::color::from_cover(rgba);
    let mut p = from_core(&ytune_core::color::palette(acc));
    // keep text readable on the panel colour
    if contrast(p.fg, p.bg) < 4.5 {
        p.fg = hex(0xf0f0f0);
    }
    if contrast(p.accent, p.bg) < 3.0 {
        p.accent = p.accent2;
    }
    p
}

fn lum(c: Rgb) -> f32 {
    let f = |v: f32| {
        let v = v / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c.0[0]) + 0.7152 * f(c.0[1]) + 0.0722 * f(c.0[2])
}

pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    Rgb([0, 1, 2].map(|i| a.0[i] + (b.0[i] - a.0[i]) * t))
}

impl Palette {
    pub fn lerp(&self, o: &Palette, t: f32) -> Palette {
        Palette {
            accent: mix(self.accent, o.accent, t),
            accent2: mix(self.accent2, o.accent2, t),
            fg: mix(self.fg, o.fg, t),
            dim: mix(self.dim, o.dim, t),
            bg: mix(self.bg, o.bg, t),
            panel: mix(self.panel, o.panel, t),
        }
    }
}

/// Colours as the terminal gets them.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub accent: Color,
    pub accent2: Color,
    pub fg: Color,
    pub dim: Color,
    pub bg: Color,
    pub panel: Color,
    pub sel_bg: Color,
    /// side panels (nav, the Tocando strip, Fila / Letra): one tone lighter than the centre
    pub side: Color,
    /// the palette's background as a real colour, even over the terminal's own (`bg` is then Reset):
    /// a candidate for text on filled pills
    pub ink: Color,
}

impl Theme {
    /// Text colour for a filled element (pill, chip, selected option): the theme's background or
    /// foreground, whichever contrasts more with `fill`; black / white when neither reaches 4.5:1.
    pub fn on(&self, fill: Color) -> Color {
        let Some(f) = rgb_of(fill) else { return self.ink };
        let mut best = (0.0, self.ink);
        for c in [self.ink, self.fg] {
            if let Some(v) = rgb_of(c) {
                let k = contrast(v, f);
                if k > best.0 {
                    best = (k, c);
                }
            }
        }
        if best.0 >= 4.5 {
            return best.1;
        }
        let (b, w) = (Rgb([0.0; 3]), Rgb([255.0; 3]));
        if contrast(b, f) >= contrast(w, f) { Color::Rgb(0, 0, 0) } else { Color::Rgb(255, 255, 255) }
    }
}

/// RGB of a terminal colour (true colour or the xterm 256 palette); None for Reset / named colours.
pub fn rgb_of(c: Color) -> Option<Rgb> {
    match c {
        Color::Rgb(r, g, b) => Some(Rgb([r as f32, g as f32, b as f32])),
        Color::Indexed(i) if i >= 232 => {
            let v = 8.0 + 10.0 * (i - 232) as f32;
            Some(Rgb([v; 3]))
        }
        Color::Indexed(i) if i >= 16 => {
            let lv = [0.0, 95.0, 135.0, 175.0, 215.0, 255.0];
            let i = (i - 16) as usize;
            Some(Rgb([lv[i / 36], lv[(i / 6) % 6], lv[i % 6]]))
        }
        Color::Black => Some(Rgb([0.0; 3])),
        Color::White => Some(Rgb([255.0; 3])),
        _ => None,
    }
}

/// `p` with its secondary text kept readable: dim moves towards fg until it has 3:1 on the background.
pub fn readable(mut p: Palette) -> Palette {
    for _ in 0..16 {
        if contrast(p.dim, p.bg) >= 3.0 {
            break;
        }
        p.dim = mix(p.dim, p.fg, 0.2);
    }
    p
}

pub fn truecolor() -> bool {
    let ct = std::env::var("COLORTERM").unwrap_or_default().to_ascii_lowercase();
    ct.contains("truecolor") || ct.contains("24bit") || std::env::var_os("WT_SESSION").is_some()
}

pub fn to_color(c: Rgb, tc: bool) -> Color {
    let [r, g, b] = c.0.map(|v| v.round().clamp(0.0, 255.0) as u8);
    if tc {
        return Color::Rgb(r, g, b);
    }
    // nearest in the xterm 6x6x6 cube or the grey ramp
    let q = |v: u8| if v < 48 { 0 } else if v < 115 { 1 } else { (v - 35) / 40 };
    let (qr, qg, qb) = (q(r), q(g), q(b));
    let cube = 16 + 36 * qr + 6 * qg + qb;
    let lv = [0u8, 95, 135, 175, 215, 255];
    let d_cube = (r as i32 - lv[qr as usize] as i32).pow(2) + (g as i32 - lv[qg as usize] as i32).pow(2) + (b as i32 - lv[qb as usize] as i32).pow(2);
    let avg = (r as u32 + g as u32 + b as u32) / 3;
    let gi = if avg > 238 { 23 } else { (avg.saturating_sub(3)) / 10 } as u8;
    let gv = 8 + 10 * gi as i32;
    let d_grey = (r as i32 - gv).pow(2) + (g as i32 - gv).pow(2) + (b as i32 - gv).pow(2);
    Color::Indexed(if d_grey < d_cube { 232 + gi } else { cube })
}

/// Theme state: target palette and a running transition.
pub struct ThemeState {
    pub from: Palette,
    pub to: Palette,
    pub since: Option<Instant>,
    pub terminal_bg: bool,
    pub truecolor: bool,
}

impl ThemeState {
    pub fn new(p: Palette, terminal_bg: bool) -> Self {
        ThemeState { from: p, to: p, since: None, terminal_bg, truecolor: truecolor() }
    }

    pub fn current_palette(&self) -> Palette {
        match self.since {
            Some(t) => {
                let k = (t.elapsed().as_secs_f32() / TRANSITION.as_secs_f32()).min(1.0);
                self.from.lerp(&self.to, k)
            }
            None => self.to,
        }
    }

    pub fn animating(&self) -> bool {
        self.since.map(|t| t.elapsed() < TRANSITION).unwrap_or(false)
    }

    pub fn go(&mut self, p: Palette, animate: bool) {
        if p == self.to {
            return;
        }
        self.from = if animate { self.current_palette() } else { p };
        self.to = p;
        self.since = animate.then(Instant::now);
    }

    pub fn theme(&self) -> Theme {
        let p = readable(self.current_palette());
        // the selection tint: lighter when the text on it would get hard to read
        let mut k = 0.35;
        while k > 0.12 && contrast(p.fg, mix(p.bg, p.accent, k)) < 4.5 {
            k -= 0.05;
        }
        let tc = self.truecolor;
        Theme {
            accent: to_color(p.accent, tc),
            accent2: to_color(p.accent2, tc),
            fg: to_color(p.fg, tc),
            dim: to_color(p.dim, tc),
            bg: if self.terminal_bg { Color::Reset } else { to_color(p.bg, tc) },
            // pills, slider tracks and overlays need a real colour even over the terminal's own
            // background (Reset as a fill would draw their caps in the default foreground)
            panel: to_color(p.panel, tc),
            sel_bg: to_color(mix(p.bg, p.accent, k), tc),
            ink: to_color(p.bg, tc),
            side: if self.terminal_bg { Color::Reset } else { to_color(mix(p.bg, p.panel, 0.45), tc) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_fallback() {
        assert_eq!(to_color(Rgb([255.0, 0.0, 0.0]), false), Color::Indexed(196));
        assert_eq!(to_color(Rgb([128.0, 128.0, 128.0]), false), Color::Indexed(244));
    }

    #[test]
    fn cover_palette_is_readable() {
        let rgba: Vec<u8> = (0..64 * 64).flat_map(|_| [200u8, 40, 40, 255]).collect();
        let p = from_cover(&rgba);
        assert!(contrast(p.fg, p.bg) >= 4.5);
    }
}
