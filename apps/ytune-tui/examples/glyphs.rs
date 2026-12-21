// Gallery of the TUI component pack (src/ui/glyphs.rs) in the three tiers, to check how they look in
// a real terminal and font: cargo run --release -p ytune-tui --example glyphs
#[path = "../src/ui/glyphs.rs"]
mod glyphs;
#[path = "../src/ui/icons_gen.rs"]
mod icons_gen;
use glyphs::*;

const ROLES: [(Role, (u8, u8, u8)); 6] = [
    (Role::Accent, (232, 120, 98)),
    (Role::Accent2, (120, 170, 230)),
    (Role::Fg, (225, 225, 225)),
    (Role::Dim, (120, 120, 120)),
    (Role::Warn, (240, 190, 70)),
    (Role::Ok, (110, 200, 130)),
];

fn c(role: Role, s: &str) -> String {
    let (r, g, b) = ROLES.iter().find(|x| x.0 == role).unwrap().1;
    format!("\x1b[38;2;{r};{g};{b}m{s}\x1b[0m")
}

fn chip(b: &Badge) -> String {
    let (r, g, bl) = ROLES.iter().find(|x| x.0 == b.role).unwrap().1;
    format!("\x1b[48;2;{r};{g};{bl}m\x1b[38;2;20;20;20m {} \x1b[0m", b.text)
}

fn main() {
    let groups: &[(&str, &[(&str, Icon, Role)])] = &[
        ("Transporte", &[("play", PLAY, Role::Accent), ("pause", PAUSE, Role::Accent), ("anterior", PREV, Role::Fg), ("próxima", NEXT, Role::Fg), ("-10s", SEEK_BACK, Role::Dim), ("+10s", SEEK_FWD, Role::Dim), ("stop", STOP, Role::Dim)]),
        ("Alternar", &[("aleatório", SHUFFLE, Role::Accent), ("repetir", REPEAT, Role::Accent), ("curtir", LIKE, Role::Accent), ("não curtido", LIKE_OFF, Role::Dim), ("não gostei", DISLIKE, Role::Dim)]),
        ("Volume", &[("mudo", VOL_MUTE, Role::Dim), ("baixo", VOL_LOW, Role::Fg), ("alto", VOL_HIGH, Role::Fg)]),
        ("Tipos (decalques)", &[("música", SONG, Role::Accent), ("vídeo", VIDEO, Role::Accent), ("álbum", ALBUM, Role::Accent2), ("playlist", PLAYLIST, Role::Accent2), ("artista", ARTIST, Role::Fg), ("podcast", PODCAST, Role::Dim), ("rádio", RADIO, Role::Accent)]),
        ("Navegação", &[("início", HOME, Role::Fg), ("buscar", SEARCH, Role::Fg), ("biblioteca", LIBRARY, Role::Fg), ("fila", QUEUE, Role::Fg), ("letra", LYRICS, Role::Fg), ("config", SETTINGS, Role::Fg), ("voltar", BACK, Role::Dim), ("conta", ACCOUNT, Role::Fg), ("entrar", SIGN_IN, Role::Ok), ("sair", SIGN_OUT, Role::Dim)]),
        ("Ações", &[("adicionar", ADD, Role::Ok), ("remover", REMOVE, Role::Warn), ("ok", CHECK, Role::Ok), ("link", LINK, Role::Fg), ("duração", CLOCK, Role::Dim), ("ponto", DOT, Role::Dim), ("abrir", CHEVRON, Role::Dim)]),
        ("Anúncio", &[("anúncio", AD, Role::Warn), ("pular", SKIP, Role::Warn)]),
    ];
    let tiers = [(Tier::Lite, "YTune Icons"), (Tier::Unicode, "Unicode"), (Tier::Ascii, "ASCII")];
    println!("\n  {}", c(Role::Fg, "YTune TUI · pacote de componentes"));
    println!("  {}\n", c(Role::Dim, "colunas: YTune Icons | Unicode | ASCII  (quadrados na 1ª coluna = rode ytune-tui --install-icons)"));
    for (g, items) in groups {
        println!("  {}", c(Role::Dim, &format!("── {g} ")));
        for (name, ic, role) in *items {
            let cols: Vec<String> = tiers.iter().map(|(t, _)| c(*role, ic.get(*t))).collect();
            println!("    {}   {}   {}    {}", cols[0], cols[1], cols[2], c(Role::Dim, name));
        }
        println!();
    }
    for (t, tn) in tiers {
        println!("  {}", c(Role::Dim, &format!("── composição · {tn} ")));
        // list rows
        let rows = [("song", "Instant Crush", "Daft Punk", "5:38"), ("album", "Random Access Memories", "Daft Punk · 2013", ""), ("playlist", "Daft Punk Mix", "42 músicas", ""), ("artist", "Daft Punk", "12 mi ouvintes", ""), ("video", "Get Lucky (Official Video)", "Daft Punk", "4:08")];
        for (i, (k, title, sub, d)) in rows.iter().enumerate() {
            let (ic, role) = kind_icon(k);
            let lead = if i == 0 { c(Role::Accent, equalizer(2, t)) } else { "   ".into() };
            let tt = if i == 0 { c(Role::Accent, title) } else { c(Role::Fg, title) };
            let ex = if i == 4 { format!(" {}", chip(&explicit_badge())) } else { String::new() };
            println!("    {lead} {}  {:<28}{ex} {:<20} {}", c(role, ic.get(t)), tt, c(Role::Dim, sub), c(Role::Dim, d));
        }
        // compact now-playing strip
        let (a, k, b) = progress(24, 0.4, t);
        let (von, voff) = meter(6, 70, t);
        let (rep, rs, rr) = repeat_label(1);
        println!(
            "\n    {} {} {}   {} {}{} {} {}   1:38 {}{}{} 5:38   {} {}{}",
            c(Role::Fg, PREV.get(t)), c(Role::Accent, PAUSE.get(t)), c(Role::Fg, NEXT.get(t)),
            c(Role::Accent, LIKE.get(t)), c(rr, rep.get(t)), c(rr, rs), c(Role::Dim, SHUFFLE.get(t)), c(Role::Dim, spinner(3, t)),
            c(Role::Accent, &a), c(Role::Accent, &k), c(Role::Dim, &b),
            c(Role::Fg, volume_icon(70, false).get(t)), c(Role::Accent, &von), c(Role::Dim, &voff),
        );
        println!("    {}  {}  {}\n", chip(&ad_badge(t, Some(12), false)), chip(&ad_badge(t, None, true)), chip(&explicit_badge()));
    }
}
