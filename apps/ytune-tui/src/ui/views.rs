// The panels: nav (YTune + Playlists), center content (home, search, library, pages), Fila, Letra,
// Tocando (cover, transport, progress, volume) and the narrow-layout now-playing strip.
use super::components;
use super::theme::Theme;
use super::glyphs::Tier;
use super::{cover, fit, glyphs, pad, panel, put, role, tier, title_style};
use ratatui::style::Color;

/// Animation frame for a period in ms (wall clock: the loop ticks while playing).
fn anim_frame(period_ms: u128) -> usize {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    (ms / period_ms) as usize
}
use crate::app::{CoverSlot, Focus, Overlay, Screen, State};
use crate::input::keymap::Action;
use crate::model::{kind_tag, row_sub, ListView, Row, SEARCH_FILTERS};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;
use ytune_core::i18n::tr;

/// Panel title from a piece; `lead` puts a space after the border corner (pills need it, titles
/// already carry their own padding).
fn title_line(p: components::Piece, lead: bool) -> Line<'static> {
    let mut spans = if lead { vec![Span::raw(" ")] } else { vec![] };
    spans.extend(p.spans);
    if lead {
        spans.push(Span::raw(" "));
    }
    Line::from(spans)
}

/// A panel/section title: bold, accent when focused, in the YTune Brush letters with the font.
fn ptitle(text: &str, focused: bool, st: &State, th: &Theme) -> components::Piece {
    components::title(&components::brush(text, tier(st)), focused, th)
}

/// Spans of a piece with the row style under them (pieces keep their own colours).
fn on_row(p: components::Piece, base: Style) -> Vec<Span<'static>> {
    p.spans.into_iter().map(|sp| Span::styled(sp.content, base.patch(sp.style))).collect()
}

/// An icon followed by its spacing: font icons are ~1.6 cells wide and spill into the next cell, so
/// they always get a blank after them; `sfx` (the "1" of repeat-one) only without the font, whose
/// own glyph already shows it.
fn icon_text(ic: glyphs::Icon, sfx: &str, t: Tier) -> String {
    if t == Tier::Lite {
        format!("{} ", ic.get(t))
    } else {
        format!("{}{sfx}", ic.get(t))
    }
}

/// Pixel size of a terminal cell (cards and covers are sized from it).
fn cell_px(st: &State) -> (u16, u16) {
    st.gfx.as_ref().map(|g| g.font_size()).filter(|f| f.0 > 0 && f.1 > 0).unwrap_or(crate::model::DEFAULT_CELL)
}

fn row(r: Rect, i: u16) -> Rect {
    Rect { y: r.y + i, height: 1, ..r }
}

fn below(r: Rect, n: u16) -> Rect {
    Rect { y: r.y + n.min(r.height), height: r.height.saturating_sub(n), ..r }
}

/// "k/n" of the selected item among a list's items, for a list drawn in panel `r`. A pill in a flow
/// line shows no subtitle of its own, so the selected one's goes here: "Daft Punk · 2013  3/12".
fn counter(r: Rect, st: &State, l: &ListView) -> Option<String> {
    // the list is as wide as the panel's inside; the card layout needs it before the list is drawn
    l.width.set(r.width.saturating_sub(2) as usize);
    l.font.set(cell_px(st));
    let n = l.rows.iter().filter(|r| matches!(r, Row::Item { .. })).count();
    if n == 0 {
        return None;
    }
    let k = l.rows.iter().take(l.sel + 1).filter(|r| matches!(r, Row::Item { .. })).count().max(1);
    let mut sub = if l.sel_carousel().is_some() { l.selected().map(row_sub).unwrap_or_default() } else { String::new() };
    // the next page on its way (also as a row under the last item when there is room)
    if l.more_loading {
        sub = tr("carregando mais…");
    }
    if sub.is_empty() {
        Some(format!("{k}/{n}"))
    } else {
        Some(format!("{}  {k}/{n}", fit(&sub, (r.width as usize / 2).saturating_sub(4))))
    }
}

// ---------------- nav ----------------

