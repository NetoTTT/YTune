// Theme palette in the site's style: a night sky (bg / panels) with "paper" cards on it, ink borders and
// flat accents. Presets are hand-picked; "follow the cover" builds a pastel palette from the cover's hue
// (a dark paper version when the cover itself is dark), like the preview player on the site.

/// name + the three accents (swatches, tray tint). Their full palettes are in PRESET_BASE.
pub const PRESETS: [(&str, [u32; 3]); 5] = [
    ("Noite", [0xc9674a, 0xe8b86b, 0x7f9c86]),
    ("Pôr do sol", [0xd9733f, 0xf0b45e, 0xc98a6b]),
    ("Oceano", [0x4f86b0, 0x9cc3d9, 0x6aa39a]),
    ("Lavanda", [0x9573b8, 0xd6b6e3, 0x7e9cb8]),
    ("Grafite", [0x6e6e82, 0xc9c7bd, 0x9a9a8c]),
];
/// bg, panel, panel2, paper, paper2, ink, inkmute, text, muted, onacc, edge
const PRESET_BASE: [[u32; 11]; 5] = [
    [0x1b2621, 0x1f2b25, 0x2a3a32, 0xf3ead4, 0xe8dcc0, 0x1b2621, 0x5b6a5f, 0xf3ead4, 0xb9b39f, 0xf3ead4, 0x1b2621],
    [0x2a1c18, 0x31211c, 0x3e2a23, 0xf6e4cc, 0xebd3b3, 0x2a1c18, 0x7a5a48, 0xf6e4cc, 0xc9ad97, 0xfff4e6, 0x2a1c18],
    [0x15202a, 0x19252f, 0x22313d, 0xe8eff0, 0xd6e2e5, 0x15202a, 0x51636e, 0xe8eff0, 0xa6b5bd, 0xf2f8fa, 0x15202a],
    [0x1e1a28, 0x231e2e, 0x2e283b, 0xf1eaf4, 0xe3d8ea, 0x1e1a28, 0x625a70, 0xf1eaf4, 0xb7aec2, 0xfaf6fc, 0x1e1a28],
    [0x1b1b1e, 0x202023, 0x2a2a2e, 0xecebe6, 0xdddcd5, 0x1b1b1e, 0x5d5d62, 0xecebe6, 0xaeada6, 0xf6f5f1, 0x1b1b1e],
];
pub const COVER: usize = PRESETS.len();

/// Accents of the neutral palettes used for gray covers (light paper / dark paper). Not user presets:
/// they only come from from_cover, and palette() recognises them like the presets.
pub const MONO_LIGHT: [u32; 3] = [0x3a3a3c, 0x6b6b6e, 0x8e8e91];
pub const MONO_DARK: [u32; 3] = [0xd6d6d3, 0xa8a8a5, 0x7c7c7a];
/// bg, panel, panel2, paper, paper2, ink, inkmute, text, muted, onacc, edge
const MONO_BASE: [[u32; 11]; 2] = [
    [0x1a1a1b, 0x1f1f20, 0x2a2a2c, 0xe9e9e7, 0xd9d9d6, 0x161617, 0x55555a, 0xe9e9e7, 0xa9a9a6, 0xf5f5f3, 0x161617],
    [0x0f0f10, 0x151516, 0x1f1f21, 0x232325, 0x2e2e31, 0xe6e6e3, 0xa5a5a2, 0xe6e6e3, 0xa5a5a2, 0x151516, 0x0b0b0c],
];
/// Saturation of a regular cover accent (a1 = hsl(h, 40%, 52%)); tinted gray covers use less.
const FULL_SAT: f32 = 40.0;

pub fn rgb(v: u32) -> [f32; 3] {
    [((v >> 16) & 255) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32]
}

fn to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] / 255.0, c[1] / 255.0, c[2] / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

fn from_hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [(r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0]
}

fn from_hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let (s, l) = (s / 100.0, l / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let v = l + c / 2.0;
    let sv = if v == 0.0 { 0.0 } else { 2.0 * (1.0 - l / v) };
    from_hsv(h, sv, v)
}

fn lightness(c: [f32; 3]) -> f32 {
    let mx = c[0].max(c[1]).max(c[2]) / 255.0;
    let mn = c[0].min(c[1]).min(c[2]) / 255.0;
    (mx + mn) / 2.0
}

