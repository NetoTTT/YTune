// Preview of the TUI component library (src/ui/components.rs) and the YTune icon font, printed in the
// real terminal in the three tiers: cargo run --release -p ytune-tui --example components
// The "YTune icons" rows need the font: ytune-tui --install-icons, then the "YTune" Windows Terminal profile.
mod ui {
    #[path = "../../src/ui/components.rs"]
    pub mod components;
    #[path = "../../src/ui/glyphs.rs"]
    pub mod glyphs;
    #[path = "../../src/ui/icons_gen.rs"]
    #[allow(dead_code)]
    pub mod icons_gen;
    #[path = "../../src/ui/theme.rs"]
    #[allow(dead_code)]
    pub mod theme;
}
use ratatui::style::{Color, Modifier};
use ratatui::text::Span;
use ui::components::{self, Piece};
use ui::glyphs::{self, Tier};
use ui::theme::Theme;

const TH: Theme = Theme {
    accent: Color::Rgb(232, 120, 98),
    accent2: Color::Rgb(120, 170, 230),
    fg: Color::Rgb(225, 225, 225),
    dim: Color::Rgb(125, 125, 125),
    bg: Color::Rgb(22, 24, 26),
    panel: Color::Rgb(52, 56, 60),
    sel_bg: Color::Rgb(60, 44, 40),
    side: Color::Rgb(34, 36, 38),
    ink: Color::Rgb(22, 24, 26),
};

fn rgb(c: Option<Color>) -> Option<(u8, u8, u8)> {
    match c? {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Black => Some((0, 0, 0)),
        _ => Some((200, 200, 200)),
    }
}

fn ansi(spans: &[Span]) -> String {
    let mut o = String::new();
    for s in spans {
        let mut e = String::from("\x1b[0m");
        if let Some((r, g, b)) = rgb(s.style.fg) {
            e += &format!("\x1b[38;2;{r};{g};{b}m");
        }
        let (r, g, b) = rgb(s.style.bg).unwrap_or((22, 24, 26));
        e += &format!("\x1b[48;2;{r};{g};{b}m");
        if s.style.add_modifier.contains(Modifier::BOLD) {
            e += "\x1b[1m";
        }
        o += &e;
        o += &s.content;
    }
    o + "\x1b[0m"
}

fn span(s: impl Into<String>, fg: Color) -> Span<'static> {
    Span::styled(s.into(), ratatui::style::Style::default().fg(fg).bg(TH.bg))
}

fn line(parts: Vec<Span<'static>>) {
    println!("  {}", ansi(&parts));
}

fn label(s: &str) {
    println!("\n  \x1b[38;2;125;125;125m── {s} \x1b[0m");
}

fn piece(p: Piece) -> Vec<Span<'static>> {
    p.spans
}