pub fn nav(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let screens = st.screens();
    let n = screens.len() + st.nav_playlists.len();
    let count = if st.focus == Focus::Nav && n > screens.len() { Some(format!("{}/{}", st.nav_sel + 1, n)) } else { None };
    let t = tier(st);
    let inner = panel(f, r, st, th, Focus::Nav, title_line(ptitle("YTune", true, st, th), false), count);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let w = inner.width as usize;
    let item = |f: &mut Frame, rr: Rect, icon: glyphs::Icon, label: &str, i: usize, active: bool| {
        let cursor = st.focus == Focus::Nav && st.nav_sel == i;
        let mark = if cursor || (st.focus != Focus::Nav && active) { "▸" } else { " " };
        let mut style = if active { Style::default().fg(th.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(th.fg) };
        if cursor {
            style = style.bg(th.sel_bg);
        }
        put(f, rr, Paragraph::new(pad(&format!("{mark} {}  {label}", icon.get(t)), w)).style(style));
        st.hits.borrow_mut().nav.push((rr.intersection(f.area()), i));
    };
    for (i, s) in screens.iter().enumerate() {
        if i as u16 >= inner.height {
            return;
        }
        let active = st.screen == *s && st.pages.is_empty();
        let icon = match s {
            Screen::Home => glyphs::HOME,
            Screen::Search => glyphs::SEARCH,
            Screen::Library => glyphs::LIBRARY,
            Screen::Settings => glyphs::SETTINGS,
            Screen::Together => glyphs::ARTIST,
        };
        item(f, row(inner, i as u16), icon, &s.label(), i, active);
    }
    // the account, under Configurações: the name (click: settings) or "Entrar"
    let acc_y = inner.y + screens.len() as u16;
    if acc_y < inner.bottom() {
        let rr = Rect { y: acc_y, height: 1, ..inner };
        let (text, style) = if st.logged {
            let name = if st.account.is_empty() { tr("Conta") } else { st.account.clone() };
            (format!("  {}  {name}", glyphs::ACCOUNT.get(t)), Style::default().fg(th.dim))
        } else {
            (format!("  {}  {}", glyphs::SIGN_IN.get(t), tr("Entrar")), Style::default().fg(th.accent))
        };
        put(f, rr, Paragraph::new(Span::styled(pad(&text, w), style)));
        let a = if st.logged { Action::Command("settings".into()) } else { Action::Command("login".into()) };
        st.hits.borrow_mut().buttons.push((rr.intersection(f.area()), a));
    }
    // "├ Playlists ───┤" across the panel's borders
    let sep_y = inner.y + screens.len() as u16 + 1;
    if sep_y >= inner.bottom() {
        return;
    }
    // the playlists' heading, inside the panel
    let label = components::brush(&tr("Playlists"), t);
    let hw = (r.width as usize).saturating_sub(3);
    let lab = fit(&label, hw);
    let mut spans = vec![Span::styled(format!("{lab} "), Style::default().fg(th.dim))];
    spans.extend(components::divider(hw.saturating_sub(lab.width() + 1), th, t).spans);
    put(f, Rect { x: r.x + 1, y: sep_y, width: r.width.saturating_sub(2), height: 1 }, Paragraph::new(Line::from(spans)));
    let list_r = Rect { y: sep_y + 1, height: inner.bottom().saturating_sub(sep_y + 1), ..inner };
    if list_r.height == 0 {
        return;
    }
    if !st.logged {
        put(f, row(list_r, 0), Paragraph::new(Span::styled(fit(" :login", w), Style::default().fg(th.dim))));
        return;
    }
    if st.nav_playlists.is_empty() {
        put(f, row(list_r, 0), Paragraph::new(Span::styled(fit(&format!(" {}", tr("Carregando…")), w), Style::default().fg(th.dim))));
        return;
    }
    let h = list_r.height as usize;
    let mut off = st.nav_off.get();
    let cur = st.nav_sel.saturating_sub(screens.len());
    if st.nav_sel >= screens.len() {
        if cur < off {
            off = cur;
        }
        if cur >= off + h {
            off = cur + 1 - h;
        }
    }
    off = off.min(st.nav_playlists.len().saturating_sub(h));
    st.nav_off.set(off);
    let open_id = st.pages.first().and_then(|p| p.x["browseId"].as_str()).unwrap_or("");
    for (k, p) in st.nav_playlists.iter().enumerate().skip(off).take(h) {
        let active = !open_id.is_empty() && p["browseId"].as_str() == Some(open_id);
        item(f, row(list_r, (k - off) as u16), glyphs::PLAYLIST, p["title"].as_str().unwrap_or(""), screens.len() + k, active);
    }
}

// ---------------- center ----------------

pub fn main_panel(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let focused = st.focus == Focus::Main;
    if let Some(p) = st.pages.last() {
        let h = &p.header;
        let title = h["title"].as_str().filter(|t| !t.is_empty()).or(p.x["title"].as_str()).unwrap_or("");
        let tag = kind_tag(&p.x);
        let head = if tag.is_empty() { title.to_string() } else { format!("{tag}: {title}") };
        // back button "← Album: X  Esc": pill + key, cut to the panel
        let room = (r.width as usize).saturating_sub(4 + 4 + 4);
        let b = components::back_button(&fit(&head, room), "Esc", th, tier(st));
        let bw = b.width;
        // album / playlist: a header block (cover, big title, details, buttons) when there is room
        let kind = p.x["kind"].as_str().unwrap_or("");
        let show_header = matches!(kind, "album" | "single" | "ep" | "playlist" | "mix") && r.height >= 22 && !p.list.rows.is_empty();
        p.list.header_actions.set(show_header);
        p.list.two_line.set(false);
        p.list.numbered.set(p.tracks);
        let inner = panel(f, r, st, th, Focus::Main, title_line(b, true), counter(r, st, &p.list));
        if r.width > 4 && r.x + 2 + bw < r.right() {
            st.hits.borrow_mut().buttons.push((Rect { x: r.x + 2, y: r.y, width: bw, height: 1 }, Action::Back));
        }
        // the track list's state when the list itself has rows (the actions): loading its first
        // page, or why it is empty
        let status = |f: &mut Frame, area: Rect| -> Rect {
            if p.list.msg.is_empty() || p.list.rows.is_empty() {
                return area;
            }
            put(f, row(area, 0), Paragraph::new(Span::styled(fit(&format!(" {}", p.list.msg), area.width as usize), Style::default().fg(th.dim))));
            below(area, 2)
        };
        if show_header {
            let used = page_header(f, inner, p, st, th);
            let area = status(f, below(inner, used + 1));
            list(f, area, &p.list, st, th);
            return;
        }
        let sub: Vec<&str> = ["strapline", "subtitle", "second"].iter().filter_map(|k| h[*k].as_str()).filter(|s| !s.is_empty()).collect();
        let skip = if sub.is_empty() {
            0
        } else {
            put(f, row(inner, 0), Paragraph::new(Span::styled(fit(&sub.join(" • "), inner.width as usize), Style::default().fg(th.dim))));
            2
        };
        let area = status(f, below(inner, skip));
        list(f, area, &p.list, st, th);
        return;
    }
    match st.screen {
        Screen::Home => {
            st.home.two_line.set(true);
            st.home.song_cards.set(match st.cfg.song_shelves.as_str() {
                "off" | "list" => 0,
                "grid_all" | "all" => 2,
                _ => 1,
            });
            let inner = panel(f, r, st, th, Focus::Main, title_line(ptitle(&tr("Início"), focused, st, th), false), counter(r, st, &st.home));
            list(f, inner, &st.home, st, th);
        }
        Screen::Search => search(f, r, st, th),
        Screen::Library => library(f, r, st, th),
        Screen::Settings => super::settings_view::settings(f, r, st, th),
        Screen::Together => super::together_view::together(f, r, st, th),
    }
}

/// Album / playlist page header: the cover on the left (square in pixels), and beside it the title
/// in big brush letters, the artist, the details and the actions as pill buttons. Returns its height.
fn page_header(f: &mut Frame, r: Rect, p: &crate::app::PageView, st: &State, th: &Theme) -> u16 {
    header_block(f, r, &p.header, p.x["title"].as_str().unwrap_or(""), &p.list, "page", st, th)
}

/// The header of a page or of the search's top result: the cover, the title in big letters, the
/// artist, the details and the list's action rows as pill buttons.
#[allow(clippy::too_many_arguments)]
fn header_block(f: &mut Frame, r: Rect, h: &serde_json::Value, fallback: &str, list: &ListView, place: &str, st: &State, th: &Theme) -> u16 {
    let t = tier(st);
    let rows = (r.height * 40 / 100).clamp(8, 16);
    let (fw, fh) = cell_px(st);
    let cols = ((rows as f64 * fh as f64) / fw as f64).round() as u16;
    let cols = cols.min(r.width / 2);
    let cr = Rect { x: r.x + 1, y: r.y, width: cols, height: rows };
    let url = h["thumb"].as_str().unwrap_or("");
    match st.covers.get(url) {
        Some(CoverSlot::Ready(pic)) => match (&st.gfx, &st.overlay) {
            (Some(g), Overlay::None) => g.draw_fill(f, cr, url, place, pic),
            _ => cover::draw_fill(f.buffer_mut(), cr, pic, st.theme.truecolor),
        },
        Some(CoverSlot::Loading) => {
            let sp = glyphs::spinner(anim_frame(80), t);
            put(f, Rect { x: cr.x + cols / 2, y: cr.y + rows / 2, width: 1, height: 1 }, Paragraph::new(Span::styled(sp, Style::default().fg(th.dim))));
        }
        _ => {}
    }
    let tx = cr.right() + 3;
    let tw = r.right().saturating_sub(tx + 1);
    if tw < 8 {
        return rows;
    }
    let w = tw as usize;
    let title = crate::model::clean_text(h["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(fallback));
    // the text block (title 2-3, artist, details, gap, buttons) centred beside the cover
    let block = 7u16.min(rows);
    let text = Rect { x: tx, y: r.y + (rows - block) / 2, width: tw, height: block };
    let mut y = 0u16;
    let big = if 2 * title.chars().count() <= w { components::big_title(&title, th.fg, t) } else { None };
    match big {
        Some((a, b)) => {
            put(f, row(text, 0), Paragraph::new(Line::from(a.spans)));
            put(f, row(text, 1), Paragraph::new(Line::from(b.spans)));
            y += 3;
        }
        None => {
            put(f, row(text, 0), Paragraph::new(Span::styled(fit(&title, w), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))));
            y += 2;
        }
    }
    let artist = h["strapline"].as_str().unwrap_or("");
    if !artist.is_empty() {
        put(f, row(text, y), Paragraph::new(Span::styled(fit(artist, w), Style::default().fg(th.fg))));
        y += 1;
    }
    let meta: Vec<&str> = ["subtitle", "second"].iter().filter_map(|k| h[*k].as_str()).filter(|s| !s.is_empty()).collect();
    if !meta.is_empty() {
        put(f, row(text, y), Paragraph::new(Span::styled(fit(&meta.join(" · "), w), Style::default().fg(th.dim))));
        y += 1;
    }
    // buttons: the page's action rows, selectable (←/→) and clickable
    if let Some((first, count)) = list.action_group() {
        let by = (y + 1).min(block.saturating_sub(1));
        let mut bx = 0u16;
        let mut spans = vec![];
        for row_i in first..first + count {
            let x = list.item_at(row_i).unwrap();
            let act = x["action"].as_str().unwrap_or("");
            let icon = if act.ends_with("play") {
                Some(glyphs::PLAY)
            } else if act.ends_with("shuffle") {
                Some(glyphs::SHUFFLE)
            } else if act.ends_with("radio") {
                Some(glyphs::RADIO)
            } else {
                None
            };
            let label = x["title"].as_str().unwrap_or("");
            let on = row_i == list.sel && st.focus == Focus::Main;
            let (fg, fill) = if on { (th.on(th.accent), th.accent) } else { (th.on(th.panel), th.panel) };
            let ptext = match icon {
                Some(ic) => format!(" {}  {} ", ic.get(t), label.split_once(' ').map(|(_, l)| l).unwrap_or(label)),
                None => format!(" {label} "),
            };
            let pill = components::pill(&ptext, fg, fill, th.bg, t, on);
            if bx + pill.width > tw {
                break;
            }
            st.hits.borrow_mut().page_actions.push((Rect { x: tx + bx, y: text.y + by, width: pill.width, height: 1 }, row_i));
            bx += pill.width + 2;
            spans.extend(pill.spans);
            spans.push(Span::raw("  "));
        }
        put(f, row(text, by), Paragraph::new(Line::from(spans)));
    }
    rows
}

/// Shelves as rows: dim section headers, then items "title  sub  duration".
pub fn list(f: &mut Frame, r: Rect, l: &ListView, st: &State, th: &Theme) {
    let r = r.intersection(f.area());
    if r.height == 0 || r.width == 0 {
        return;
    }
    if l.rows.is_empty() {
        let msg = if !l.msg.is_empty() { l.msg.clone() } else if l.loading { tr("Carregando…") } else { String::new() };
        put(f, row(r, 0), Paragraph::new(Span::styled(fit(&format!(" {msg}"), r.width as usize), Style::default().fg(th.dim))));
        return;
    }
    let h = r.height as usize;
    l.width.set(r.width as usize);
    l.font.set(cell_px(st));
    let off = l.scroll_for(h);
    st.hits.borrow_mut().list = Some((r, off));
    let focused = st.focus == Focus::Main;
    let w = r.width as usize;
    let t_ = tier(st);
    let eq = if st.now.playing { glyphs::equalizer(anim_frame(150), t_).to_string() } else { format!(" {} ", glyphs::PAUSE.get(t_)) };
    let big = |t: &str| if 1 + 2 * t.chars().count() + 3 <= w { components::big_title(t, th.fg, t_) } else { None };
    // k: the line's row on screen. A big (2-row) header needs both rows inside the list (never half
    // of one at the top or bottom edge): else the small one. The panel's title row sits above the
    // list, so a header on its first row has room for the glyphs reaching above their cells.
    let row_line = |i: usize, k: usize| match &l.rows[i] {
            Row::Gap => Line::from(""),
            // two-row header: big brush letters when the font is there and the title fits, else the
            // bold one-row title; the second row ends with a thin rule so each section reads as a block
            Row::Header(t) => match big(t).filter(|_| k + 1 < h) {
                Some((top, _)) => Line::from(std::iter::once(Span::raw(" ")).chain(top.spans).collect::<Vec<_>>()),
                None => Line::from(Span::styled(fit(&format!(" {}", components::brush(t, t_)), w), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))),
            },
            Row::Rule(t) => {
                let mut spans = vec![Span::raw(" ")];
                if let Some((_, bot)) = big(t).filter(|_| k >= 1) {
                    spans.extend(bot.spans);
                }
                let used: usize = spans.iter().map(|s| s.content.width()).sum();
                spans.extend(components::divider(w.saturating_sub(used + 1), th, t_).spans);
                Line::from(spans)
            }
            Row::Item { .. } => {
                let x = l.item_at(i).unwrap();
                let sel = i == l.sel;
                let playing = !st.now.want.is_empty() && x["videoId"].as_str() == Some(st.now.want.as_str());
                let num = match (l.numbered.get(), &l.rows[i]) {
                    (Some(sh), Row::Item { shelf, idx }) if *shelf == sh => Some(format!("{:>2} ", idx + 1)),
                    _ => None,
                };
                let mark = if playing { eq.clone() } else if let Some(n) = num { n } else if sel { " ▸ ".to_string() } else { "   ".to_string() };
                let title = x["title"].as_str().unwrap_or("").to_string();
                let kind = if crate::model::is_video(x) { "video" } else { x["kind"].as_str().unwrap_or("") };
                let explicit = x["explicit"] == true;
                let hl = sel && focused;
                let base = if hl {
                    Style::default().bg(th.sel_bg).fg(th.fg)
                } else if sel {
                    Style::default().fg(th.fg).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(th.fg)
                };
                let _ = (&title, kind, explicit);
                let mut spans = vec![Span::styled(mark, base.fg(th.accent))];
                spans.extend(item_cols(x, w, base, if hl { th.sel_bg } else { th.bg }, playing, th, t_));
                Line::from(spans)
            }
        };
    // carousels: one line of cards per call, covers drawn over the boxes afterwards
    let geom = l.geom();
    let card_line = |first: usize, count: usize, line: usize, start: Option<usize>| {
        let Some(g) = geom else { return Line::from("") };
        // a grid row shows its own cards and has no ‹ › markers
        let coff = start.unwrap_or_else(|| l.card_off(first));
        let markers = start.is_none();
        let mut spans = vec![];
        let mid = g.box_h / 2;
        let more_left = markers && coff > 0 && line == mid;
        spans.push(Span::styled(if more_left { "‹" } else { " " }, Style::default().fg(th.accent)));
        for j in 0..g.n {
            let k = coff + j;
            if j > 0 {
                spans.push(Span::raw(" ".repeat(g.gap)));
            }
            if k >= count {
                spans.push(Span::raw(" ".repeat(g.w)));
                continue;
            }
            let row = first + k;
            let x = l.item_at(row).unwrap();
            let on = row == l.sel;
            let border = if on && focused { Style::default().fg(th.accent) } else if on { Style::default().fg(th.fg) } else { Style::default().fg(th.dim) };
            let inner = g.w - 2;
            // no frame around the cover: blank margins; the selected card gets a ▔ bar under it
            let _ = border;
            let text = if line == 0 {
                Span::raw(" ".repeat(g.w))
            } else if line + 1 < g.box_h {
                // the cover goes inside (drawn after the text); a spinner while it loads
                let url = crate::model::art_thumb(x);
                let loading = matches!(st.covers.get(&url), Some(CoverSlot::Loading)) || (!url.is_empty() && !st.covers.contains_key(&url));
                // no cover to wait for (no thumbnail, or it failed): the kind icon in the middle
                let none = url.is_empty() || matches!(st.covers.get(&url), Some(CoverSlot::Failed));
                let centre = |g: &str| format!("{}{g} {}", " ".repeat((inner - 2) / 2), " ".repeat(inner - 2 - (inner - 2) / 2));
                let body = if loading && line == mid {
                    centre(glyphs::spinner(anim_frame(80), t_))
                } else if none && line == mid {
                    let kind = x["kind"].as_str().unwrap_or("");
                    centre(glyphs::kind_icon(kind).0.get(t_))
                } else {
                    " ".repeat(inner)
                };
                spans.push(Span::raw(" "));
                spans.push(Span::styled(body, Style::default().fg(th.dim)));
                Span::raw(" ")
            } else if line + 1 == g.box_h {
                if on {
                    let c = if focused { th.accent } else { th.fg };
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled("▔".repeat(inner), Style::default().fg(c)));
                    Span::raw(" ")
                } else {
                    Span::raw(" ".repeat(g.w))
                }
            } else {
                // two title rows under the box
                let tl = wrap(&crate::model::clean_text(x["title"].as_str().unwrap_or("")), g.w);
                let n = line - g.box_h;
                let mut s = tl.get(n).cloned().unwrap_or_default();
                if n == 1 && tl.len() > 2 {
                    s = fit(&format!("{s} {}", tl[2..].join(" ")), g.w);
                }
                let ts = if on && focused { Style::default().fg(th.accent).add_modifier(Modifier::BOLD) } else if on { Style::default().fg(th.fg).add_modifier(Modifier::BOLD) } else { Style::default().fg(th.dim) };
                Span::styled(pad(&s, g.w), ts)
            };
            spans.push(text);
        }
        let more_right = markers && coff + g.n < count && line == mid;
        spans.push(Span::styled(if more_right { "›" } else { " " }, Style::default().fg(th.accent)));
        Line::from(spans)
    };
    // song carousels: 2 rows of small cards, column-major; covers drawn afterwards
    let sgeom = l.song_geom();
    let song_line = |first: usize, count: usize, line: usize| {
        let Some(g) = sgeom else { return Line::from("") };
        let r = line / (g.h + 1);
        let ln = line % (g.h + 1);
        let coff = l.card_off(first);
        let block = crate::model::song_block_h(&g);
        let mid = block / 2;
        let mut spans = vec![Span::styled(if line == mid && coff > 0 { "‹" } else { " " }, Style::default().fg(th.accent))];
        for j in 0..g.n {
            if j > 0 {
                spans.push(Span::raw(" ".repeat(g.gap)));
            }
            let k = coff + 2 * j + r;
            let Some(x) = (ln < g.h && k < count).then(|| l.item_at(first + k)).flatten() else {
                spans.push(Span::raw(" ".repeat(g.w)));
                continue;
            };
            let on = first + k == l.sel;
            let playing = !st.now.want.is_empty() && x["videoId"].as_str() == Some(st.now.want.as_str());
            let inner = g.w - 2;
            if ln + 1 < g.box_h {
                // the cover goes here (drawn after the text); a spinner while it loads
                let url = crate::model::art_thumb(x);
                let loading = ln > 0 && ln == g.box_h / 2 && (matches!(st.covers.get(&url), Some(CoverSlot::Loading)) || (!url.is_empty() && !st.covers.contains_key(&url)));
                let body = if loading { format!("{}{} {}", " ".repeat((inner - 2) / 2), glyphs::spinner(anim_frame(80), t_), " ".repeat(inner - 2 - (inner - 2) / 2)) } else { " ".repeat(inner) };
                spans.push(Span::raw(" "));
                spans.push(Span::styled(body, Style::default().fg(th.dim)));
                spans.push(Span::raw(" "));
            } else if ln + 1 == g.box_h {
                let bar = if on { "▔".repeat(inner) } else { " ".repeat(inner) };
                spans.push(Span::raw(" "));
                spans.push(Span::styled(bar, Style::default().fg(if focused { th.accent } else { th.fg })));
                spans.push(Span::raw(" "));
            } else if ln == g.box_h {
                // title (L2; accent + the equalizer when playing, bold when selected)
                let mut ts = Style::default().fg(if playing || (on && focused) { th.accent } else { th.fg });
                if on || playing {
                    ts = ts.add_modifier(Modifier::BOLD);
                }
                let title = crate::model::clean_text(x["title"].as_str().unwrap_or(""));
                let text = if playing { format!("{} {title}", eq.trim()) } else { title };
                spans.push(Span::styled(pad(&text, g.w), ts));
            } else {
                spans.push(Span::styled(pad(&crate::model::song_sub(x), g.w), Style::default().fg(th.dim)));
            }
        }
        let more = coff / 2 + g.n < count.div_ceil(2);
        spans.push(Span::styled(if line == mid && more { "›" } else { " " }, Style::default().fg(th.accent)));
        Line::from(spans)
    };
    let vlines = l.lines();
    let lines: Vec<Line> = vlines
        .iter()
        .skip(off)
        .take(h)
        .enumerate()
        .map(|(k, vl)| match vl {
            crate::model::VLine::Song { a, b, part } => {
                // one or two items side by side, each on two lines
                let cols = if b.is_some() || l.two_cols() == 2 { 2 } else { 1 };
                let cw = if cols == 2 { (w.saturating_sub(2)) / 2 } else { w };
                let mut spans = vec![];
                for (n, row) in [Some(*a), *b].into_iter().enumerate().take(cols) {
                    if n == 1 {
                        spans.push(Span::raw("  "));
                    }
                    match row.and_then(|r| l.item_at(r).map(|x| (r, x))) {
                        Some((r, x)) => {
                            let playing = !st.now.want.is_empty() && x["videoId"].as_str() == Some(st.now.want.as_str());
                            spans.extend(two_line_cell(x, *part, cw, r == l.sel, r == l.sel && focused, playing, &eq, th, t_));
                        }
                        None => spans.push(Span::raw(" ".repeat(cw))),
                    }
                }
                Line::from(spans)
            }
            crate::model::VLine::Row(i) => row_line(*i, k),
            crate::model::VLine::Cards { first, count, line, start } => card_line(*first, *count, *line, *start),
            crate::model::VLine::Blank => Line::from(""),
            crate::model::VLine::SongCards { first, count, line } => song_line(*first, *count, *line),
        })
        .collect();
    f.render_widget(Paragraph::new(lines), r);
    // the next page on its way: a spinner row under the last item
    if l.more_loading && off + h > vlines.len() {
        let y = r.y + (vlines.len() - off) as u16;
        let text = format!("    {} {}", glyphs::spinner(anim_frame(80), t_), tr("carregando mais…"));
        put(f, Rect { y, height: 1, ..r }, Paragraph::new(Span::styled(fit(&text, w), Style::default().fg(th.dim))));
    }
    // song card covers: the visible columns of each song carousel on screen
    if let Some(g) = sgeom {
        let mut done = std::collections::HashSet::new();
        for (li, vl) in vlines.iter().enumerate().skip(off).take(h) {
            let crate::model::VLine::SongCards { first, count, line } = vl else { continue };
            let top = li - line;
            if !done.insert(top) {
                continue;
            }
            let coff = l.card_off(*first);
            for j in 0..g.n {
                for rr in 0..2 {
                    let k = coff + 2 * j + rr;
                    let Some(x) = (k < *count).then(|| l.item_at(first + k)).flatten() else { continue };
                    let url = crate::model::art_thumb(x);
                    if url.is_empty() {
                        continue;
                    }
                    let y = r.y as i32 + top as i32 - off as i32 + (rr * (g.h + 1)) as i32 + 1;
                    let cut = crate::ui::gfx::Cut { x: r.x + (crate::model::card_x(&g, j) + 1) as u16, y, w: (g.w - 2) as u16, h: (g.box_h - 2) as u16 };
                    card_cover(f, cut, r, &url, &format!("card:song:{first}:{k}:{url}"), st);
                }
            }
        }
    }
    // covers: every card with any row on screen (a box cut by the panel edge gets the visible part
    // of its image)
    if let Some(g) = geom {
        let mut done = std::collections::HashSet::new();
        for (li, vl) in vlines.iter().enumerate().skip(off).take(h) {
            let crate::model::VLine::Cards { first, count, line, start } = vl else { continue };
            let top = li - line; // the block's first line, maybe above the view
            if !done.insert(top) {
                continue;
            }
            let coff = start.unwrap_or_else(|| l.card_off(*first));
            // the box's inner rows start one line under its top border
            let y = r.y as i32 + top as i32 - off as i32 + 1;
            for j in 0..g.n.min(count.saturating_sub(coff)) {
                let k = coff + j;
                let x = l.item_at(first + k).unwrap();
                let url = crate::model::art_thumb(x);
                if url.is_empty() {
                    continue;
                }
                let cut = crate::ui::gfx::Cut { x: r.x + (crate::model::card_x(&g, j) + 1) as u16, y, w: (g.w - 2) as u16, h: (g.box_h - 2) as u16 };
                // one place per card (the same cover can be on two cards)
                card_cover(f, cut, r, &url, &format!("card:{first}:{k}:{url}"), st);
            }
        }
    }
}

