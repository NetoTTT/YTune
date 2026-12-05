// Drawing: view(&State) -> frame. Immediate mode; ratatui diffs the buffer, so only changed cells
// reach the terminal. Clickable areas are recorded in State::hits for the mouse.
//
// Layout (file-manager style): every area is a bordered panel with its title in the top border; the
// focused one has an accent border.
//   wide (>= 120 cols):  [YTune nav | center content] + [Fila | Letra] on the left, Tocando on the right
//   medium (80..120):    same, narrower; Letra hidden unless toggled (L)
//   narrow (< 80):       the focused panel full-size + a one-line now-playing strip
// and a footer status line (mode, hints, toasts) at the bottom.
pub mod components;
pub mod cover;
pub mod gfx;
pub mod glyphs;
pub mod icons_gen;
mod settings_view;
pub mod theme;
mod views;

use crate::app::{Focus, Hits, LayoutMode, Overlay, PlayerState, State, View};
use crate::input::commands;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Widget};
use ratatui::Frame;
use theme::Theme;
use unicode_width::UnicodeWidthStr;

/// Translations of en, es, de, fr, it: the desktop app's catalog, then the TUI's own strings
/// (translations/<lang>.po), which win where both have an entry.
pub const CATALOGS: [&str; 5] = [
    concat!(include_str!("../../../ytune/translations/en/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/en.po")),
    concat!(include_str!("../../../ytune/translations/es/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/es.po")),
    concat!(include_str!("../../../ytune/translations/de/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/de.po")),
    concat!(include_str!("../../../ytune/translations/fr/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/fr.po")),
    concat!(include_str!("../../../ytune/translations/it/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/it.po")),
];

/// Cuts `s` to `w` columns (with an ellipsis), after making emoji safe (model::clean_text). Whole
/// grapheme clusters only: a wide (CJK, emoji) one never splits at the edge, the result is then one
/// column short (callers pad).
pub fn fit(s: &str, w: usize) -> String {
    crate::model::cut_clusters(&crate::model::clean_text(s), w, true)
}

/// `s` padded with spaces to exactly `w` columns.
pub fn pad(s: &str, w: usize) -> String {
    let s = fit(s, w);
    let n = w.saturating_sub(s.width());
    s + &" ".repeat(n)
}

#[cfg(test)]
pub fn wrap_for_test(s: &str, w: usize) -> Vec<String> {
    views::wrap(s, w)
}

/// Icon tier from `icons` in tui.toml. "auto" = Lite when the icon font is installed and the terminal
/// draws with it (icons_install::lite_active), else Unicode. Tests never probe the machine.
pub fn tier(st: &State) -> glyphs::Tier {
    match st.cfg.icons.as_str() {
        "lite" => glyphs::Tier::Lite,
        "ascii" => glyphs::Tier::Ascii,
        "unicode" => glyphs::Tier::Unicode,
        _ if !cfg!(test) && crate::icons_install::lite_active() => glyphs::Tier::Lite,
        _ => glyphs::Tier::Unicode,
    }
}

/// Theme colour of a component role.
pub fn role(th: &Theme, r: glyphs::Role) -> ratatui::style::Color {
    use glyphs::Role::*;
    match r {
        Accent | Ok => th.accent,
        Accent2 | Warn => th.accent2,
        Fg => th.fg,
        Dim => th.dim,
    }
}

/// Renders `w` clipped to the frame; nothing when the area is empty (tiny terminals).
pub fn put<W: Widget>(f: &mut Frame, r: Rect, w: W) {
    let r = r.intersection(f.area());
    if r.width > 0 && r.height > 0 {
        f.render_widget(w, r);
    }
}