fn pack(c: [f32; 3]) -> u32 {
    ((c[0].round() as u32) << 16) | ((c[1].round() as u32) << 8) | c[2].round() as u32
}

/// Accents from cover pixels (RGBA): dominant hue bucket weighted by saturation^2 * value; the average
/// brightness of the whole cover decides light paper or dark paper (encoded in acc[1]'s lightness).
/// Two main colours of a cover (hue bins weighted by saturation^2 * value; the second one at least
/// 40 degrees away and with 15% of the first's weight), None when the cover has no colour.
pub fn two_colours(rgba: &[u8]) -> Option<([f32; 3], Option<[f32; 3]>)> {
    let mut bins = [[0f32; 4]; 18];
    for px in rgba.chunks_exact(4).step_by(2) {
        let c = [px[0] as f32, px[1] as f32, px[2] as f32];
        let (h, s, v) = to_hsv(c);
        let w = s * s * v;
        if w < 0.02 {
            continue;
        }
        let b = &mut bins[((h / 20.0) as usize).min(17)];
        b[0] += w;
        b[1] += c[0] * w;
        b[2] += c[1] * w;
        b[3] += c[2] * w;
    }
    let mut order: Vec<usize> = (0..18).collect();
    order.sort_by(|&a, &b| bins[b][0].partial_cmp(&bins[a][0]).unwrap());
    let first = order[0];
    if bins[first][0] < 0.5 {
        return None;
    }
    let col = |i: usize| [bins[i][1] / bins[i][0], bins[i][2] / bins[i][0], bins[i][3] / bins[i][0]];
    let second = order[1..].iter().copied().find(|&i| {
        let gap = (i as i32 - first as i32).unsigned_abs().min(18 - (i as i32 - first as i32).unsigned_abs());
        bins[i][0] > bins[first][0] * 0.15 && gap >= 2
    });
    Some((col(first), second.map(col)))
}

/// RGB 0..255 -> (hue degrees, lightness 0..1, saturation 0..1).
pub fn to_hls(c: [f32; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] / 255.0, c[1] / 255.0, c[2] / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if d < 1e-6 {
        return (0.0, l, 0.0);
    }
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == r { ((g - b) / d).rem_euclid(6.0) } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    (h * 60.0, l, s)
}

pub fn from_hls(h: f32, l: f32, s: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [((r + m) * 255.0).round(), ((g + m) * 255.0).round(), ((b + m) * 255.0).round()]
}

pub fn from_cover(rgba: &[u8]) -> [u32; 3] {
    let mut bins = [[0f32; 4]; 18]; // weight, r, g, b
    let (mut lum, mut n) = (0f32, 0f32);
    for px in rgba.chunks_exact(4).step_by(3) {
        let c = [px[0] as f32, px[1] as f32, px[2] as f32];
        lum += 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        n += 1.0;
        let (h, s, v) = to_hsv(c);
        let w = s * s * v;
        if w < 0.02 {
            continue;
        }
        let b = &mut bins[((h / 20.0) as usize).min(17)];
        b[0] += w;
        b[1] += c[0] * w;
        b[2] += c[1] * w;
        b[3] += c[2] * w;
    }
    if n == 0.0 {
        return PRESETS[0].1; // no picture at all
    }
    let avg = lum / n / 255.0;
    let best = bins.iter().max_by(|a, b| a[0].partial_cmp(&b[0]).unwrap()).unwrap();
    if best[0] >= 0.5 {
        let (h, _, _) = to_hsv([best[1] / best[0], best[2] / best[0], best[3] / best[0]]);
        return accents(h, FULL_SAT, avg < 0.3);
    }
    // No saturated colour: a faint overall tint keeps its hue at low saturation, otherwise neutral gray.
    let mut sum = [0f32; 3];
    for px in rgba.chunks_exact(4).step_by(3) {
        for k in 0..3 {
            sum[k] += px[k] as f32;
        }
    }
    let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
    let (h, _, _) = to_hsv(mean);
    let (_, _, s) = to_hls(mean);
    let dark = avg < 0.5;
    if s >= 0.04 {
        return accents(h, (s * 60.0).clamp(4.0, 14.0), dark);
    }
    if dark { MONO_DARK } else { MONO_LIGHT }
}