/// One line of a two-line item, `cw` cells: line 0 the mark, the kind icon, the title (bold when
/// selected, accent when playing) and the duration at the right; line 1 "artist · info" dim. The
/// selection highlight covers both lines.
#[allow(clippy::too_many_arguments)]
fn two_line_cell(x: &serde_json::Value, part: u8, cw: usize, sel: bool, hl: bool, playing: bool, eq: &str, th: &Theme, t: Tier) -> Vec<Span<'static>> {
    let base = if hl { Style::default().bg(th.sel_bg).fg(th.fg) } else { Style::default().fg(th.fg) };
    if part == 1 {
        let (artist, info) = crate::model::row_cols(x);
        let by = [artist, info].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        return vec![Span::styled(pad(&format!("       {by}"), cw), base.fg(th.dim))];
    }
    let mark = if playing { eq.to_string() } else if sel { " ▸ ".to_string() } else { "   ".to_string() };
    let kind = if crate::model::is_video(x) { "video" } else { x["kind"].as_str().unwrap_or("") };
    let dur = x["duration"].as_str().unwrap_or("").to_string();
    let dw = if dur.is_empty() { 0 } else { dur.width() + 1 };
    let room = cw.saturating_sub(3 + dw);
    let over = components::item_on(kind, "", th.bg, th, t).width as usize;
    let mut p = components::item_on(kind, &fit(x["title"].as_str().unwrap_or(""), room.saturating_sub(over)), th.bg, th, t);
    if p.spans.len() == 2 {
        let ts = &mut p.spans[1].style;
        *ts = if playing {
            ts.fg(th.accent).add_modifier(Modifier::BOLD)
        } else if sel {
            ts.fg(if hl { th.accent } else { th.fg }).add_modifier(Modifier::BOLD)
        } else {
            *ts
        };
    }
    let used = p.width as usize;
    let mut spans = vec![Span::styled(mark, base.fg(th.accent))];
    spans.extend(on_row(p, base));
    spans.push(Span::styled(" ".repeat(room.saturating_sub(used)), base));
    if dw > 0 {
        spans.push(Span::styled(format!(" {dur}"), base.fg(th.dim)));
    }
    spans
}

