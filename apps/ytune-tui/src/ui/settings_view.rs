// Configurações page. Sections: a small brush title + a fading dashed divider; rows on a fixed
// grid (label column, then the options from the same column): the chosen option a filled pill
// (level 1), the others plain dim text (level 3) of the same width, an explanation on its own line
// under the options in italic dim (level 4); disabled rows all dim. Then the keyboard shortcuts as
// keycaps, grouped by area (read-only; edit them in tui.toml).
use super::components;
use super::theme::Theme;
use super::{fit, panel, put, tier, title_style};
use crate::app::settings::{current_row, rows, Kind};
use crate::app::{Focus, State};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;
use ytune_core::i18n::tr;

/// Column where the options start (from the panel's inner left edge).
pub const OPTIONS_X: u16 = 30;

enum L {
    Head(String),
    Row(usize),
    Blank,
    Sub(String),
    Keys(Vec<String>, String),
}

pub fn settings(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let t = tier(st);
    let focused = st.focus == Focus::Main;
    let title = Line::from(Span::styled(format!(" {} ", components::brush(&tr("Configurações"), t)), title_style(st, th, Focus::Main)));
    let rs = rows(st);
    let sel = st.settings.sel.min(rs.len().saturating_sub(1));
    // the focused row's explanation: in the bottom border and in a hint area at the bottom
    let note = rs.get(sel).map(|r| r.note.clone()).unwrap_or_default();
    let counter = if note.is_empty() { format!("{}/{}", sel + 1, rs.len()) } else { format!("{}  {}/{}", fit(&note, (r.width as usize / 2).saturating_sub(4)), sel + 1, rs.len()) };
    let inner = panel(f, r, st, th, Focus::Main, title, Some(counter));
    if inner.width < 10 || inner.height == 0 {
        return;
    }
    let hint_h = if inner.height >= 12 { 2 } else { 0 };
    if hint_h > 0 {
        let hr = Rect { y: inner.bottom() - 1, height: 1, x: inner.x + 1, width: inner.width.saturating_sub(2) };
        if !note.is_empty() {
            let text = format!("ⓘ  {note}");
            put(f, hr, Paragraph::new(Span::styled(fit(&text, hr.width as usize), Style::default().fg(th.dim).add_modifier(Modifier::ITALIC))));
        }
    }
    let inner = Rect { height: inner.height - hint_h, ..inner };
    let mut ls = vec![];
    let mut last = String::new();
    for (i, row) in rs.iter().enumerate() {
        if row.section != last {
            if !ls.is_empty() {
                ls.push(L::Blank);
            }
            ls.push(L::Head(row.section.clone()));
            last = row.section.clone();
        }
        ls.push(L::Row(i));
    }
    ls.push(L::Blank);
    ls.push(L::Head(tr("Atalhos")));
    ls.push(L::Sub(tr("para mudar, edite [keys] no tui.toml")));
    for (area, keys) in st.keymap.help_groups() {
        ls.push(L::Blank);
        ls.push(L::Sub(tr(area)));
        for (k, d) in keys {
            ls.push(L::Keys(k, d));
        }
    }
    let h = inner.height as usize;
    let sel_line = ls.iter().position(|l| matches!(l, L::Row(i) if *i == sel)).unwrap_or(0);
    let off = sel_line.saturating_sub(h.saturating_sub(5));
    let w = inner.width as usize;
    let ox = inner.x + OPTIONS_X;
    for (k, l) in ls.iter().skip(off).take(h).enumerate() {
        let y = inner.y + k as u16;
        let line_r = Rect { y, height: 1, ..inner };
        match l {
            L::Blank => {}
            L::Head(s) => {
                // the section title in the small brush letters, then the fading divider
                let head = format!(" {} ", components::brush(s, t));
                let mut spans = vec![Span::styled(head.clone(), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))];
                spans.extend(components::divider(w.saturating_sub(head.width() + 1), th, t).spans);
                put(f, line_r, Paragraph::new(Line::from(spans)));
            }
            L::Sub(s) => put(f, Rect { x: inner.x + 3, width: inner.width.saturating_sub(3), ..line_r }, Paragraph::new(Span::styled(fit(s, w.saturating_sub(3)), Style::default().fg(th.dim).add_modifier(Modifier::ITALIC)))),
            L::Keys(keys, d) => {
                let mut spans = vec![Span::raw("   ")];
                let mut used = 3;
                for (n, key) in keys.iter().enumerate() {
                    if n > 0 {
                        spans.push(Span::raw(" "));
                        used += 1;
                    }
                    let p = components::key(key, th.fg, t);
                    used += p.width as usize;
                    spans.extend(p.spans);
                }
                spans.push(Span::raw(" ".repeat((OPTIONS_X as usize).saturating_sub(used).max(1))));
                spans.push(Span::styled(fit(d, w.saturating_sub((OPTIONS_X as usize).max(used + 1))), Style::default().fg(th.fg)));
                put(f, line_r, Paragraph::new(Line::from(spans)));
            }
            L::Row(i) => {
                let row = &rs[*i];
                let on = *i == sel;
                let mark = if on { "▸" } else { " " };
                // labels are plain content; the focused row shows by its ▸ and bold
                let label_style = if !row.enabled || row.dim {
                    Style::default().fg(th.dim)
                } else if on && focused {
                    Style::default().fg(th.fg).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(th.fg)
                };
                let label = fit(&row.label, OPTIONS_X as usize - 4);
                put(f, Rect { width: OPTIONS_X, ..line_r }, Paragraph::new(Line::from(vec![Span::styled(format!(" {mark} "), Style::default().fg(th.accent)), Span::styled(label, label_style)])));
                let mut x = ox;
                let mut spans: Vec<Span> = vec![];
                // swatches: "Da música" then the gradients, the chosen one marked
                if let Kind::Swatch(g) = &row.kind {
                    let c = current_row(st, row);
                    let auto_on = c == 0;
                    let p = option(&tr("Da música"), auto_on, on && focused, row.enabled, th, t);
                    st.hits.borrow_mut().settings.push((Rect { x, y, width: p.width, height: 1 }, *i, Some(0)));
                    x += p.width + 1;
                    spans.extend(p.spans);
                    spans.push(Span::raw(" "));
                    let room = (inner.right().saturating_sub(x + 1) / 3) as usize;
                    let start = if c > room { (c - room / 2).min(g.len().saturating_sub(room)) } else { 0 };
                    for (k, pair) in g.iter().enumerate().skip(start).take(room) {
                        let col = |v: u32| ratatui::style::Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
                        let mark = if c == k + 1 { "●" } else { " " };
                        let fg = ratatui::style::Color::White;
                        spans.push(Span::styled(mark, Style::default().fg(fg).bg(col(pair[0]))));
                        spans.push(Span::styled(mark, Style::default().fg(fg).bg(col(pair[1]))));
                        spans.push(Span::raw(" "));
                        st.hits.borrow_mut().settings.push((Rect { x, y, width: 2, height: 1 }, *i, Some(k + 1)));
                        x += 3;
                    }
                } else {
                    let options: Vec<(String, bool)> = match &row.kind {
                        Kind::Choice(o) => {
                            let c = current_row(st, row);
                            o.iter().enumerate().map(|(k, (_, l))| (l.clone(), k == c)).collect()
                        }
                        Kind::Toggle(v) => vec![(tr("Ligado"), *v), (tr("Desligado"), !*v)],
                        // a button reads as a chosen pill (it is the action)
                        Kind::Button(l) => vec![(l.clone(), true)],
                        Kind::Swatch(_) | Kind::Note => vec![],
                    };
                    for (k, (label, chosen)) in options.iter().enumerate() {
                        let p = option(label, *chosen, on && focused, row.enabled && !row.dim, th, t);
                        if x + p.width >= inner.right() {
                            break;
                        }
                        let opt = match row.kind {
                            Kind::Button(_) => None,
                            _ => Some(k),
                        };
                        st.hits.borrow_mut().settings.push((Rect { x, y, width: p.width, height: 1 }, *i, opt));
                        x += p.width + 1;
                        spans.extend(p.spans);
                        spans.push(Span::raw(" "));
                    }
                }
                // a short dim text after the options (Extensões: version, description, state)
                let room = inner.right().saturating_sub(x + 1) as usize;
                if !row.inline.is_empty() && room > 3 {
                    spans.push(Span::styled(fit(&row.inline, room), Style::default().fg(th.dim).add_modifier(Modifier::ITALIC)));
                }
                put(f, Rect { x: ox, width: inner.right().saturating_sub(ox), ..line_r }, Paragraph::new(Line::from(spans)));
            }
        }
    }
}

/// One option: the chosen one a filled pill (accent on the focused row), the others quiet pills
/// (dim text in caps of the panel tone, so they read as buttons), disabled rows plain dim.
fn option(label: &str, chosen: bool, active: bool, enabled: bool, th: &Theme, t: super::glyphs::Tier) -> components::Piece {
    if !enabled {
        return components::pill(label, th.dim, ratatui::style::Color::Reset, th.bg, t, false);
    }
    if chosen {
        let fill = if active { th.accent } else { th.fg };
        return components::pill(label, th.on(fill), fill, th.bg, t, true);
    }
    components::pill(label, th.dim, th.panel, th.bg, t, false)
}
