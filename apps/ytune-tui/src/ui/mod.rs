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
mod setup_view;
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
/// draws with it (State::lite_auto, from fontsetup at startup), else Unicode.
pub fn tier(st: &State) -> glyphs::Tier {
    match st.cfg.icons.as_str() {
        "lite" => glyphs::Tier::Lite,
        "ascii" => glyphs::Tier::Ascii,
        "unicode" => glyphs::Tier::Unicode,
        _ if st.force_unicode => glyphs::Tier::Unicode,
        _ if st.lite_auto => glyphs::Tier::Lite,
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
    // panels without frames: the side ones (nav, Tocando strip, Fila / Letra) on a lighter tone,
    // the centre (and the big Now Playing) open on the background. Focus shows in the title colour.
    let side = match which {
        Focus::Nav | Focus::Queue | Focus::Lyrics => true,
        Focus::Now => st.view != crate::app::View::Now,
        Focus::Main => false,
    };
    let tone = if side { th.side } else { th.bg };
    f.render_widget(Block::default().style(Style::default().bg(tone).fg(th.fg)), r);
    let tr_ = Rect { x: r.x + 1, y: r.y, width: r.width.saturating_sub(2), height: 1 };
    let tw = title.width() as u16;
    if r.width > 4 {
        f.render_widget(Paragraph::new(title), tr_);
    }
    let mut cw = 0;
    if let Some(c) = counter.filter(|c| (c.width() as u16 + 6) < r.width) {
        cw = c.width() as u16 + 1;
        let style = if focused { Style::default().fg(th.accent) } else { Style::default().fg(th.dim) };
        put(f, Rect { x: r.right().saturating_sub(cw + 1), width: cw, ..tr_ }, Paragraph::new(Span::styled(format!("{c} "), style)));
    }
    // the title reads as a header: a fading dashed rule after it, up to the counter
    let dx = tr_.x + tw + 1;
    let dw = r.right().saturating_sub(cw + 2).saturating_sub(dx) as usize;
    if dw > 2 && tw > 0 {
        put(f, Rect { x: dx, width: dw as u16, ..tr_ }, Paragraph::new(Line::from(components::divider(dw, th, tier(st)).spans)));
    }
    // a dim vertical hairline where a side panel meets the centre: the nav's right edge, the
    // Fila / Letra panel's left edge
    let hair = |f: &mut Frame, x: u16| {
        let c = components::mix(tone, th.fg, 0.28);
        for y in r.top()..r.bottom() {
            if let Some(cell) = f.buffer_mut().cell_mut((x, y)) {
                cell.set_symbol("│").set_fg(c);
            }
        }
    };
    match which {
        Focus::Nav => hair(f, r.right().saturating_sub(1)),
        Focus::Queue | Focus::Lyrics => hair(f, r.x),
        _ => {}
    }
    // content: under the title; the centre gets 2 cells of margin on each side, side panels 1
    let m = if side { 1 } else { 2 };
    Rect { x: r.x + m, y: r.y + 1, width: r.width.saturating_sub(2 * m), height: r.height.saturating_sub(1) }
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

    if st.setup.is_some() {
        setup_view::draw(f, area, st, &th);
        if let Some(g) = &st.gfx {
            g.end_frame(f.buffer_mut());
        }
        return;
    }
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
        Overlay::Together(sel) => together(f, area, st, &th, *sel),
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

/// Footer hints for the focused area: (keys, icon of what they do), drawn as keycaps + icons.
pub fn footer_hints(st: &State) -> Vec<(&'static str, glyphs::Icon)> {
    use glyphs::*;
    // "?" (help) needs no icon
    const NONE: Icon = Icon { lite: "", uni: "", ascii: "" };
    match st.focus {
        Focus::Now if st.view == View::Browse => vec![("Enter", EXPAND), ("Space", PLAY), ("Up Down", VOL_HIGH), ("?", NONE)],
        Focus::Now => vec![("Space", PLAY), ("Tab", SWAP), ("b", BACK), ("?", NONE)],
        Focus::Queue => vec![("Enter", PLAY), ("d", REMOVE), ("J K", QUEUE), ("L", LYRICS), ("b", BACK)],
        Focus::Lyrics => vec![("j k", LYRICS), ("Enter", CHECK), ("L", QUEUE), ("b", BACK)],
        Focus::Main if st.search.editing && st.pages.is_empty() => vec![("Enter", SEARCH), ("Tab", SWAP), ("Esc", BACK)],
        Focus::Main if st.has_track() => vec![("Enter", PLAY), ("o", EXPAND), ("/", SEARCH), ("Tab", SWAP), ("?", NONE)],
        Focus::Nav => vec![("Enter", CHEVRON), ("Tab", SWAP), ("?", NONE)],
        Focus::Main => vec![("Enter", PLAY), ("/", SEARCH), ("Tab", SWAP), ("?", NONE)],
    }
}

/// Status line: a small mode icon only outside the normal mode (⌕ typing a search, : the palette,
/// ? the help), then a toast or the context's key hints as dim keycaps + icons, like a console UI.
fn footer(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    if r.width == 0 || r.height == 0 {
        return;
    }
    use ytune_core::i18n::tr;
    let t = tier(st);
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1u16;
    let mode = match &st.overlay {
        Overlay::Palette(..) => Some(components::key(":", th.accent, t)),
        Overlay::Help(_) => Some(components::key("?", th.accent, t)),
        Overlay::None if st.search.editing && st.focus == Focus::Main && st.pages.is_empty() => {
            let mut p = components::key("/", th.accent, t);
            p.spans.push(Span::styled(format!(" {}", glyphs::SEARCH.get(t)), Style::default().fg(th.accent)));
            p.width += 2;
            Some(p)
        }
        _ => None,
    };
    if let Some(p) = mode {
        used += p.width + 2;
        spans.extend(p.spans);
        spans.push(Span::raw("  "));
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
    // in a listen-together room: its code stays in sight (":together" opens the panel)
    if st.together.in_room() && !st.together.code.is_empty() {
        let j = ytune_core::i18n::trf("junto: {}", &[st.together.code.as_str()]);
        right = if right.is_empty() { j } else { format!("{right}  {j}") };
    }
    let rw = if right.is_empty() { 0 } else { right.width() as u16 + 2 };
    let lw = r.width.saturating_sub(rw);
    // a newer release: a clickable "install" button stays on the line until it is installed
    if let Some(v) = &st.update_ready {
        let label = format!(" {} ", ytune_core::i18n::trf("Instalar {}", &[v]));
        let w = label.width() as u16;
        if used + w + 2 <= lw {
            st.hits.borrow_mut().buttons.push((Rect { x: r.x + used, y: r.y, width: w, height: 1 }, crate::input::keymap::Action::Command("update".into())));
            spans.push(Span::styled(label, Style::default().fg(th.ink).bg(th.accent).add_modifier(Modifier::BOLD)));
            spans.push(Span::raw("  "));
            used += w + 2;
        }
    }
    match &st.toast {
        Some((msg, _)) => {
            let text = fit(&crate::model::clean_text(msg), lw.saturating_sub(used) as usize);
            spans.push(Span::styled(text, Style::default().fg(th.accent).add_modifier(Modifier::BOLD)));
        }
        None => {
            // whole hints only: the ones that do not fit are left out
            for (k, ic) in footer_hints(st) {
                let p = components::hint(k, ic, th.dim, t);
                if used + p.width + 2 > lw {
                    break;
                }
                used += p.width + 2;
                spans.extend(p.spans);
                spans.push(Span::raw("  "));
            }
        }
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
    let t = tier(st);
    let click = ytune_core::i18n::tr("clique");
    let lines: Vec<Line> = rows
        .iter()
        .skip(scroll.min(rows.len().saturating_sub(1)))
        .map(|(k, d)| {
            // the keys as keycaps (the "clique" row is a word, not a key)
            let mut spans = vec![];
            let mut used = 0usize;
            if *k == click {
                spans.push(Span::styled(k.clone(), Style::default().fg(th.accent)));
                used = k.width();
            } else {
                for (n, key) in k.split(", ").enumerate() {
                    let p = components::key(key, th.accent, t);
                    if used + p.width as usize + 1 > kw {
                        break;
                    }
                    if n > 0 {
                        spans.push(Span::raw(" "));
                        used += 1;
                    }
                    used += p.width as usize;
                    spans.extend(p.spans);
                }
            }
            spans.push(Span::raw(" ".repeat(kw.saturating_sub(used))));
            spans.push(Span::styled(d.clone(), Style::default().fg(th.fg)));
            Line::from(spans)
        })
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
        let style = if i == sel { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.fg) };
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

/// "Ouvir junto": status, the room code, members, the host's suggestions and the keys.
fn together(f: &mut Frame, area: Rect, st: &State, th: &Theme, sel: usize) {
    use ytune_core::i18n::tr;
    let t = &st.together;
    let tier = tier(st);
    let mut lines = vec![Line::from(Span::styled(t.status_line(), Style::default().fg(th.dim)))];
    if t.in_room() {
        lines.push(Line::raw(""));
        let code = if t.code.is_empty() { "······".to_string() } else { t.code.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" ") };
        lines.push(Line::from(vec![
            Span::styled(format!("{}  ", tr("Código")), Style::default().fg(th.dim)),
            Span::styled(code, Style::default().fg(th.accent).add_modifier(Modifier::BOLD)),
        ]));
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(tr("Na sala"), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))));
        for (name, host) in &t.members {
            lines.push(Line::from(format!("  {}", crate::app::together::Together::member_label(name, *host))));
        }
        if t.host() {
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(tr("Sugestões"), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))));
            if t.suggestions.is_empty() {
                lines.push(Line::from(Span::styled(format!("  {}", tr("Nenhuma sugestão ainda")), Style::default().fg(th.dim))));
            }
            for (i, (from, vid, title)) in t.suggestions.iter().enumerate() {
                let title = if title.is_empty() { vid.as_str() } else { title.as_str() };
                let style = if i == sel { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.fg) };
                let from = if from.is_empty() { tr("Sem nome") } else { from.clone() };
                lines.push(Line::from(vec![Span::styled(format!(" {} ", crate::model::clean_text(title)), style), Span::styled(format!("  {from}"), Style::default().fg(th.dim))]));
            }
        }
    }
    lines.push(Line::raw(""));
    let mut keys = vec![];
    for (i, (k, what)) in st.together_hints().into_iter().enumerate() {
        if i > 0 {
            keys.push(Span::raw("  "));
        }
        keys.extend(components::key(k, th.accent, tier).spans);
        keys.push(Span::styled(format!(" {what}"), Style::default().fg(th.dim)));
    }
    lines.push(Line::from(keys));
    // the key line may wrap on a narrow terminal: one spare row
    let h = lines.len() as u16 + 3;
    let r = centered(area, 76, h);
    let inner = boxed(f, r, &tr("Ouvir junto"), th);
    f.render_widget(Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }), inner);
}

fn confirm(f: &mut Frame, area: Rect, msg: &str, th: &Theme) {
    let w = (msg.width() as u16 + 4).min(area.width.saturating_sub(2));
    let r = centered(area, w, 3);
    let inner = boxed(f, r, "YTune", th);
    f.render_widget(Paragraph::new(msg.to_string()), inner);
}