/// A row's columns after its 3-cell mark, on the proportional grid (model::col_widths): the title
/// cell (kind icon, neutral, + title: L2, bold when selected via `base`, accent when playing), the
/// artist (L2), the info (album / views: L3) and the duration (L3, right-aligned).
#[allow(clippy::too_many_arguments)]
fn item_cols(x: &serde_json::Value, w: usize, base: Style, row_bg: Color, playing: bool, th: &Theme, t: Tier) -> Vec<Span<'static>> {
    item_cols_ex(x, w, base, row_bg, playing, th, t, false)
}

/// `item_cols`; `queue`: no album / info column (title ~60%, artist ~40% before the duration).
#[allow(clippy::too_many_arguments)]
fn item_cols_ex(x: &serde_json::Value, w: usize, base: Style, row_bg: Color, playing: bool, th: &Theme, t: Tier, queue: bool) -> Vec<Span<'static>> {
    let mut cols = crate::model::col_widths(w);
    if queue {
        let room = cols.title + cols.artist + cols.info;
        let title = (room * 60 / 100).min(56);
        let artist = (room - title).min(40);
        let left = room - title - artist;
        cols = crate::model::Cols { title, artist, info: 0, pre_dur: cols.pre_dur + if cols.tail == 0 { left } else { 0 }, dur: cols.dur, tail: cols.tail + if cols.tail == 0 { 0 } else { left } };
    }
    // the queue's "who liked it" mark (v5, `_like`) sits right before the duration: it takes the
    // gap there, then the artist's room
    let like = if cols.dur > 0 { x["_like"].as_str().unwrap_or("") } else { "" };
    let lw = if like.is_empty() { 0 } else { like.width() + 1 };
    if lw > 0 {
        let from_gap = cols.pre_dur.min(lw);
        cols.pre_dur -= from_gap;
        cols.artist = cols.artist.saturating_sub(lw - from_gap);
    }
    let (tw, aw, iw, dw) = (cols.title, cols.artist, cols.info, cols.dur);
    let title = x["title"].as_str().unwrap_or("").to_string();
    let kind = if crate::model::is_video(x) { "video" } else { x["kind"].as_str().unwrap_or("") };
    let explicit = x["explicit"] == true;
    let ai = crate::model::is_ai(x);
    let mut spans = vec![];
    // the title cell keeps one blank before the next column
    let room = tw.saturating_sub(1 + if explicit { 4 } else { 0 } + if ai { 5 } else { 0 });
    if x["kind"] == "action" || x["kind"] == "more" {
        spans.push(Span::styled(pad(&format!("    {title}"), room), base.fg(th.accent)));
    } else {
        let over = components::item_on(kind, "", row_bg, th, t).width as usize;
        let mut p = components::item_on(kind, &fit(&title, room.saturating_sub(over)), row_bg, th, t);
        if playing && p.spans.len() == 2 {
            p.spans[1].style = p.spans[1].style.fg(th.accent).add_modifier(Modifier::BOLD);
        } else if kind == "artist" && p.spans.len() == 2 {
            // an artist row reads as a header item
            p.spans[1].style = p.spans[1].style.add_modifier(Modifier::BOLD);
        }
        let used = p.width as usize;
        spans.extend(on_row(p, base));
        spans.push(Span::styled(" ".repeat(room.saturating_sub(used)), base));
    }
    if explicit {
        spans.push(Span::styled(" ", base));
        spans.extend(on_row(components::chip(&glyphs::explicit_badge().text, th.on(th.dim), th.dim, th, t), base));
    }
    if ai {
        spans.push(Span::styled(" ", base));
        spans.extend(on_row(components::chip(&glyphs::ai_badge().text, th.on(th.dim), th.dim, th, t), base));
    }
    spans.push(Span::styled(" ", base));
    let (artist, info) = crate::model::row_cols(x);
    // the queue's artist is secondary text (L3); elsewhere it is L2
    let astyle = if queue { base.fg(th.dim).remove_modifier(Modifier::BOLD) } else { base };
    spans.push(Span::styled(pad(&artist, aw.saturating_sub(1)) + " ", astyle));
    spans.push(Span::styled(pad(&info, iw), base.fg(th.dim).remove_modifier(Modifier::BOLD)));
    if dw > 0 {
        let d = x["duration"].as_str().unwrap_or("");
        if lw > 0 {
            // right against the (right-aligned) duration
            spans.push(Span::styled(" ".repeat(cols.pre_dur + dw.saturating_sub(d.width())), base));
            spans.push(Span::styled(format!("{like} "), base.fg(th.accent).remove_modifier(Modifier::BOLD)));
            spans.push(Span::styled(fit(d, dw), base.fg(th.dim).remove_modifier(Modifier::BOLD)));
        } else {
            spans.push(Span::styled(" ".repeat(cols.pre_dur), base));
            spans.push(Span::styled(format!("{:>w$}", d, w = dw), base.fg(th.dim).remove_modifier(Modifier::BOLD)));
        }
    }
    spans.push(Span::styled(" ".repeat(cols.tail), base));
    spans
}

/// A card's cover inside its box (only the rows inside `clip`): the real image or half blocks;
/// asks for the thumbnail when it is not cached yet.
fn card_cover(f: &mut Frame, cut: crate::ui::gfx::Cut, clip: Rect, url: &str, place: &str, st: &State) {
    let state = match st.covers.get(url) {
        Some(CoverSlot::Ready(p)) => {
            match (&st.gfx, &st.overlay) {
                (Some(g), Overlay::None) => g.draw_clipped(f, cut, clip, url, place, p, true),
                _ => halfblocks_clipped(f, cut, clip, p, st.theme.truecolor),
            }
            "ready"
        }
        Some(CoverSlot::Loading) => "loading",
        Some(CoverSlot::Failed) => "failed",
        None => {
            st.hits.borrow_mut().card_covers.push(url.to_string());
            "wanted"
        }
    };
    if let Some(g) = &st.gfx {
        g.note(place, state);
    }
}