fn main() {
    let tiers = [(Tier::Lite, "YTune icons (fonte própria)"), (Tier::Unicode, "Unicode"), (Tier::Ascii, "ASCII")];
    println!("\n  \x1b[1mYTune TUI · componentes\x1b[0m   (sem a fonte, a 1ª seção mostra quadrados: rode ytune-tui --install-icons)");
    // which PUA plane does this terminal fall back to? (same glyphs at U+F2000 and U+E400)
    let spua: String = (0..13u32).map(|i| char::from_u32(0xF2000 + i).unwrap().to_string() + " ").collect();
    let bmp: String = (0..13u32).map(|i| char::from_u32(0xE400 + i).unwrap().to_string() + " ").collect();
    println!("
  teste de faixa  U+F2000: [38;2;232;120;98m{spua}[0m");
    println!("  teste de faixa  U+E400:  [38;2;232;120;98m{bmp}[0m");
    for (t, name) in tiers {
        println!("\n\x1b[38;2;232;120;98m▌\x1b[0m \x1b[1m{name}\x1b[0m");

        label("ícones");
        let icons = [
            ("tocar", glyphs::PLAY), ("pausar", glyphs::PAUSE), ("anterior", glyphs::PREV), ("próxima", glyphs::NEXT),
            ("curtir", glyphs::LIKE), ("aleatório", glyphs::SHUFFLE), ("repetir", glyphs::REPEAT), ("repetir 1", glyphs::REPEAT_ONE),
            ("música", glyphs::SONG), ("artista", glyphs::ARTIST), ("álbum", glyphs::ALBUM), ("playlist", glyphs::PLAYLIST),
            ("vídeo", glyphs::VIDEO), ("voltar", glyphs::BACK),
        ];
        let mut row = vec![];
        for (_, ic) in icons {
            row.push(span(format!("{}  ", ic.get(t)), TH.accent));
        }
        line(row);
        line(icons.iter().map(|(n, _)| span(format!("{:<3}", n.chars().next().unwrap()), TH.dim)).collect());

        label("títulos na fonte do app (YTune Brush)");
        line(vec![span(components::brush("Tocando · Início · Biblioteca · Configurações", t), TH.accent)]);
        line(vec![span(components::brush("Ouvir de novo", t), TH.fg)]);

        label("abas (Fila ativa com foco · Letra ativa sem foco)");
        let names = vec!["Fila".to_string(), "Letra".to_string()];
        line(piece(components::tabs(&names, 0, true, &TH, t).0));
        line(piece(components::tabs(&names, 1, false, &TH, t).0));

        label("botão voltar · chips");
        let mut r = piece(components::back_button("Início", "b", &TH, t));
        r.push(span("    ", TH.fg));
        r.extend(piece(components::chip("sincronizada", TH.fg, TH.panel, &TH, t)));
        r.push(span("  ", TH.fg));
        r.extend(piece(components::chip(&format!("{} AD 0:12", glyphs::AD.get(t)), Color::Rgb(20, 20, 20), Color::Rgb(240, 190, 70), &TH, t)));
        r.push(span("  ", TH.fg));
        r.extend(piece(components::chip(&format!("{} Pular", glyphs::SKIP.get(t)), Color::Rgb(20, 20, 20), Color::Rgb(240, 190, 70), &TH, t)));
        r.push(span("  ", TH.fg));
        r.extend(piece(components::chip("E", TH.fg, TH.panel, &TH, t)));
        line(r);

        label("títulos de painel montados");
        let (head, _) = components::row(vec![components::title("Tocando", true, &TH), components::back_button("Início", "b", &TH, t)], 1, &TH);
        let mut l = vec![span("┌ ", TH.accent)];
        l.extend(head.spans);
        l.push(span(format!(" {}┐", "─".repeat(24)), TH.accent));
        l.push(span("┌ ", TH.dim));
        l.extend(piece(components::tabs(&names, 0, false, &TH, t).0));
        l.push(span(format!(" {}┐", "─".repeat(14)), TH.dim));
        line(l);

        label("linhas de lista com o tipo");
        for (ic, title, sub, d, playing) in [
            (glyphs::SONG, "Get Lucky", "Daft Punk", "4:08", true),
            (glyphs::ALBUM, "Random Access Memories", "Daft Punk · 2013", "", false),
            (glyphs::PLAYLIST, "Daft Punk Mix", "42 músicas", "", false),
            (glyphs::ARTIST, "Daft Punk", "12 mi ouvintes", "", false),
            (glyphs::VIDEO, "Get Lucky (Official Video)", "Daft Punk", "4:08", false),
        ] {
            let lead = if playing { glyphs::equalizer(1, t) } else { "   " };
            line(vec![
                span(format!("{lead} "), TH.accent),
                span(format!("{}  ", ic.get(t)), if playing { TH.accent } else { TH.accent2 }),
                span(format!("{title:<28}"), if playing { TH.accent } else { TH.fg }),
                span(format!("{sub:<20}"), TH.dim),
                span(d, TH.dim),
            ]);
        }

        label("componente por tipo");
        for (kind, title, sub) in [
            ("song", "Get Lucky", "Daft Punk · 4:08"),
            ("playlist", "Daft Punk Mix", "42 músicas"),
            ("album", "Random Access Memories", "Daft Punk · 2013"),
            ("artist", "Daft Punk", "12 mi ouvintes"),
            ("video", "Get Lucky (Official Video)", "Daft Punk · 4:08"),
        ] {
            let it = components::item(kind, title, &TH, t);
            let pad = 34usize.saturating_sub(it.width as usize);
            let mut l = it.spans;
            l.push(span(format!("{}{sub}", " ".repeat(pad)), TH.dim));
            line(l);
        }

        label("controles");
        let mut c = vec![
            span(format!("{}   ", glyphs::PREV.get(t)), TH.fg),
            span(format!("{}   ", glyphs::PAUSE.get(t)), TH.accent),
            span(format!("{}     ", glyphs::NEXT.get(t)), TH.fg),
            span(format!("{}  ", glyphs::LIKE.get(t)), TH.accent),
            span(format!("{}  ", glyphs::REPEAT.get(t)), TH.accent),
            span(format!("{}    ", glyphs::SHUFFLE.get(t)), TH.dim),
            span("1:21 ", TH.fg),
        ];
        c.extend(components::slider(26, 0.35, TH.accent, &TH, t).spans);
        c.push(span(" 4:08     ", TH.fg));
        c.extend(components::volume(8, 70, false, &TH, t).spans);
        line(c);

        label("volume");
        for v in [0u8, 25, 50, 75, 100] {
            line(components::volume(10, v, v == 0, &TH, t).spans);
        }
    }
    println!();
}