fn accents(h: f32, sat: f32, dark: bool) -> [u32; 3] {
    let k = sat / FULL_SAT;
    [pack(from_hsl(h, 40.0 * k, 52.0)), pack(from_hsl(h, 36.0 * k, if dark { 30.0 } else { 68.0 })), pack(from_hsl(h, 24.0 * k, 58.0))]
}

/// Full palette as RGB floats (interpolated on theme changes):
/// a1, a2, a3, bg, panel, panel2, paper, paper2, ink, inkmute, text, muted, onacc, edge
pub type Palette = [[f32; 3]; 14];

pub fn palette(acc: [u32; 3]) -> Palette {
    let base = PRESETS.iter().position(|p| p.1 == acc).map(|i| PRESET_BASE[i]).or_else(|| {
        [MONO_LIGHT, MONO_DARK].iter().position(|m| *m == acc).map(|i| MONO_BASE[i])
    });
    if let Some(b) = base {
        let mut o = [[0f32; 3]; 14];
        o[0] = rgb(acc[0]);
        o[1] = rgb(acc[1]);
        o[2] = rgb(acc[2]);
        for k in 0..11 {
            o[3 + k] = rgb(b[k]);
        }
        return o;
    }
    let (h, _, _) = to_hsv(rgb(acc[0]));
    let dark = lightness(rgb(acc[1])) < 0.45;
    // tinted gray covers carry a lower accent saturation: scale every saturation by it
    let (_, _, s0) = to_hls(rgb(acc[0]));
    let k = if s0 * 100.0 >= FULL_SAT * 0.75 { 1.0 } else { s0 * 100.0 / FULL_SAT };
    let c = |s: f32, l: f32| from_hsl(h, s * k, l);
    if dark {
        [c(38.0, 66.0), c(30.0, 54.0), c(18.0, 42.0), c(18.0, 9.0), c(16.0, 12.0), c(14.0, 17.0), c(14.0, 17.0), c(14.0, 22.0),
         c(30.0, 90.0), c(12.0, 66.0), c(30.0, 90.0), c(12.0, 66.0), c(16.0, 12.0), c(18.0, 7.0)]
    } else {
        [c(40.0, 52.0), c(36.0, 68.0), c(24.0, 58.0), c(22.0, 11.0), c(20.0, 14.0), c(18.0, 19.0), c(42.0, 90.0), c(34.0, 83.0),
         c(28.0, 16.0), c(14.0, 38.0), c(42.0, 90.0), c(14.0, 68.0), c(42.0, 96.0), c(28.0, 16.0)]
    }
}

pub fn lerp(a: &Palette, b: &Palette, t: f32) -> Palette {
    let mut o = *a;
    for i in 0..o.len() {
        for k in 0..3 {
            o[i][k] = a[i][k] + (b[i][k] - a[i][k]) * t;
        }
    }
    o
}

/// Simplified YTune mark (gradient ring + play triangle) rasterized as RGBA, for the tray. Geometry is the
/// ring+play variant of design/ytune-icon.svg (assets/tray.svg: viewBox 64 44 384 384), recolored per theme.
pub fn mark_rgba(acc: [u32; 3], n: u32) -> Vec<u8> {
    let (a, b, c) = (rgb(acc[0]), rgb(acc[1]), rgb(acc[2]));
    let nf = n as f32;
    let r = nf * 0.5;
    let ring_r = nf * 0.443;
    let ring_w = nf * 0.094;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            // 4x4 supersampling for smooth edges
            let mut cov = 0.0f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let fy = y as f32 + (sy as f32 + 0.5) / 4.0;
                    let (dx, dy) = (fx - r, fy - r);
                    let d = (dx * dx + dy * dy).sqrt();
                    let in_ring = (d - ring_r).abs() <= ring_w * 0.5;
                    // play triangle (svg x 206..352, y 156..317)
                    let (l, tip, hh) = (nf * 0.37, nf * 0.75, nf * 0.21);
                    let in_play = fx >= l && fx <= tip && dy.abs() <= hh * (tip - fx) / (tip - l);
                    if in_ring || in_play {
                        cov += 1.0 / 16.0;
                    }
                }
            }
            let t = ((x + y) as f32 / (2.0 * nf)).clamp(0.0, 1.0);
            let (p, q, k) = if t < 0.55 { (a, b, t / 0.55) } else { (b, c, (t - 0.55) / 0.45) };
            let col = [p[0] + (q[0] - p[0]) * k, p[1] + (q[1] - p[1]) * k, p[2] + (q[2] - p[2]) * k];
            px.extend_from_slice(&[col[0] as u8, col[1] as u8, col[2] as u8, (cov * 255.0) as u8]);
        }
    }
    px
}