/// Half-block cover of the whole box `cut`, copied only where it is inside `clip`.
fn halfblocks_clipped(f: &mut Frame, cut: crate::ui::gfx::Cut, clip: Rect, p: &ytune_core::covers::Picture, truecolor: bool) {
    let mut b = ratatui::buffer::Buffer::empty(Rect::new(0, 0, cut.w, cut.h));
    let area = b.area;
    cover::draw_fill(&mut b, area, p, truecolor);
    let clip = clip.intersection(f.area());
    for dy in 0..cut.h {
        let y = cut.y + dy as i32;
        if y < clip.y as i32 || y >= clip.bottom() as i32 {
            continue;
        }
        for dx in 0..cut.w {
            let x = cut.x + dx;
            if x >= clip.x && x < clip.right() {
                if let Some(c) = f.buffer_mut().cell_mut((x, y as u16)) {
                    *c = b[(dx, dy)].clone();
                }
            }
        }
    }
}

fn search(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    st.search.list.two_line.set(true);
    let s = &st.search;
    let ts = title_style(st, th, Focus::Main);
    let t_ = tier(st);
    let label = format!(" {}: ", components::brush(&tr("Busca"), t_));
    let editing = s.editing && st.focus == Focus::Main;
    let shown = if s.input.text.is_empty() && !editing { tr("/ para buscar") } else { s.input.text.clone() };
    let room = (r.width as usize).saturating_sub(label.width() + 6);
    let title = Line::from(vec![
        Span::styled(label.clone(), ts),
        Span::styled(format!("{} ", fit(&shown, room)), if editing { Style::default().fg(th.fg).bg(th.panel) } else { Style::default().fg(th.dim) }),
    ]);
    let inner = panel(f, r, st, th, Focus::Main, title, counter(r, st, &s.list));
    if r.width > 2 && r.height > 0 {
        let input_r = Rect { x: r.x + 1, y: r.y, width: r.width - 2, height: 1 }.intersection(f.area());
        st.hits.borrow_mut().search_input = Some(input_r);
        if editing && r.width > 4 {
            let cx = r.x + 1 + label.width() as u16 + s.input.text.chars().take(s.input.cursor).collect::<String>().width() as u16;
            f.set_cursor_position((cx.min(r.right().saturating_sub(2)), r.y));
        }
    }
    if inner.height == 0 {
        return;
    }
    // filters as tab pills
    let names: Vec<String> = SEARCH_FILTERS.iter().map(|(_, l)| tr(l)).collect();
    for (cr, i) in tab_strip(f, row(Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..inner }, 0), &names, s.filter, st.focus == Focus::Main, th, t_) {
        st.hits.borrow_mut().filters.push((cr, i));
    }
    // "Tudo": the top result anchors the page (cover, big name, details, buttons)
    let show_top = s.filter == 0 && s.top.is_some() && inner.height >= 22;
    s.list.header_actions.set(show_top);
    if let (true, Some(top)) = (show_top, &s.top) {
        let (artist, info) = crate::model::row_cols(top);
        let kind = match top["kind"].as_str().unwrap_or("") {
            "artist" => tr("Artista"),
            "album" | "single" | "ep" => tr("Álbum"),
            "playlist" => tr("Playlist"),
            _ => tr("Música"),
        };
        let meta = [kind, info].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        let h = serde_json::json!({ "title": top["title"], "strapline": artist, "subtitle": meta, "thumb": crate::model::art_thumb(top) });
        let area = below(inner, 2);
        let used = header_block(f, area, &h, "", &s.list, "search", st, th);
        list(f, below(area, used + 1), &s.list, st, th);
    } else {
        list(f, below(inner, 1), &s.list, st, th);
    }
    // suggestions dropdown over the results, inside the panel
    if editing && !s.suggestions.is_empty() && inner.height > 1 {
        let n = s.suggestions.len().min(8) as u16;
        let dr = Rect { x: inner.x + 1, y: inner.y, width: inner.width.saturating_sub(2).min(60), height: n.min(inner.height) };
        put(f, dr, Clear);
        for (i, sg) in s.suggestions.iter().take(dr.height as usize).enumerate() {
            let rr = row(dr, i as u16);
            let style = if s.sugg_sel == Some(i) { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.on(th.panel)).bg(th.panel) };
            put(f, rr, Paragraph::new(pad(&format!(" {sg}"), dr.width as usize)).style(style));
            st.hits.borrow_mut().suggestions.push((rr, i));
        }
    }
}

/// A row of tab pills (search filters, library tabs); returns the click rect of each tab that fits.
fn tab_strip(f: &mut Frame, r: Rect, names: &[String], active: usize, focused: bool, th: &Theme, t: Tier) -> Vec<(Rect, usize)> {
    let (p, areas) = components::tabs(names, active, focused, th, t);
    put(f, r, Paragraph::new(Line::from(p.spans)));
    areas.iter().enumerate().filter(|(_, (o, w))| o + w <= r.width).map(|(i, (o, w))| (Rect { x: r.x + o, y: r.y, width: *w, height: 1 }, i)).collect()
}

fn login_hint(f: &mut Frame, r: Rect, th: &Theme) {
    let msg = vec![
        Line::from(Span::styled(tr("Sua biblioteca precisa de uma conta do YouTube Music."), Style::default().fg(th.fg))),
        Line::from(Span::styled(tr("Use :login para entrar (a sessão do app de desktop é compartilhada)."), Style::default().fg(th.dim))),
    ];
    put(f, r, Paragraph::new(msg));
}

fn library(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    st.library.list.two_line.set(true);
    let inner = panel(f, r, st, th, Focus::Main, title_line(ptitle(&tr("Biblioteca"), st.focus == Focus::Main, st, th), false), counter(r, st, &st.library.list));
    if inner.height == 0 {
        return;
    }
    let login = !st.logged && !st.on_local_tab();
    let names: Vec<String> = st.lib_tabs().iter().map(|(_, l)| tr(l)).collect();
    let mut used = inner.x;
    for (cr, i) in tab_strip(f, row(Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..inner }, 0), &names, st.library.tab, st.focus == Focus::Main, th, tier(st)) {
        used = used.max(cr.right());
        st.hits.borrow_mut().lib_tabs.push((cr, i));
    }
    let mut top = 1;
    if login {
        login_hint(f, below(inner, 2), th);
        return;
    }
    let local = st.on_local_tab();
    if local && st.cfg.local_dirs.is_empty() {
        no_folders(f, below(inner, 2), st, th);
        return;
    }
    if st.library.tab == 0 || local {
        // the playlist / local song search: right of the tabs when it fits, else on a line of its own
        let want = 30.min(inner.width.saturating_sub(2));
        let avail = inner.right().saturating_sub(used + 2);
        let fr = if avail >= 20 {
            let w = want.min(avail);
            Rect { x: inner.right() - w, y: inner.y, width: w, height: 1 }
        } else {
            top = 2;
            Rect { x: inner.x + 1, width: want, ..row(inner, 1) }
        };
        lib_filter(f, fr, st, th);
    }
    if local {
        local_bar(f, Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..row(inner, top) }, st, th);
        top += 2;
    }
    list(f, below(inner, top), &st.library.list, st, th);
}

/// Library > Local with no music folder: what it is and the button that opens the folder browser.
fn no_folders(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    if r.height == 0 {
        return;
    }
    let r = Rect { x: r.x + 1, width: r.width.saturating_sub(1), ..r };
    let msg = vec![
        Line::from(Span::styled(tr("Nenhuma pasta de músicas ainda."), Style::default().fg(th.fg))),
        Line::from(Span::styled(tr("Escolha as pastas com suas músicas (mp3, m4a, flac, ogg, wav, aac)."), Style::default().fg(th.dim))),
    ];
    put(f, Rect { height: r.height.min(2), ..r }, Paragraph::new(msg));
    if r.height < 4 {
        return;
    }
    let b = components::button(&tr("Configurar pastas"), "Enter", th.accent, th, tier(st));
    let br = Rect { y: r.y + 3, width: b.width.min(r.width), height: 1, ..r };
    put(f, br, Paragraph::new(Line::from(b.spans)));
    st.hits.borrow_mut().local.push((br, crate::app::folders::LocalHit::Add));
}

/// Library > Local: the scope pills ("Todas as pastas", then each folder; e moves through them) and
/// the folder buttons.
fn local_bar(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    use crate::app::folders::{folder_name, LocalHit};
    let t = tier(st);
    let mut names = vec![tr("Todas as pastas")];
    names.extend(st.cfg.local_dirs.iter().map(|d| folder_name(d)));
    let active = st.library.local_scope.map(|i| i + 1).unwrap_or(0);
    let mut x = r.x;
    for (cr, i) in tab_strip(f, r, &names, active, false, th, t) {
        x = x.max(cr.right());
        st.hits.borrow_mut().local.push((cr, LocalHit::Scope(i.checked_sub(1))));
    }
    let mut buttons = vec![(components::button(&tr("Adicionar pasta"), "c", th.panel, th, t), LocalHit::Add)];
    if st.library.local_scope.is_some() {
        buttons.push((components::button(&tr("Remover pasta"), "x", th.panel, th, t), LocalHit::Remove));
    }
    // "e" cycles the pills: its keycap right after them
    let mut x = x + 1;
    let k = components::key("e", th.dim, t);
    if x + k.width < r.right() {
        put(f, Rect { x, y: r.y, width: k.width, height: 1 }, Paragraph::new(Line::from(k.spans)));
        x += k.width + 2;
    }
    for (b, h) in buttons {
        if x + b.width > r.right() {
            break;
        }
        let br = Rect { x, y: r.y, width: b.width, height: 1 };
        put(f, br, Paragraph::new(Line::from(b.spans)));
        st.hits.borrow_mut().local.push((br, h));
        x += b.width + 1;
    }
}

