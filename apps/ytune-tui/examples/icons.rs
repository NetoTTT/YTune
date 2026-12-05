// Prototype of YTune's own TUI icons: drawn once as 12x12 pixel art, shown three ways: Sixel image,
// Braille (2x4 dots per cell) and half blocks (1x2 per cell).
// cargo run --release -p ytune-tui --example icons
use std::io::Write;

const PLAY: [&str; 12] = [
    "............",
    "..##........",
    "..####......",
    "..######....",
    "..########..",
    "..#########.",
    "..#########.",
    "..########..",
    "..######....",
    "..####......",
    "..##........",
    "............",
];

const PAUSE: [&str; 12] = [
    "............",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "..###..###..",
    "............",
];

const NEXT: [&str; 12] = [
    "............",
    ".#.......##.",
    ".##......##.",
    ".####....##.",
    ".#####...##.",
    ".#######.##.",
    ".#######.##.",
    ".#####...##.",
    ".####....##.",
    ".##......##.",
    ".#.......##.",
    "............",
];

const LIKE: [&str; 12] = [
    "............",
    "..##....##..",
    ".####..####.",
    "############",
    "############",
    "############",
    ".##########.",
    "..########..",
    "...######...",
    "....####....",
    ".....##.....",
    "............",
];

const ALBUM: [&str; 12] = [
    "....####....",
    "..########..",
    ".##########.",
    ".###....###.",
    "###..##..###",
    "##..#..#..##",
    "##..#..#..##",
    "###..##..###",
    ".###....###.",
    ".##########.",
    "..########..",
    "....####....",
];

const ARTIST: [&str; 12] = [
    "....####....",
    "...######...",
    "...######...",
    "...######...",
    "....####....",
    "............",
    "..########..",
    ".##########.",
    "############",
    "############",
    "############",
    "............",
];

const ICONS: [(&str, [&str; 12]); 6] =
    [("tocar", PLAY), ("pausar", PAUSE), ("próxima", NEXT), ("curtir", LIKE), ("álbum", ALBUM), ("artista", ARTIST)];

const ACCENT: (u8, u8, u8) = (232, 120, 98);

fn on(g: &[&str; 12], x: usize, y: usize) -> bool {
    y < 12 && x < 12 && g[y].as_bytes()[x] == b'#'
}

fn fg(s: &str) -> String {
    format!("\x1b[38;2;{};{};{}m{s}\x1b[0m", ACCENT.0, ACCENT.1, ACCENT.2)
}

/// 6 x 3 cells.
fn braille(g: &[&str; 12]) -> Vec<String> {
    const BITS: [[u32; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    (0..3)
        .map(|cy| {
            (0..6)
                .map(|cx| {
                    let mut b = 0;
                    for dx in 0..2 {
                        for dy in 0..4 {
                            if on(g, cx * 2 + dx, cy * 4 + dy) {
                                b |= BITS[dx][dy];
                            }
                        }
                    }
                    char::from_u32(0x2800 + b).unwrap()
                })
                .collect()
        })
        .collect()
}

/// 12 x 6 cells.
fn halfblocks(g: &[&str; 12]) -> Vec<String> {
    (0..6)
        .map(|cy| {
            (0..12)
                .map(|x| match (on(g, x, cy * 2), on(g, x, cy * 2 + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => ' ',
                })
                .collect()
        })
        .collect()
}

/// Sixel, scaled by `s`, transparent background.
fn sixel(g: &[&str; 12], s: usize) -> String {
    let (w, h) = (12 * s, 12 * s);
    let pct = |v: u8| v as u32 * 100 / 255;
    let mut out = format!("\x1bP0;1q\"1;1;{w};{h}#1;2;{};{};{}", pct(ACCENT.0), pct(ACCENT.1), pct(ACCENT.2));
    for band in 0..h.div_ceil(6) {
        out.push_str("#1");
        for x in 0..w {
            let mut b = 0u8;
            for dy in 0..6 {
                let y = band * 6 + dy;
                if y < h && on(g, x / s, y / s) {
                    b |= 1 << dy;
                }
            }
            out.push((63 + b) as char);
        }
        out.push('-');
    }
    out.push_str("\x1b\\");
    out
}

fn main() {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "\n  YTune TUI · ícones próprios (protótipo, 12x12)\n");
    let _ = writeln!(o, "  Sixel (imagem, só em terminais com suporte):\n");
    for (name, g) in ICONS {
        let _ = write!(o, "  {}", sixel(&g, 3));
        let _ = writeln!(o, "  {name}\n");
    }
    let _ = writeln!(o, "\n  Braille (6x3 células) e blocos (12x6 células), qualquer terminal:\n");
    let bs: Vec<Vec<String>> = ICONS.iter().map(|(_, g)| braille(g)).collect();
    let names: Vec<String> = ICONS.iter().map(|(n, _)| format!("{n:<8}")).collect();
    for row in 0..3 {
        let line: Vec<String> = bs.iter().map(|b| fg(&b[row])).collect();
        let _ = writeln!(o, "    {}", line.join("   "));
    }
    let _ = writeln!(o, "    {}\n", names.join(" "));
    let hb: Vec<Vec<String>> = ICONS.iter().map(|(_, g)| halfblocks(g)).collect();
    for row in 0..6 {
        let line: Vec<String> = hb.iter().map(|b| fg(&b[row])).collect();
        let _ = writeln!(o, "    {}", line.join("  "));
    }
    let _ = writeln!(o, "    {}", ICONS.iter().map(|(n, _)| format!("{n:<14}")).collect::<String>());
    let _ = writeln!(o, "\n  Na barra do player (Braille, tamanho real):\n");
    let bar = [PLAY, NEXT, LIKE].map(|g| braille(&g));
    for row in 0..3 {
        let _ = writeln!(o, "    {}", bar.iter().map(|b| fg(&b[row])).collect::<Vec<_>>().join(" "));
    }
    let _ = writeln!(o);
}