/// WCAG relative-luminance contrast ratio of two RGB 0..255 colours.
pub fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
    let lum = |c: [f32; 3]| {
        let f = |v: f32| {
            let v = v / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(c: [u8; 3]) -> Vec<u8> {
        (0..64 * 64).flat_map(|_| [c[0], c[1], c[2], 255]).collect()
    }

    fn sat(v: u32) -> f32 {
        to_hls(rgb(v)).2
    }

    fn readable(p: &Palette) {
        assert!(contrast(p[8], p[6]) >= 4.5, "ink/paper {}", contrast(p[8], p[6]));
        assert!(contrast(p[12], p[0]) >= 4.5, "onacc/a1 {}", contrast(p[12], p[0]));
        assert!(contrast(p[10], p[3]) >= 4.5, "text/bg {}", contrast(p[10], p[3]));
    }

    #[test]
    fn gray_light_cover_is_light_mono() {
        let acc = from_cover(&img([215, 215, 215]));
        assert_eq!(acc, MONO_LIGHT);
        let p = palette(acc);
        assert!(p[6].iter().all(|&v| v > 200.0), "light paper");
        assert!(p.iter().all(|c| (c[0] - c[2]).abs() < 6.0), "neutral");
        readable(&p);
    }

    #[test]
    fn gray_dark_cover_is_dark_mono() {
        let acc = from_cover(&img([30, 30, 30]));
        assert_eq!(acc, MONO_DARK);
        let p = palette(acc);
        assert!(p[6].iter().all(|&v| v < 60.0), "dark paper");
        readable(&p);
    }

    #[test]
    fn black_and_white_cover_is_mono() {
        let rgba: Vec<u8> = (0..64 * 64).flat_map(|i| if i % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        assert!(from_cover(&rgba) == MONO_LIGHT || from_cover(&rgba) == MONO_DARK);
    }

    #[test]
    fn tinted_gray_keeps_its_hue_at_low_saturation() {
        let acc = from_cover(&img([150, 160, 178]));
        assert!(!PRESETS.iter().any(|p| p.1 == acc) && acc != MONO_LIGHT && acc != MONO_DARK);
        let (h, _, s) = to_hls(rgb(acc[0]));
        assert!((190.0..250.0).contains(&h), "bluish hue {h}");
        assert!(s > 0.02 && s < 0.2, "low saturation {s}");
        let p = palette(acc);
        assert!(to_hls(p[6]).2 < 0.2, "paper barely tinted");
        assert!(contrast(p[8], p[6]) >= 4.5);
    }

    #[test]
    fn colourful_cover_unchanged() {
        let acc = from_cover(&img([230, 120, 120]));
        assert!((sat(acc[0]) - 0.40).abs() < 0.02);
        let (h, _, _) = to_hls(rgb(acc[0]));
        let c = |s: f32, l: f32| from_hsl(h, s, l);
        assert_eq!(palette(acc)[6], c(42.0, 90.0));
        assert!(contrast(palette(acc)[8], palette(acc)[6]) >= 4.5);
    }

    #[test]
    fn no_picture_uses_default_preset() {
        assert_eq!(from_cover(&[]), PRESETS[0].1);
    }

    #[test]
    fn mono_palettes_lerp_and_tray_mark() {
        let a = palette(MONO_LIGHT);
        let b = palette(MONO_DARK);
        let m = lerp(&a, &b, 0.5);
        assert!((m[6][0] - (a[6][0] + b[6][0]) / 2.0).abs() < 0.01);
        let px = mark_rgba(MONO_DARK, 16);
        assert_eq!(px.len(), 16 * 16 * 4);
        assert!(px.chunks_exact(4).any(|p| p[3] > 0 && p[0] > 100));
    }

    /// Writes the tray mark at 16/32/64 px to %TEMP% for a visual check (`cargo test -- --ignored`).
    #[test]
    #[ignore]
    fn dump_tray_mark() {
        for n in [16u32, 32, 64] {
            let px = super::mark_rgba(super::PRESETS[0].1, n);
            image::save_buffer(std::env::temp_dir().join(format!("ytune_tray_{n}.png")), &px, n, n, image::ExtendedColorType::Rgba8).unwrap();
        }
    }
}