/// Library > Playlists search field: magnifier, the text (or a hint with its key) and the caret.
fn lib_filter(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    if r.width < 6 || r.height == 0 {
        return;
    }
    let l = &st.library;
    let editing = l.filtering && st.focus == Focus::Main;
    let icon = format!(" {} ", glyphs::SEARCH.get(tier(st)));
    let room = (r.width as usize).saturating_sub(icon.width() + 1);
    let (text, fg) = if l.filter.text.is_empty() && !editing {
        (format!("{} (Ctrl+F)", tr(if st.on_local_tab() { "Buscar" } else { "Buscar playlist" })), th.dim)
    } else {
        (l.filter.text.clone(), th.fg)
    };
    let bg = if editing { th.panel } else { th.bg };
    let line = Line::from(vec![Span::styled(icon.clone(), Style::default().fg(if editing { th.accent } else { th.dim }).bg(bg)), Span::styled(pad(&fit(&text, room), room + 1), Style::default().fg(fg).bg(bg))]);
    put(f, r, Paragraph::new(line));
    st.hits.borrow_mut().lib_filter = Some(r);
    if editing {
        let cx = r.x + icon.width() as u16 + l.filter.text.chars().take(l.filter.cursor).collect::<String>().width() as u16;
        f.set_cursor_position((cx.min(r.right().saturating_sub(1)), r.y));
    }
}

// ---------------- Fila ----------------

/// The Now Playing side panel: tabs "Fila | Letra" in the title (clickable), one body below.
pub fn side(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let tab = st.now_tab;
    let focused = matches!(st.focus, Focus::Queue | Focus::Lyrics);
    let t = tier(st);
    let order = [Focus::Queue, Focus::Lyrics];
    let names = vec![tr("Fila"), tr("Letra")];
    let (strip, areas) = components::tabs(&names, if tab == Focus::Queue { 0 } else { 1 }, focused, th, t);
    let mut title = vec![Span::raw(" ")];
    let x0 = r.x + 2;
    for (i, (o, w)) in areas.iter().enumerate() {
        if x0 + o + w < r.right() {
            st.hits.borrow_mut().tabs.push((Rect { x: x0 + o, y: r.y, width: *w, height: 1 }, order[i]));
        }
    }
    title.extend(strip.spans);
    let q = &st.queue;
    let count = if tab == Focus::Queue {
        // queue modes as chips
        let (rep, sfx, _) = glyphs::repeat_label(q.repeat.min(2));
        let mut modes = vec![];
        if q.shuffle {
            modes.push(icon_text(glyphs::SHUFFLE, "", t));
        }
        if q.repeat > 0 {
            modes.push(icon_text(rep, sfx, t));
        }
        for m in modes {
            title.push(Span::raw(" "));
            title.extend(components::chip(&m, th.on(th.accent2), th.accent2, th, t).spans);
        }
        // a guest listening together: the host's list (read-only)
        if st.together.following() {
            let tag = if st.together.requests() { tr("fila da sala") } else { tr("do anfitrião") };
            title.push(Span::raw(" "));
            title.extend(components::chip(&tag, th.fg, th.panel, th, t).spans);
        }
        if q.items.is_empty() {
            None
        } else if st.together.guest_cur_row().is_some() {
            // a guest's queue mirrors the host's window: the host's numbering
            Some(format!("#{}", st.together.host_at + st.qsel.min(q.items.len() - 1) + 1))
        } else {
            Some(format!("{}/{}", st.qsel.min(q.items.len() - 1) + 1, q.items.len()))
        }
    } else {
        let l = &st.lyrics;
        if l.synced && !l.lines.is_empty() {
            title.push(Span::raw(" "));
            title.extend(components::chip(&tr(if l.manual { "manual" } else { "sincronizada" }), th.fg, th.panel, th, t).spans);
        }
        if l.source.is_empty() { None } else { Some(l.source.clone()) }
    };
    let title = Line::from(title);
    let title_w = title.width() as u16;
    let count_w = count.as_ref().filter(|c| (c.width() as u16 + 6) < r.width).map(|c| c.width() as u16 + 1).unwrap_or(0);
    let body = panel(f, r, st, th, tab, title, count);
    // "Salvar [S]": at the right end of the header, before the counter (over the rule's tail)
    if tab == Focus::Queue && st.remote && !st.playing_local() {
        let mut b = components::pill(&tr("Salvar"), th.on(th.panel), th.panel, th.side, t, false);
        b.spans.push(Span::styled(" ", Style::default().bg(th.side)));
        let k = components::key("S", th.dim, t);
        b.width += 1 + k.width;
        b.spans.extend(k.spans);
        let end = r.right().saturating_sub(count_w + 2);
        let bx = end.saturating_sub(b.width);
        if bx > r.x + 1 + title_w + 3 {
            let br = Rect { x: bx, y: r.y, width: b.width, height: 1 };
            put(f, Rect { x: bx - 1, width: b.width + 1, ..br }, Paragraph::new(Line::from([vec![Span::styled(" ", Style::default().bg(th.side))], b.spans].concat())));
            st.hits.borrow_mut().buttons.push((br, Action::SaveQueue));
        }
    }
    if tab == Focus::Queue {
        queue(f, body, st, th);
    } else {
        lyrics(f, body, st, th);
    }
}

fn queue(f: &mut Frame, lr: Rect, st: &State, th: &Theme) {
    let q = &st.queue;
    if lr.height == 0 || lr.width == 0 {
        return;
    }
    // a guest in a "requests" room: the room queue comes after the host's track (read-only; in
    // "host" mode the service already lists the host's upcoming tracks as this queue)
    let room: Vec<serde_json::Value> = if st.together.following() && st.together.requests() {
        st.together.guest_up_next().iter().map(|e| e.item()).collect()
    } else {
        vec![]
    };
    let all: Vec<serde_json::Value>;
    let items: &[serde_json::Value] = if room.is_empty() {
        &q.items
    } else {
        all = q.items.iter().chain(room.iter()).cloned().collect();
        &all
    };
    if items.is_empty() {
        put(f, row(lr, 0), Paragraph::new(Span::styled(fit(&format!(" {}", tr("Vazia. Toque uma música (Enter) ou adicione com a / N.")), lr.width as usize), Style::default().fg(th.dim))));
        return;
    }
    let h = lr.height as usize;
    let mut off = st.qoff.get();
    // keep the cursor visible; when not focused follow the playing track
    let anchor = if st.focus == Focus::Queue { st.qsel } else { q.idx.unwrap_or(st.qsel) };
    if !st.queue_free.get() {
        if anchor < off {
            off = anchor;
        }
        if anchor >= off + h {
            off = anchor + 1 - h;
        }
    }
    off = off.min(items.len().saturating_sub(h));
    st.qoff.set(off);
    st.hits.borrow_mut().queue = Some((lr, off));
    let w = lr.width as usize;
    let focused = st.focus == Focus::Queue;
    let t_ = tier(st);
    // a guest's window of the host's queue: the tracks the host already played are dimmed
    let window = st.together.guest_cur_row().is_some();
    let eq = if st.now.playing { glyphs::equalizer(anim_frame(150), t_).to_string() } else { format!(" {} ", glyphs::PAUSE.get(t_)) };
    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .skip(off)
        .take(h)
        .map(|(i, x)| {
            let sel = i == st.qsel && focused;
            let cur = Some(i) == q.idx;
            let played = window && q.idx.is_some_and(|c| i < c);
            let fg = if played && !sel { th.dim } else { th.fg };
            let base = if sel { Style::default().bg(th.sel_bg).fg(fg) } else { Style::default().fg(fg) };
            let mark = if cur { eq.clone() } else if sel { " ▸ ".to_string() } else { "   ".to_string() };
            let mut spans = vec![Span::styled(mark, base.fg(th.accent))];
            // in a room: who liked it, beside the duration (v5)
            let liked = if st.together.in_room() { crate::app::together::like_mark(&st.together, x["videoId"].as_str().unwrap_or(""), glyphs::LIKE.get(t_)) } else { String::new() };
            let marked;
            let x = if liked.is_empty() {
                x
            } else {
                let mut m = x.clone();
                m["_like"] = serde_json::json!(liked);
                marked = m;
                &marked
            };
            spans.extend(item_cols_ex(x, w, base, if sel { th.sel_bg } else { th.bg }, cur, th, t_, true));
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), lr);
}

// ---------------- Letra ----------------