/// A bordered panel: title in the top border, optional counter ("3/34") in the bottom one, accent
/// border when focused. Records the rect for click-to-focus. Returns the inner area.
pub fn panel(f: &mut Frame, r: Rect, st: &State, th: &Theme, which: Focus, title: Line<'static>, counter: Option<String>) -> Rect {
    let r = r.intersection(f.area());
    if r.width == 0 || r.height == 0 {
        return Rect { width: 0, height: 0, ..r };
    }
    st.hits.borrow_mut().panels.push((r, which));
    let focused = st.focus == which;
    let border = if focused { Style::default().fg(th.accent) } else { Style::default().fg(th.dim) };
    let mut b = Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(border).style(Style::default().bg(th.bg).fg(th.fg));
    if r.width > 4 {
        b = b.title(title);
    }
    if let Some(c) = counter.filter(|c| (c.width() as u16 + 6) < r.width) {
        b = b.title_bottom(Line::from(Span::styled(format!(" {c} "), border)).right_aligned());
    }
    let inner = b.inner(r);
    f.render_widget(b, r);
    inner
}

/// Panel title text: accent + bold when focused.
pub fn title_style(st: &State, th: &Theme, which: Focus) -> Style {
    if st.focus == which {
        Style::default().fg(th.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(th.fg).add_modifier(Modifier::BOLD)
    }
}

pub fn draw(f: &mut Frame, st: &State) {
    let th = st.theme.theme();
    let area = f.area();
    *st.hits.borrow_mut() = Hits::default();
    if let Some(g) = &st.gfx {
        g.begin();
    }
    f.render_widget(Block::default().style(Style::default().bg(th.bg).fg(th.fg)), area);

    let [body, foot] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    match st.view {
        View::Browse => browse(f, body, st, &th, st.layout_mode()),
        View::Now => now_view(f, body, st, &th, st.layout_mode()),
    }
    footer(f, foot, st, &th);
    match &st.overlay {
        Overlay::None => {}
        Overlay::Help(scroll) => help(f, area, st, &th, *scroll),
        Overlay::Palette(inp, sel) => palette(f, area, &inp.text, inp.cursor, *sel, &th),
        Overlay::ConfirmQuit => confirm(f, area, &ytune_core::i18n::tr("Há música tocando. Sair? (y/n)"), &th),
        Overlay::ConfirmLogout => confirm(f, area, &ytune_core::i18n::tr("Sair do YouTube Music? Isso também sai do app de desktop. (y/n)"), &th),
    }
    fill_wide_continuations(f.buffer_mut());
    plain_brush(f.buffer_mut());
    if let Some(g) = &st.gfx {
        g.end_frame(f.buffer_mut());
    }
}

/// Brush / big title letters (the icon font's U+F2100..U+F27FF) are drawn without bold, italic or
/// dim: Windows Terminal synthesises those on the fallback font and smears the letters. Emphasis
/// on them is the colour alone.
pub fn plain_brush(buf: &mut ratatui::buffer::Buffer) {
    use ratatui::style::Modifier;
    for c in buf.content.iter_mut() {
        if c.symbol().chars().any(|ch| (0xF2100..=0xF27FF).contains(&(ch as u32))) {
            c.modifier.remove(Modifier::BOLD | Modifier::ITALIC | Modifier::DIM);
        }
    }
}

/// ratatui resets the cell hidden behind a 2-cell grapheme (emoji, CJK) to the default style; give it
/// the wide cell's colours so a pill's fill (or the selection) has no hole if the terminal paints it.
pub fn fill_wide_continuations(buf: &mut ratatui::buffer::Buffer) {
    let a = buf.area;
    for y in a.top()..a.bottom() {
        let mut x = a.left();
        while x < a.right() {
            let w = buf[(x, y)].symbol().width().max(1) as u16;
            let (fg, bg) = (buf[(x, y)].fg, buf[(x, y)].bg);
            for k in 1..w {
                if x + k < a.right() {
                    buf[(x + k, y)].set_fg(fg).set_bg(bg);
                }
            }
            x += w;
        }
    }
}

/// Browse (states A and B): nav + center, the compact Tocando strip under them while a track is loaded.
fn browse(f: &mut Frame, r: Rect, st: &State, th: &Theme, mode: LayoutMode) {
    let strip_h = match (st.has_track(), mode) {
        (false, _) => 0,
        (true, LayoutMode::Narrow) => 2,
        (true, _) => 5,
    };
    let strip_h = if r.height >= strip_h + 3 { strip_h } else { 0 };
    let [top, strip] = Layout::vertical([Constraint::Min(0), Constraint::Length(strip_h)]).areas(r);
    if mode == LayoutMode::Narrow {
        // one panel at a time
        if st.focus == Focus::Nav {
            views::nav(f, top, st, th);
        } else {
            views::main_panel(f, top, st, th);
        }
    } else if st.panel_visible(Focus::Nav) {
        let nav_w = if mode == LayoutMode::Wide { 24 } else { 18 };
        let [n, m] = Layout::horizontal([Constraint::Length(nav_w), Constraint::Min(0)]).areas(top);
        views::nav(f, n, st, th);
        views::main_panel(f, m, st, th);
    } else {
        views::main_panel(f, top, st, th);
    }
    match strip_h {
        0 => {}
        2 => views::now_strip(f, strip, st, th),
        _ => views::now_compact(f, strip, st, th),
    }
}

/// Now Playing (state C): big player on the left, one Fila/Letra panel on the right. Narrow: the
/// compact player on top of the Fila/Letra panel.
fn now_view(f: &mut Frame, r: Rect, st: &State, th: &Theme, mode: LayoutMode) {
    if mode == LayoutMode::Narrow {
        let head_h = if r.height >= 10 { 5 } else { 0 };
        let [head, side] = Layout::vertical([Constraint::Length(head_h), Constraint::Min(0)]).areas(r);
        if head_h > 0 {
            views::now_compact(f, head, st, th);
        }
        views::side(f, side, st, th);
        return;
    }
    let left_pct = if mode == LayoutMode::Wide { 55 } else { 50 };
    let [left, right] = Layout::horizontal([Constraint::Percentage(left_pct), Constraint::Percentage(100 - left_pct)]).areas(r);
    views::now_panel(f, left, st, th);
    views::side(f, right, st, th);
}

fn footer(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    if r.width == 0 || r.height == 0 {
        return;
    }
    use ytune_core::i18n::tr;
    let mode = match &st.overlay {
        Overlay::Palette(..) => tr("COMANDO"),
        Overlay::Help(_) => tr("AJUDA"),
        Overlay::None if st.search.editing && st.focus == Focus::Main && st.pages.is_empty() => tr("BUSCA"),
        _ => "NORMAL".to_string(),
    };
    let mut spans = vec![Span::styled(format!(" {mode} "), Style::default().fg(th.bg).bg(th.accent).add_modifier(Modifier::BOLD))];
    match &st.toast {
        Some((t, _)) => spans.push(Span::styled(format!(" {}", crate::model::clean_text(t)), Style::default().fg(th.accent).add_modifier(Modifier::BOLD))),
        None => {
            let hints = match st.focus {
                Focus::Now if st.view == View::Browse => tr("Enter abrir Tocando · Espaço pausar · ↑↓ volume · ? ajuda"),
                Focus::Now => tr("Espaço pausar · Tab Fila/Letra · b voltar · ? ajuda"),
                Focus::Queue => tr("Enter tocar · d remover · J/K mover · L letra · b voltar"),
                Focus::Lyrics => tr("j/k rolar · Enter seguir · L fila · b voltar"),
                Focus::Main if st.search.editing && st.pages.is_empty() => tr("Enter buscar · Tab filtro · Esc sair"),
                Focus::Main if st.has_track() => tr("Enter tocar · o Tocando · / buscar · Tab painel · ? ajuda"),
                Focus::Nav => tr("Enter abrir · Tab painel · ? ajuda"),
                Focus::Main => tr("Enter tocar · / buscar · Tab painel · ? ajuda"),
            };
            spans.push(Span::styled(format!(" {} · {hints}", st.focus_label()), Style::default().fg(th.dim)));
        }
    }
    let mut right = st.keymap.pending_label();
    let ps = match &st.player {
        PlayerState::Ready => "",
        PlayerState::Starting => "player iniciando…",
        PlayerState::Off => "player desligado",
        PlayerState::BrowseOnly(_) => "só navegação",
    };
    if !ps.is_empty() {
        let ps = tr(ps);
        right = if right.is_empty() { ps } else { format!("{right}  {ps}") };
    }
    let rw = if right.is_empty() { 0 } else { right.width() as u16 + 2 };
    let lw = r.width.saturating_sub(rw);
    let left_text: String = spans.iter().map(|s| s.content.as_ref()).collect();
    if left_text.width() > lw as usize {
        // too long: keep the badge, cut the rest
        let badge_w = spans[0].content.width();
        let rest = fit(spans[1].content.as_ref(), (lw as usize).saturating_sub(badge_w));
        spans[1] = Span::styled(rest, spans[1].style);
    }
    put(f, Rect { width: lw, ..r }, Paragraph::new(Line::from(spans)));
    if rw > 0 && rw < r.width {
        put(f, Rect { x: r.right() - rw, width: rw, ..r }, Paragraph::new(format!(" {right} ")).style(Style::default().fg(th.dim)));
    }
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn boxed(f: &mut Frame, r: Rect, title: &str, th: &Theme) -> Rect {
    f.render_widget(Clear, r);
    let b = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(Span::styled(format!(" {title} "), Style::default().fg(th.accent).add_modifier(Modifier::BOLD)))
        .border_style(Style::default().fg(th.accent))
        .style(Style::default().bg(th.panel).fg(th.fg));
    let inner = b.inner(r);
    f.render_widget(b, r);
    inner
}

fn help(f: &mut Frame, area: Rect, st: &State, th: &Theme, scroll: usize) {
    let r = centered(area, 76, area.height.saturating_sub(4));
    let inner = boxed(f, r, &ytune_core::i18n::tr("Teclas  (qualquer tecla fecha, j/k rolam)"), th);
    let mut rows = vec![
        ("Tab, Shift-Tab".to_string(), ytune_core::i18n::tr("próximo / anterior painel (Tocando: player, Fila, Letra)")),
        (ytune_core::i18n::tr("clique"), ytune_core::i18n::tr("foca um painel; clique duplo toca; a faixa Tocando abre o Tocando")),
        ("Esc, b, 1-3".to_string(), ytune_core::i18n::tr("Tocando: volta a navegar")),
    ];
    rows.extend(st.keymap.help_rows());
    let kw = 28usize;
    let lines: Vec<Line> = rows
        .iter()
        .skip(scroll.min(rows.len().saturating_sub(1)))
        .map(|(k, d)| Line::from(vec![Span::styled(pad(k, kw), Style::default().fg(th.accent)), Span::styled(d.clone(), Style::default().fg(th.fg))]))
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

fn palette(f: &mut Frame, area: Rect, text: &str, cursor: usize, sel: usize, th: &Theme) {
    let m = commands::matches(text);
    let h = (m.len().min(10) + 3) as u16;
    let r = Rect { y: area.y + 2.min(area.height), ..centered(area, 76, h) };
    let r = Rect { height: h.min(area.height.saturating_sub(4)), ..r };
    let inner = boxed(f, r, &ytune_core::i18n::tr("Comando"), th);
    let mut lines = vec![Line::from(vec![Span::styled(":", Style::default().fg(th.accent)), Span::raw(text.to_string())])];
    for (i, c) in m.iter().take(10).enumerate() {
        let style = if i == sel { Style::default().fg(th.bg).bg(th.accent) } else { Style::default().fg(th.fg) };
        lines.push(Line::from(vec![
            Span::styled(pad(&format!(" {} {}", c.0, c.1), 44), style),
            Span::styled(format!(" {}", ytune_core::i18n::tr(c.2)), Style::default().fg(th.dim)),
        ]));
    }
    f.render_widget(Paragraph::new(lines), inner);
    if inner.width > 0 && inner.height > 0 {
        let cx = inner.x + 1 + text.chars().take(cursor).collect::<String>().width() as u16;
        f.set_cursor_position((cx.min(inner.right().saturating_sub(1)), inner.y));
    }
}

fn confirm(f: &mut Frame, area: Rect, msg: &str, th: &Theme) {
    let w = (msg.width() as u16 + 4).min(area.width.saturating_sub(2));
    let r = centered(area, w, 3);
    let inner = boxed(f, r, "YTune", th);
    f.render_widget(Paragraph::new(msg.to_string()), inner);
}
