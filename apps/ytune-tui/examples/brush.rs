// Prints every "YTune Brush" letter of the TUI icon font, small (one cell) and big (two rows), to
// check them in a real terminal: cargo run --release -p ytune-tui --example brush
#[path = "../src/ui/icons_gen.rs"]
mod icons_gen;
use icons_gen::{BIG_BOTTOM, BIG_TOP, BRUSH_BASE, BRUSH_CHARS};

const ACCENT: &str = "\x1b[38;2;232;120;98m";
const DIM: &str = "\x1b[38;2;130;130;130m";
const RESET: &str = "\x1b[0m";

fn map(text: &str, base: u32) -> String {
    text.chars().map(|c| if BRUSH_CHARS.contains(c) { char::from_u32(base + c as u32).unwrap_or(c) } else { c }).collect()
}

fn big(text: &str) {
    // each big letter is 2 cells: the glyph then a blank cell
    let row = |base| text.chars().map(|c| if c == ' ' { "  ".to_string() } else { format!("{} ", map(&c.to_string(), base)) }).collect::<String>();
    println!("  {ACCENT}{}{RESET}", row(BIG_TOP));
    println!("  {ACCENT}{}{RESET}", row(BIG_BOTTOM));
}

fn main() {
    let chars: Vec<char> = BRUSH_CHARS.chars().collect();
    println!("\n  YTune Brush na fonte da TUI ({} caracteres)\n", chars.len());
    println!("  {DIM}pequena (1 célula), com o caractere normal embaixo{RESET}\n");
    for line in chars.chunks(26) {
        let s: String = line.iter().map(|c| format!("{} ", map(&c.to_string(), BRUSH_BASE))).collect();
        let n: String = line.iter().map(|c| format!("{c} ")).collect();
        println!("  {ACCENT}{s}{RESET}");
        println!("  {DIM}{n}{RESET}\n");
    }
    println!("  {DIM}grande (2 linhas){RESET}\n");
    for line in chars.chunks(20) {
        big(&line.iter().collect::<String>());
        let n: String = line.iter().map(|c| format!("{c} ")).collect();
        println!("  {DIM}{n}{RESET}\n");
    }
    println!("  {DIM}palavras{RESET}\n");
    for w in ["Início", "Configurações", "Ouvir de novo", "Músicas para você", "Biblioteca", "Tocando", "Artistas", "Atualizações"] {
        println!("  {ACCENT}{}{RESET}", map(w, BRUSH_BASE));
    }
    println!();
    for w in ["Ouvir de novo", "Configurações", "Trilha sonora"] {
        big(w);
        println!();
    }
}