fn lyrics(f: &mut Frame, body: Rect, st: &State, th: &Theme) {
    let l = &st.lyrics;
    if body.height == 0 || body.width == 0 {
        return;
    }
    let tw = (body.width as usize).saturating_sub(2).max(1);
    if !l.msg.is_empty() || l.lines.is_empty() {
        let msg = if l.msg.is_empty() { tr("Toque uma música para ver a letra.") } else { l.msg.clone() };
        let lines: Vec<Line> = wrap(&msg, tw).into_iter().map(|t| Line::from(Span::styled(format!(" {t}"), Style::default().fg(th.dim)))).collect();
        f.render_widget(Paragraph::new(lines), body);
        return;
    }
    let cur = st.lyric_line();
    let h = body.height as usize;
    // long lines wrap: (line index, piece) rows; scrolling counts lines, drawing counts rows
    let mut rows: Vec<(usize, String)> = vec![];
    let mut first_row = vec![];
    for (i, (t, _)) in l.lines.iter().enumerate() {
        first_row.push(rows.len());
        for piece in wrap(t, tw) {
            rows.push((i, piece));
        }
    }
    // synced: keep the sung line at about a third of the panel unless the user scrolled
    let off = match (cur, l.manual) {
        (Some(c), false) => {
            let o = first_row[c].saturating_sub(h / 3);
            let li = rows.get(o).map(|r| r.0).unwrap_or(0);
            l.scroll.set(li);
            o
        }
        _ => {
            // the ↑/↓ pick stays on screen
            if let Some(s) = l.sel.filter(|s| *s < l.lines.len()) {
                let top = first_row.get(l.scroll.get().min(l.lines.len() - 1)).copied().unwrap_or(0);
                if first_row[s] < top || first_row[s] >= top + h {
                    let o = first_row[s].saturating_sub(h / 3);
                    l.scroll.set(rows.get(o).map(|r| r.0).unwrap_or(0));
                }
            }
            first_row.get(l.scroll.get().min(l.lines.len().saturating_sub(1))).copied().unwrap_or(0)
        }
    };
    let pick = l.sel.filter(|_| l.synced && st.focus == Focus::Lyrics);
    if l.synced && l.vid == st.now.want {
        let mut hits = st.hits.borrow_mut();
        for (y, (_, (i, _))) in rows.iter().enumerate().skip(off).take(h).enumerate() {
            if l.lines[*i].1.is_some() {
                hits.lyrics.push((Rect { x: body.x, y: body.y + y as u16, width: body.width, height: 1 }, *i));
            }
        }
    }
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(off)
        .take(h)
        .map(|(ri, (i, t))| {
            let (style, head) = match cur {
                Some(c) if c == *i => (Style::default().fg(th.accent).add_modifier(Modifier::BOLD), first_row[c] == ri),
                Some(c) if *i < c => (Style::default().fg(th.dim), false),
                _ => (Style::default().fg(th.fg), false),
            };
            let style = if pick == Some(*i) { style.bg(th.sel_bg) } else { style };
            Line::from(vec![Span::styled(if head { "▸ " } else { "  " }, style), Span::styled(t.clone(), style)])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), body);
}

/// Word wrap to `w` columns (words longer than a row are cut into pieces). Empty text: one empty row.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = vec![];
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let need = if cur.is_empty() { word.width() } else { cur.width() + 1 + word.width() };
            if need <= w {
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(&word);
                break;
            }
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            // a single word wider than the row
            let mut piece = String::new();
            let mut rest = String::new();
            for c in word.chars() {
                if rest.is_empty() && piece.width() + unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) <= w {
                    piece.push(c);
                } else {
                    rest.push(c);
                }
            }
            if piece.is_empty() {
                break;
            }
            out.push(piece);
            if rest.is_empty() {
                break;
            }
            word = rest;
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

// ---------------- Tocando ----------------

fn transport(st: &State) -> Vec<(String, Action, Color)> {
    let t = tier(st);
    let th = st.theme.theme();
    let play = if st.now.playing { glyphs::PAUSE } else { glyphs::PLAY };
    let like = match st.now.rating.as_str() {
        "like" => glyphs::LIKE,
        "dislike" => glyphs::DISLIKE,
        _ => glyphs::LIKE_OFF,
    };
    let (rep, rep_sfx, rep_role) = glyphs::repeat_label(st.queue.repeat);
    let shuf = if st.queue.shuffle { glyphs::Role::Accent } else { glyphs::Role::Dim };
    let mut out = vec![
        (glyphs::PREV.get(t).into(), Action::Prev, th.accent),
        (play.get(t).into(), Action::Toggle, th.accent),
        (glyphs::NEXT.get(t).into(), Action::Next, th.accent),
        (like.get(t).into(), Action::Like, if st.now.rating == "like" { th.accent } else { th.dim }),
    ];
    // copy link: only when the song has one and no ad is playing
    if !st.now.ad && st.queue.current().and_then(ytune_core::item::link_video_id).is_some() {
        out.push((glyphs::COPY.get(t).into(), Action::CopyLink, th.dim));
    }
    out.push((icon_text(rep, rep_sfx, t).trim_end().to_string(), Action::Repeat, role(&th, rep_role)));
    out.push((glyphs::SHUFFLE.get(t).into(), Action::Shuffle, role(&th, shuf)));
    out
}

/// Draws the cover in `area` (real image, or half blocks) and returns the cells it used.
fn draw_cover(f: &mut Frame, area: Rect, st: &State, th: &Theme, place: &'static str) -> Rect {
    let area = area.intersection(f.area());
    let none = Rect { width: 0, height: 0, ..area };
    if st.cfg.covers == "off" || area.width < 2 || area.height < 1 {
        return none;
    }
    match st.covers.get(&st.cover_url) {
        // the real image only when nothing is drawn over it (an overlay hides it)
        Some(CoverSlot::Ready(p)) => match (&st.gfx, &st.overlay) {
            (Some(g), Overlay::None) => {
                g.draw(f, area, &st.cover_url, place, p);
                g.fit(area)
            }
            _ => {
                cover::draw(f.buffer_mut(), area, p, st.theme.truecolor);
                cover::fit(area)
            }
        },
        Some(CoverSlot::Loading) if area.height >= 3 => {
            put(f, row(area, 0), Paragraph::new(Span::styled(fit("…", area.width as usize), Style::default().fg(th.dim))));
            Rect { height: 1, ..area }
        }
        _ => none,
    }
}

fn buttons(f: &mut Frame, r: Rect, st: &State, _th: &Theme) -> u16 {
    let mut bx = r.x;
    for (i, (b, a, c)) in transport(st).into_iter().enumerate() {
        // icon + 2 spaces (font icons spill into the next cell)
        let label = format!("{b}  ");
        let lw = label.width() as u16;
        if bx + lw > r.right() {
            break;
        }
        let rr = Rect { x: bx, y: r.y, width: lw, height: 1 };
        put(f, rr, Paragraph::new(label).style(Style::default().fg(c)));
        st.hits.borrow_mut().buttons.push((rr, a));
        bx += lw + if i == 2 { 1 } else { 0 };
    }
    bx - r.x
}

/// Now Playing (state C), left side: big cover (top, padded), then title, artist, album, transport,
/// progress and volume right under it. "← Início (b)" in the title goes back to browsing.
pub fn now_panel(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let t = tier(st);
    let (head, offs) = components::row(
        vec![ptitle(&tr("Tocando"), st.focus == Focus::Now, st, th), components::back_button(&tr("Início"), "b", th, t)],
        1,
        th,
    );
    let back_w = head.width - offs[1];
    let mut spans = head.spans;
    spans.push(Span::raw(" "));
    let inner = panel(f, r, st, th, Focus::Now, Line::from(spans), None);
    let bx = r.x + 1 + offs[1];
    if bx + back_w + 1 < r.right() {
        st.hits.borrow_mut().buttons.push((Rect { x: bx, y: r.y, width: back_w, height: 1 }, Action::Browse));
    }
    if inner.width < 3 || inner.height == 0 {
        return;
    }
    let tx = Rect { x: inner.x + 1, width: inner.width - 2, ..inner };
    let w = tx.width as usize;
    let Some(x) = st.queue.current() else {
        put(f, tx, Paragraph::new(Span::styled(fit(&tr("Carregando…"), w), Style::default().fg(th.dim))));
        return;
    };
    // explicit layout: the text block (title, artist, album, a gap, transport, progress + volume)
    // sits at the bottom; the cover takes all the height above it (square, centred). Sixel pixels
    // are not cells, so the two rects never share a row.
    let text_h = 6u16;
    let cover_h = inner.height.saturating_sub(text_h + 1);
    let mut y = inner.y;
    if st.cfg.covers != "off" && cover_h >= 4 {
        let cr = Rect { x: tx.x, y: inner.y + 1, width: tx.width, height: cover_h - 1 };
        draw_cover(f, cr, st, th, "now");
        st.hits.borrow_mut().cover = Some(cr);
        y = inner.y + cover_h + 1;
    }
    st.hits.borrow_mut().now_text = Some(Rect { y, height: inner.bottom().saturating_sub(y), ..tx });
    let at = |i: u16| Rect { y: y + i, height: 1, ..tx };
    let fits = |i: u16| y + i < inner.bottom();
    let album = x["album"].as_str().filter(|a| !crate::model::redundant(a, x["title"].as_str().unwrap_or(""))).unwrap_or("");
    let lines: [(String, Style); 3] = [
        (x["title"].as_str().unwrap_or("").to_string(), Style::default().fg(th.accent).add_modifier(Modifier::BOLD)),
        (crate::model::song_sub(x), Style::default().fg(th.fg)),
        (album.to_string(), Style::default().fg(th.dim)),
    ];
    for (i, (t, s)) in lines.iter().enumerate() {
        if fits(i as u16) {
            let spans = if i == 0 { title_spans(t, *s, w, st, th).0 } else { vec![Span::styled(fit(t, w), *s)] };
            put(f, at(i as u16), Paragraph::new(Line::from(spans)));
        }
    }
    if fits(4) {
        buttons(f, at(4), st, th);
    }
    if fits(5) {
        // progress with the volume at its right end (compact), when there is room for both
        let row = at(5);
        let vw = 17u16;
        if row.width >= 40 {
            progress_line(f, Rect { width: row.width - vw - 2, ..row }, st, th);
            volume_line(f, Rect { x: row.right() - vw, width: vw, ..row }, st, th);
        } else {
            progress_line(f, row, st, th);
        }
    }
}

