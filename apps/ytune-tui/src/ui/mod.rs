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
mod folders_view;
pub mod gfx;
pub mod glyphs;
pub mod icons_gen;
mod save_view;
mod settings_view;
mod setup_view;
mod together_view;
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

/// Translations of en, es, de, fr, it, zh_CN, ja: the desktop app's catalog, then the TUI's own strings
/// (translations/<lang>.po), which win where both have an entry.
pub const CATALOGS: [&str; 7] = [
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
    concat!(include_str!("../../../ytune/translations/zh_CN/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/zh_CN.po")),
    concat!(include_str!("../../../ytune/translations/ja/LC_MESSAGES/ytune-lite.po"), "
", include_str!("../../translations/ja.po")),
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
        Overlay::Pick(p) => pick(f, area, p, &th),
        Overlay::Save(s) => save_view::draw(f, area, st, s, &th),
        Overlay::News(v) => news_view(f, area, v, st, &th),
        Overlay::ExtConfirm(a) => confirm_lines(f, area, &a.lines(), &th),
        Overlay::Folders(b) => folders_view::draw(f, area, st, b, &th),
        Overlay::ConfirmRemoveFolder(i) => {
            let name = st.cfg.local_dirs.get(*i).map(|d| crate::app::folders::folder_name(d)).unwrap_or_default();
            let lines = [
                ytune_core::i18n::trf("Remover a pasta {} da lista?", &[&name]),
                ytune_core::i18n::tr("As músicas continuam no computador, nada é apagado."),
                ytune_core::i18n::tr("(y/n)"),
            ];
            confirm_lines(f, area, &lines, &th)
        }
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
        Focus::Queue => vec![("Enter", PLAY), ("d", REMOVE), ("J K", QUEUE), ("S", PLAYLIST), ("L", LYRICS), ("b", BACK)],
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
    // in a listen-together room: its code stays in sight (":together" opens its screen)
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
    // clicking the volume % types it: right after the key that does the same
    let vol_click = (ytune_core::i18n::tr("clique"), ytune_core::i18n::tr("no % do volume: digitar o valor (Enter aplica, Esc cancela)"));
    let vol_edit = crate::input::keymap::Action::VolEdit.describe();
    match rows.iter().position(|(_, d)| *d == vol_edit) {
        Some(i) => rows.insert(i + 1, vol_click),
        None => rows.push(vol_click),
    }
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

/// Listen together, host in "requests" mode: the title, then the two choices.
fn pick(f: &mut Frame, area: Rect, p: &crate::app::together::Pick, th: &Theme) {
    use ytune_core::i18n::tr;
    let title = if p.title.is_empty() { tr("Ouvir junto") } else { p.title.clone() };
    let mut opts: Vec<String> = p.choices().into_iter().map(|(k, _, l)| format!("{k}  {l}")).collect();
    opts.push(format!("Esc  {}", tr("cancelar")));
    let w = opts.iter().map(|o| o.width()).chain([title.width()]).max().unwrap_or(10) as u16 + 4;
    let r = centered(area, w.min(area.width.saturating_sub(2)), opts.len() as u16 + 4);
    let inner = boxed(f, r, "YTune", th);
    let inner_w = inner.width as usize;
    let mut lines = vec![Line::from(Span::styled(fit(&title, inner_w), Style::default().fg(th.fg).add_modifier(Modifier::BOLD)))];
    for o in opts {
        lines.push(Line::from(Span::styled(o, Style::default().fg(th.accent))));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// "Novidades": every entry in one timeline, newest first. Each version gets a dot on the rail with
/// its version and date, then its title, paragraphs, bullets and pictures. Pictures are half blocks
/// (the terminal's graphics protocol is not drawn under an overlay), GIFs step their frames, and
/// "[imagem: alt]" stands in while one downloads. The keys sit at the bottom.
fn news_view(f: &mut Frame, area: Rect, v: &crate::app::news::NewsView, st: &State, th: &Theme) {
    use ytune_core::i18n::tr;
    let r = centered(area, 72, area.height.saturating_sub(4).max(8));
    let inner = boxed(f, r, &tr("Novidades"), th);
    if v.entries.is_empty() {
        let lines = vec![
            Line::from(Span::styled(tr("Não foi possível carregar as novidades"), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))),
            Line::from(""),
            Line::from(Span::styled(ytune_core::news::RELEASES_URL, Style::default().fg(th.accent))),
            Line::from(""),
            Line::from(Span::styled(tr("Esc fecha"), Style::default().fg(th.dim))),
        ];
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }
    if inner.width < 8 || inner.height < 3 {
        return;
    }
    // a cell's shape in pixels: the font with a graphics protocol, two half-block pixels without
    let cell = match &st.gfx {
        Some(g) => Some(g.font_size()).filter(|f| f.0 > 0 && f.1 > 0).unwrap_or(crate::model::DEFAULT_CELL),
        None => (1, 2),
    };
    let (lines, pics) = news_lines(&v.entries, inner.width.saturating_sub(2) as usize, &st.news_pics, cell, th);
    let body = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), height: inner.height - 2, ..inner };
    let max = lines.len().saturating_sub(body.height as usize);
    v.max_scroll.set(max);
    let top = v.scroll.min(max);
    f.render_widget(Paragraph::new(lines.into_iter().skip(top).take(body.height as usize).collect::<Vec<_>>()), body);
    // the pictures over the blank lines kept for them, the visible rows only
    let t_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    for (line, cols, rows, np) in pics {
        let pic = &np.pic;
        let delays: Vec<u32> = pic.frames.iter().map(|f| f.1).collect();
        if let Some(g) = &st.gfx {
            // each frame is a new image to send: no faster than every 150 ms
            let want = ytune_core::news::frame_at(&delays, t_ms / 150 * 150);
            let full = gfx::Cut { x: body.x + 2, y: body.y as i32 + line as i32 - top as i32, w: cols, h: rows };
            let base = pic_url(&st.news_pics, &np);
            let n = np.squares.len();
            let url = |i: usize| format!("news:{base}#{i}");
            // every frame is encoded ahead; until the wanted one is ready, the last ready frame
            // before it stays on screen (a frame not ready would leave the cells blank: a flash)
            for i in 0..n {
                g.prepare(f, full, body, &url(i), &np.squares[i], true);
            }
            let shown = (0..n).map(|k| (want + n - k) % n).find(|&i| g.ready(f, full, body, &url(i), &np.squares[i], true)).unwrap_or(want);
            g.draw_clipped(f, full, body, &url(shown), "news-pic", &np.squares[shown], true);
            continue;
        }
        let frame = &pic.frames[ytune_core::news::frame_at(&delays, t_ms)].0;
        for r in 0..rows {
            let l = line + r as usize;
            if l < top || l >= top + body.height as usize {
                continue;
            }
            let y = body.y + (l - top) as u16;
            news_pic_row(f.buffer_mut(), body.x + 2, y, cols, rows, r, &pic, frame, st.theme.truecolor);
        }
    }
    let mut hint = vec![];
    if max > 0 {
        hint.push(tr("↑/↓ rolam"));
    }
    hint.push(tr("Esc fecha"));
    let foot = Rect { y: inner.y + inner.height - 1, height: 1, ..body };
    f.render_widget(Paragraph::new(Line::from(Span::styled(fit(&hint.join("  ·  "), foot.width as usize), Style::default().fg(th.dim)))), foot);
}

/// One row of a half-block picture `cols` x `rows` cells: cell row `r`, two pixel rows each.
#[allow(clippy::too_many_arguments)]
fn news_pic_row(buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, cols: u16, rows: u16, r: u16, pic: &ytune_core::news::Picture, rgba: &[u8], truecolor: bool) {
    let (pw, ph) = (pic.width as usize, pic.height as usize);
    let (w, h) = (cols as usize, rows as usize * 2);
    let px = |cx: usize, cy: usize| -> ratatui::style::Color {
        let (x0, x1) = (cx * pw / w, ((cx + 1) * pw / w).max(cx * pw / w + 1).min(pw));
        let (y0, y1) = (cy * ph / h, ((cy + 1) * ph / h).max(cy * ph / h + 1).min(ph));
        let (mut s, mut n) = ([0u32; 3], 0u32);
        for yy in y0..y1 {
            for xx in x0..x1 {
                let i = (yy * pw + xx) * 4;
                if let Some(p) = rgba.get(i..i + 3) {
                    s[0] += p[0] as u32;
                    s[1] += p[1] as u32;
                    s[2] += p[2] as u32;
                    n += 1;
                }
            }
        }
        let n = n.max(1);
        let c = [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8];
        if truecolor {
            ratatui::style::Color::Rgb(c[0], c[1], c[2])
        } else {
            let q = |v: u8| ((v as u16 * 5 + 127) / 255) as u8;
            ratatui::style::Color::Indexed(16 + 36 * q(c[0]) + 6 * q(c[1]) + q(c[2]))
        }
    };
    for cx in 0..cols {
        if let Some(cell) = buf.cell_mut((x + cx, y)) {
            cell.set_char('▀').set_fg(px(cx as usize, r as usize * 2)).set_bg(px(cx as usize, r as usize * 2 + 1));
        }
    }
}

/// A picture placed in the timeline: (first line, cols, rows, picture).
type NewsPlaced = (usize, u16, u16, crate::app::news::NewsPic);

/// The URL a downloaded picture came from (its key in `pics`).
fn pic_url(pics: &std::collections::HashMap<String, Option<crate::app::news::NewsPic>>, np: &crate::app::news::NewsPic) -> String {
    pics.iter().find(|(_, p)| p.as_ref().is_some_and(|p| std::sync::Arc::ptr_eq(&p.pic, &np.pic))).map(|(u, _)| u.clone()).unwrap_or_default()
}

/// The timeline's lines, `w` columns wide: "● 0.2.6  2026-12-15" on the rail, then the entry
/// indented behind "│ " (the rail runs down to the last entry). Downloaded pictures get blank lines,
/// drawn over afterwards (the second value).
fn news_lines(
    entries: &[ytune_core::news::Entry],
    w: usize,
    pics: &std::collections::HashMap<String, Option<crate::app::news::NewsPic>>,
    cell: (u16, u16),
    th: &Theme,
) -> (Vec<Line<'static>>, Vec<NewsPlaced>) {
    use ytune_core::i18n::{tr, trf};
    use ytune_core::news::Block as B;
    let fg = Style::default().fg(th.fg);
    let rail = Style::default().fg(th.dim);
    let w = w.saturating_sub(2);
    let mut lines: Vec<Line> = vec![];
    let mut placed: Vec<NewsPlaced> = vec![];
    for (n, e) in entries.iter().enumerate() {
        let last = n + 1 == entries.len();
        let bar = move || Span::styled(if last { "  " } else { "│ " }, rail);
        let dot = Style::default().fg(th.accent).add_modifier(Modifier::BOLD);
        let mut head = vec![Span::styled(if n == 0 { "● " } else { "○ " }, dot), Span::styled(e.version.clone(), dot)];
        if !e.date.is_empty() {
            head.push(Span::styled(format!("  {}", e.date), rail));
        }
        lines.push(Line::from(head));
        for l in views::wrap(&e.title, w) {
            lines.push(Line::from(vec![bar(), Span::styled(l, fg.add_modifier(Modifier::BOLD))]));
        }
        let mut prev_item = false;
        for b in &e.blocks {
            // bullets sit together; anything else gets a blank line before it
            let item = matches!(b, B::Item(_));
            if !(item && prev_item) {
                lines.push(Line::from(bar()));
            }
            prev_item = item;
            match b {
                B::Text(t) => lines.extend(views::wrap(t, w).into_iter().map(|l| Line::from(vec![bar(), Span::styled(l, fg)]))),
                B::Item(t) => {
                    for (i, l) in views::wrap(t, w.saturating_sub(2)).into_iter().enumerate() {
                        let mark = if i == 0 { Span::styled("• ", Style::default().fg(th.accent)) } else { Span::raw("  ") };
                        lines.push(Line::from(vec![bar(), mark, Span::styled(l, fg)]));
                    }
                }
                B::Image { url, .. } if pics.get(url).is_some_and(|p| p.as_ref().is_some_and(|p| p.pic.width > 0 && !p.pic.frames.is_empty())) => {
                    let np = pics[url].clone().unwrap();
                    let p = &np.pic;
                    let (fw, fh) = (cell.0.max(1) as u32, cell.1.max(1) as u32);
                    // as wide as the text (never wider than the picture's own pixels), at most 16 rows
                    let mut cols = (w as u32).min(p.width / fw).max(1);
                    let mut rows = (cols * fw * p.height).div_ceil(p.width * fh).max(1);
                    if rows > 16 {
                        rows = 16;
                        cols = (rows * fh * p.width / (p.height.max(1) * fw)).clamp(1, w as u32);
                    }
                    placed.push((lines.len(), cols as u16, rows as u16, np.clone()));
                    for _ in 0..rows {
                        lines.push(Line::from(bar()));
                    }
                }
                B::Image { alt, .. } => {
                    let t = if alt.is_empty() { tr("[imagem]") } else { trf("[imagem: {}]", &[alt]) };
                    lines.extend(views::wrap(&t, w).into_iter().map(|l| Line::from(vec![bar(), Span::styled(l, rail)])));
                }
            }
        }
        if !last {
            lines.push(Line::from(bar()));
            lines.push(Line::from(bar()));
        }
    }
    (lines, placed)
}

/// A confirmation of several lines (Extensões: what an install asks for).
fn confirm_lines(f: &mut Frame, area: Rect, lines: &[String], th: &Theme) {
    let w = (lines.iter().map(|l| l.width()).max().unwrap_or(0) as u16 + 4).min(area.width.saturating_sub(2));
    let r = centered(area, w, lines.len() as u16 + 2);
    let inner = boxed(f, r, "YTune", th);
    let text: Vec<Line> = lines.iter().map(|l| Line::from(l.clone())).collect();
    f.render_widget(Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: false }), inner);
}

fn confirm(f: &mut Frame, area: Rect, msg: &str, th: &Theme) {
    let w = (msg.width() as u16 + 4).min(area.width.saturating_sub(2));
    let r = centered(area, w, 3);
    let inner = boxed(f, r, "YTune", th);
    f.render_widget(Paragraph::new(msg.to_string()), inner);
}