/// Compact Tocando strip (state B, and the narrow Now Playing header): small cover, title — artist,
/// progress, transport + volume. Enter / click opens Now Playing.
pub fn now_compact(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    // the browse strip has no title or rule (its tone sets it apart): only the [o] ⤢ "open" button
    // at the top right
    let strip = st.view == crate::app::View::Browse;
    let title = if strip { Line::default() } else { title_line(ptitle(&tr("Tocando"), st.focus == Focus::Now, st, th), false) };
    let inner = panel(f, r, st, th, Focus::Now, title, None);
    if inner.width < 8 || inner.height == 0 {
        return;
    }
    if strip {
        let p = components::hint("o", glyphs::EXPAND, if st.focus == Focus::Now { th.accent } else { th.dim }, tier(st));
        let br = Rect { x: r.right().saturating_sub(p.width + 2), y: r.y, width: p.width, height: 1 };
        put(f, br, Paragraph::new(Line::from(p.spans)));
        st.hits.borrow_mut().buttons.push((br.intersection(f.area()), Action::NowView));
    }
    let Some(x) = st.queue.current() else {
        put(f, row(inner, 0), Paragraph::new(Span::styled(fit(&format!(" {}", tr("Carregando…")), inner.width as usize), Style::default().fg(th.dim))));
        return;
    };
    let cw = (inner.height * 2).min(inner.width / 4);
    let c = draw_cover(f, Rect { x: inner.x + 1, width: cw, ..inner }, st, th, "strip");
    let tx0 = if c.width > 0 { c.right() + 2 } else { inner.x + 1 };
    let tx = Rect { x: tx0, width: inner.right().saturating_sub(tx0 + 1), height: 1, ..inner };
    let w = tx.width as usize;
    let t = x["title"].as_str().unwrap_or("");
    let a = crate::model::song_sub(x);
    let (mut spans, used) = title_spans(t, Style::default().fg(th.accent).add_modifier(Modifier::BOLD), w, st, th);
    if used + 3 < w && !a.is_empty() {
        spans.push(Span::styled(format!(" — {}", fit(&a, w - used - 3)), Style::default().fg(th.fg)));
    }
    put(f, tx, Paragraph::new(Line::from(spans)));
    if inner.height >= 2 {
        progress_line(f, Rect { y: tx.y + 1, ..tx }, st, th);
    }
    if inner.height >= 3 {
        let br = Rect { y: tx.y + 2, ..tx };
        let used = buttons(f, br, st, th);
        let vw = 15u16;
        if used + vw + 2 <= br.width {
            volume_line(f, Rect { x: br.right() - vw, width: vw, ..br }, st, th);
        }
    }
}

/// "1:12 ━━━●──── 3:41" (click/drag seeks), or the ad state with YouTube's Skip button.
fn progress_line(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let t_ = tier(st);
    if st.now.ad {
        ad_line(f, r, st, th);
        return;
    }
    let (t, d) = st.time_text();
    let tw = (t.width() + d.width() + 2) as u16;
    let bar_w = r.width.saturating_sub(tw);
    let frac = if st.now.dur > 0.0 { (st.now.pos() / st.now.dur).clamp(0.0, 1.0) } else { 0.0 };
    let mut spans = vec![Span::styled(format!("{t} "), Style::default().fg(th.fg))];
    if bar_w > 0 {
        spans.extend(components::slider(bar_w, frac, th.accent, th, t_).spans);
        st.hits.borrow_mut().progress = Some(Rect { x: r.x + t.width() as u16 + 1, y: r.y, width: bar_w, height: 1 }.intersection(r));
    }
    spans.push(Span::styled(format!(" {d}"), Style::default().fg(th.fg)));
    put(f, r, Paragraph::new(Line::from(spans)));
}

/// "AD 0:12" chip (the countdown when YouTube reports it), for the title line during an ad.
fn ad_chip(st: &State, th: &Theme) -> Option<components::Piece> {
    if !st.now.ad {
        return None;
    }
    let t = tier(st);
    let (_, left) = st.now.ad_cd;
    let b = glyphs::ad_badge(t, (left >= 0).then_some(left as u32), false);
    let fill = role(th, b.role);
    Some(components::pill(&b.text, th.on(fill), fill, th.bg, t, true))
}

/// The title with the AD chip before it during an ad, cut to `w` columns.
fn title_spans(title: &str, style: Style, w: usize, st: &State, th: &Theme) -> (Vec<Span<'static>>, usize) {
    let mut spans = vec![];
    let mut used = 0;
    if let Some(c) = ad_chip(st, th).filter(|c| (c.width as usize) + 4 < w) {
        used = c.width as usize + 1;
        spans.extend(c.spans);
        spans.push(Span::raw(" "));
    }
    // "IA" after the title when YouTube labels the track made with AI
    let ai = (crate::model::ai_scan() && st.now.ai || st.queue.current().is_some_and(crate::model::is_ai)).then(|| components::chip(&glyphs::ai_badge().text, th.on(th.dim), th.dim, th, tier(st)));
    let ai = ai.filter(|c| used + c.width as usize + 6 < w);
    let t = fit(title, w - used - ai.as_ref().map(|c| c.width as usize + 1).unwrap_or(0));
    used += t.width();
    spans.push(Span::styled(t, style));
    if let Some(c) = ai {
        used += c.width as usize + 1;
        spans.push(Span::raw(" "));
        spans.extend(c.spans);
    }
    (spans, used)
}

/// During an ad: the ad's own progress in the warn colour, then "» Pular" (YouTube's own Skip
/// button, clickable, key S) once YouTube offers it, or how long until it does.
fn ad_line(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let t = tier(st);
    let warn = role(th, glyphs::Role::Warn);
    let mut tail = components::Piece { spans: vec![], width: 0 };
    let mut skip_w = 0;
    if st.now.can_skip {
        let b = glyphs::ad_badge(t, None, true);
        let mut p = components::pill(&b.text, th.on(warn), warn, th.bg, t, true);
        skip_w = p.width;
        p.spans.push(Span::raw(" "));
        let k = components::key("S", th.dim, t);
        p.width += 1 + k.width;
        p.spans.extend(k.spans);
        tail = p;
    } else if st.now.ad_cd.0 > 0 {
        let s = ytune_core::i18n::trf("Pular em {}s", &[&st.now.ad_cd.0.to_string()]);
        tail.width = s.width() as u16;
        tail.spans.push(Span::styled(s, Style::default().fg(th.dim)));
    }
    let (at, d) = st.now.ad_pos;
    let frac = if d > 0.0 { (at / d).clamp(0.0, 1.0) } else { 0.0 };
    let label = if d > 0.0 { format!("{} ", crate::model::fmt_t((d - at).max(0.0))) } else { "AD ".to_string() };
    let bar_w = r.width.saturating_sub(label.width() as u16 + if tail.width > 0 { tail.width + 1 } else { 0 });
    let mut spans = vec![Span::styled(label.clone(), Style::default().fg(warn))];
    if bar_w > 2 {
        spans.extend(components::slider(bar_w, frac, warn, th, t).spans);
    }
    if tail.width > 0 {
        let x = r.x + label.width() as u16 + if bar_w > 2 { bar_w } else { 0 } + 1;
        spans.push(Span::raw(" "));
        if st.now.can_skip {
            st.hits.borrow_mut().buttons.push((Rect { x, width: skip_w, ..r }.intersection(r), Action::SkipAd));
        }
        spans.extend(tail.spans);
    }
    put(f, r, Paragraph::new(Line::from(spans)));
}

/// Speaker, slider and "75%" (click/drag/wheel on the slider sets it).
fn volume_line(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    // components::volume = icon + 2 spaces, the slider, " NNN%"
    let slots = r.width.saturating_sub(8).clamp(3, 12);
    let p = match &st.vol_edit {
        Some((text, _)) => components::volume_editing(slots, st.now.volume, st.now.muted, text, th, tier(st)),
        None => components::volume(slots, st.now.volume, st.now.muted, th, tier(st)),
    };
    put(f, r, Paragraph::new(Line::from(p.spans)));
    let mut hits = st.hits.borrow_mut();
    hits.volume = Some(Rect { x: r.x + 3, width: slots, ..r }.intersection(r));
    // " NNN%": a click types the value
    let pct = Rect { x: r.x + 3 + slots + 1, width: 4, ..r }.intersection(r);
    hits.vol_pct = (pct.width > 0).then_some(pct);
}

/// Narrow browse: 2 lines, "▶ Title — Artist" and the progress bar. Click opens Now Playing.
pub fn now_strip(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let r = r.intersection(f.area());
    if r.width < 8 || r.height == 0 {
        return;
    }
    st.hits.borrow_mut().panels.push((r, Focus::Now));
    let Some(x) = st.queue.current() else { return };
    let play = if st.now.playing { glyphs::PAUSE.get(tier(st)) } else { glyphs::PLAY.get(tier(st)) };
    let btn = Rect { x: r.x, width: 3, height: 1, ..r };
    let style = if st.focus == Focus::Now { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.accent) };
    put(f, btn, Paragraph::new(format!(" {play} ")).style(style));
    st.hits.borrow_mut().buttons.push((btn, Action::Toggle));
    let text_w = r.width.saturating_sub(4) as usize;
    let t = x["title"].as_str().unwrap_or("");
    let a = crate::model::song_sub(x);
    let (mut spans, used) = title_spans(t, Style::default().fg(th.fg).add_modifier(Modifier::BOLD), text_w, st, th);
    if used + 3 < text_w && !a.is_empty() {
        spans.push(Span::styled(format!(" — {}", fit(&a, text_w - used - 3)), Style::default().fg(th.dim)));
    }
    put(f, Rect { x: r.x + 4, width: text_w as u16, height: 1, ..r }, Paragraph::new(Line::from(spans)));
    if r.height >= 2 {
        progress_line(f, Rect { x: r.x + 1, y: r.y + 1, width: r.width - 2, height: 1 }, st, th);
    }
}
