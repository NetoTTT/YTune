// "Salvar fila": the TUI version of the desktop modal. Songs on the left, playlists (with a search)
// on the right, each scrolling on its own; an options bar under both. Narrow terminals stack the
// columns (playlists first). Covers are not drawn: list rows in the TUI are text only (images are
// for cards and Now Playing), so the modal follows the lists.
use super::components::{self, Piece};
use super::glyphs::{self, Tier};
use super::theme::Theme;
use super::{boxed, centered, fit, put, tier};
use crate::app::save::{Col, SaveDlg, SaveHit, PRIVACY};
use crate::app::State;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;
use ytune_core::i18n::{tr, trf};

/// Below this width the columns are stacked.
pub const STACK_BELOW: u16 = 80;

pub fn draw(f: &mut Frame, area: Rect, st: &State, s: &SaveDlg, th: &Theme) {
    let t = tier(st);
    let wide = area.width >= STACK_BELOW;
    // tall enough for the longer column (and the form), not more
    let rows = if wide { (1 + 2 * s.songs.len()).max(2 + s.playlists.len()) } else { 3 + 2 * s.songs.len() + 2 + s.playlists.len() };
    let want = rows.max(8) as u16 + 5;
    let (w, h) = if wide { (area.width.saturating_sub(4).min(110), area.height.saturating_sub(2).min(want).min(26)) } else { (area.width, area.height.min(want + 2)) };
    let r = centered(area, w, h);
    let inner = boxed(f, r, &tr("Salvar fila"), th);
    let mut hits = vec![(r, SaveHit::Modal)];
    if inner.width < 12 || inner.height < 5 {
        st.hits.borrow_mut().save = hits;
        return;
    }
    let bar = bar_lines(s, inner.width.saturating_sub(2), th, t);
    let err_h = u16::from(!s.error.is_empty());
    let bottom_h = 1 + bar.len() as u16 + err_h;
    let body = Rect { height: inner.height.saturating_sub(bottom_h), ..inner };
    let line_c = th.accent;
    let set = |f: &mut Frame, x: u16, y: u16, sym: &str| {
        if let Some(c) = f.buffer_mut().cell_mut((x, y)) {
            c.set_symbol(sym).set_fg(line_c).set_bg(th.panel);
        }
    };
    // the rule over the bar, joined to the border
    let sep_y = body.bottom();
    for x in r.x..r.right() {
        set(f, x, sep_y, "─");
    }
    set(f, r.x, sep_y, "├");
    set(f, r.right() - 1, sep_y, "┤");
    if wide {
        let lw = (body.width.saturating_sub(1)) / 2;
        let vx = body.x + lw;
        for y in body.y..body.bottom() {
            set(f, vx, y, "│");
        }
        set(f, vx, r.y, "┬");
        set(f, vx, sep_y, "┴");
        let left = Rect { width: lw, ..body };
        let right = Rect { x: vx + 1, width: body.right().saturating_sub(vx + 1), ..body };
        songs(f, left, s, th, &mut hits);
        lists(f, right, s, th, t, &mut hits);
    } else {
        // playlists first, then the songs, under a rule
        let lh = (body.height * 3 / 5).max(4).min(body.height);
        let top = Rect { height: lh, ..body };
        let mid = body.y + lh;
        if mid < body.bottom() {
            for x in r.x..r.right() {
                set(f, x, mid, "─");
            }
            set(f, r.x, mid, "├");
            set(f, r.right() - 1, mid, "┤");
        }
        let low = Rect { y: mid + 1, height: body.bottom().saturating_sub(mid + 1), ..body };
        lists(f, top, s, th, t, &mut hits);
        songs(f, low, s, th, &mut hits);
    }
    // the bar
    let bx = inner.x + 1;
    for (i, line) in bar.iter().enumerate() {
        let y = sep_y + 1 + i as u16;
        for (x, p, hit) in line {
            let pr = Rect { x: bx + x, y, width: p.width, height: 1 };
            put(f, pr, Paragraph::new(Line::from(p.spans.clone())));
            if let Some(h) = hit {
                hits.push((pr, *h));
            }
        }
    }
    if err_h > 0 {
        let y = inner.bottom() - 1;
        put(f, Rect { x: bx, y, width: inner.width.saturating_sub(2), height: 1 }, Paragraph::new(Span::styled(fit(&s.error, inner.width as usize - 2), Style::default().fg(th.accent))));
    }
    st.hits.borrow_mut().save = hits;
}

/// The offset that keeps `sel` in a view of `vis` rows over `n`.
fn window(sel: usize, off: usize, vis: usize, n: usize) -> usize {
    let vis = vis.max(1);
    let mut o = off.min(n.saturating_sub(vis));
    if sel < o {
        o = sel;
    }
    if sel >= o + vis {
        o = sel + 1 - vis;
    }
    o
}

fn head_style(focused: bool, th: &Theme) -> Style {
    Style::default().fg(if focused { th.accent } else { th.fg }).add_modifier(Modifier::BOLD)
}

/// Left column: number, title and artist of each song (2 lines).
fn songs(f: &mut Frame, r: Rect, s: &SaveDlg, th: &Theme, hits: &mut Vec<(Rect, SaveHit)>) {
    if r.height == 0 || r.width < 4 {
        return;
    }
    let x = r.x + 1;
    let w = r.width.saturating_sub(2) as usize;
    let focused = s.col == Col::Songs && s.form.is_none();
    let head = trf("Músicas que serão salvas ({})", &[s.songs.len().to_string().as_str()]);
    put(f, Rect { x, y: r.y, width: w as u16, height: 1 }, Paragraph::new(Span::styled(fit(&head, w), head_style(focused, th))));
    let lr = Rect { x: r.x, y: r.y + 1, width: r.width, height: r.height.saturating_sub(1) };
    if lr.height == 0 {
        return;
    }
    if s.songs.is_empty() {
        if !s.loading {
            put(f, Rect { x, width: w as u16, height: 1, ..lr }, Paragraph::new(Span::styled(fit(&tr("Nada tocou ainda nesta fila."), w), Style::default().fg(th.dim))));
        }
        return;
    }
    let vis = (lr.height as usize / 2).max(1);
    s.song_vis.set(vis);
    let off = window(s.song_sel, s.song_off.get(), vis, s.songs.len());
    s.song_off.set(off);
    hits.push((lr, SaveHit::Songs));
    let mut lines = vec![];
    for (i, x_) in s.songs.iter().enumerate().skip(off).take(vis) {
        let sel = focused && i == s.song_sel;
        let base = if sel { Style::default().bg(th.sel_bg) } else { Style::default() };
        let num = format!("{:>2} ", i + 1);
        let tw = w.saturating_sub(num.width());
        let title = fit(x_["title"].as_str().unwrap_or(""), tw);
        let artist = fit(x_["artist"].as_str().unwrap_or(""), tw);
        let pad = |t: &str| " ".repeat(tw.saturating_sub(t.width()));
        lines.push(Line::from(vec![
            Span::styled(num.clone(), base.fg(th.dim)),
            Span::styled(title.clone(), base.fg(th.fg)),
            Span::styled(pad(&title), base),
        ]));
        lines.push(Line::from(vec![
            Span::styled(" ".repeat(num.width()), base),
            Span::styled(artist.clone(), base.fg(th.dim)),
            Span::styled(pad(&artist), base),
        ]));
    }
    put(f, Rect { x, width: w as u16, ..lr }, Paragraph::new(lines));
}

/// Right column: header with "+ Nova", the search field and the playlists; or the new-playlist form.
fn lists(f: &mut Frame, r: Rect, s: &SaveDlg, th: &Theme, t: Tier, hits: &mut Vec<(Rect, SaveHit)>) {
    if r.height == 0 || r.width < 4 {
        return;
    }
    let x = r.x + 1;
    let w = r.width.saturating_sub(2);
    let row = |i: u16| Rect { x, y: r.y + i, width: w, height: 1 };
    if let Some(form) = &s.form {
        put(f, row(0), Paragraph::new(Span::styled(fit(&tr("Nova playlist"), w as usize), head_style(true, th))));
        if r.height > 2 {
            let label = format!("{}: ", tr("Nome"));
            let mut title = form.title.text.clone();
            title.push('▏');
            let tw = (w as usize).saturating_sub(label.width());
            put(f, row(2), Paragraph::new(Line::from(vec![Span::styled(label, Style::default().fg(th.dim)), Span::styled(fit(&title, tw), Style::default().fg(th.fg))])));
        }
        if r.height > 3 {
            let label = format!("{}: ", tr("Privacidade"));
            let val = format!("‹ {} ›", tr(PRIVACY[form.privacy].1));
            let lw = label.width() as u16;
            put(f, row(3), Paragraph::new(Line::from(vec![Span::styled(label, Style::default().fg(th.dim)), Span::styled(val.clone(), Style::default().fg(th.accent))])));
            hits.push((Rect { x: x + lw, y: r.y + 3, width: (val.width() as u16).min(w.saturating_sub(lw)), height: 1 }, SaveHit::Privacy));
        }
        if r.height > 5 {
            let hint = format!("Tab {} · Esc {}", tr("privacidade"), tr("voltar"));
            put(f, row(5), Paragraph::new(Span::styled(fit(&hint, w as usize), Style::default().fg(th.dim))));
        }
        return;
    }
    let focused = s.col == Col::Lists;
    // header: "Playlists" and, at the right, "+ Nova [n]"
    let mut new_w = 0;
    if s.signed_in && !s.loading {
        let mut b = components::pill(&format!("{} {}", glyphs::ADD.get(t), tr("Nova")), th.on(th.side), th.side, th.panel, t, false);
        let k = components::key("n", th.dim, t);
        b.spans.push(Span::raw(" "));
        b.spans.extend(k.spans);
        b.width += 1 + k.width;
        if b.width + 6 < w {
            new_w = b.width;
            let br = Rect { x: x + w - b.width, y: r.y, width: b.width, height: 1 };
            put(f, br, Paragraph::new(Line::from(b.spans)));
            hits.push((br, SaveHit::New));
        }
    }
    let hw = w.saturating_sub(new_w + 1) as usize;
    put(f, Rect { width: hw as u16, ..row(0) }, Paragraph::new(Span::styled(fit(&tr("Playlists"), hw), head_style(focused, th))));
    if r.height < 2 {
        return;
    }
    if s.loading {
        put(f, row(1), Paragraph::new(Span::styled(fit(&tr("Carregando playlists…"), w as usize), Style::default().fg(th.dim))));
        return;
    }
    if !s.signed_in {
        let lines: Vec<Line> = super::views::wrap(&tr("Entre na sua conta do YouTube Music para salvar a fila."), w as usize)
            .into_iter()
            .map(|l| Line::from(Span::styled(l, Style::default().fg(th.fg))))
            .collect();
        put(f, Rect { height: r.height - 1, ..row(1) }, Paragraph::new(lines));
        return;
    }
    // search field
    let icon = glyphs::SEARCH.get(t);
    let field = if s.query.text.is_empty() && !s.typing {
        Span::styled(format!("{}…", tr("Buscar playlist")), Style::default().fg(th.dim).bg(th.bg))
    } else {
        let mut q = s.query.text.clone();
        if s.typing {
            q.push('▏');
        }
        Span::styled(q, Style::default().fg(th.fg).bg(th.bg))
    };
    let ic = Style::default().fg(if s.typing { th.accent } else { th.dim }).bg(th.bg);
    let used = icon.width() + 2 + field.content.width();
    let field = Span::styled(fit(&field.content, (w as usize).saturating_sub(icon.width() + 2)), field.style);
    let fill = Span::styled(" ".repeat((w as usize).saturating_sub(used)), Style::default().bg(th.bg));
    put(f, row(1), Paragraph::new(Line::from(vec![Span::styled(format!("{icon} "), ic), field, Span::styled(" ", Style::default().bg(th.bg)), fill])));
    hits.push((row(1), SaveHit::Search));
    let lr = Rect { x: r.x, y: r.y + 2, width: r.width, height: r.height.saturating_sub(2) };
    if lr.height == 0 {
        return;
    }
    let shown = s.shown();
    if shown.is_empty() {
        let msg = if s.playlists.is_empty() { tr("Nenhuma playlist ainda: crie uma nova.") } else { tr("Nenhuma playlist com esse nome") };
        put(f, Rect { height: 1, ..row(2) }, Paragraph::new(Span::styled(fit(&msg, w as usize), Style::default().fg(th.dim))));
        return;
    }
    let vis = lr.height as usize;
    s.list_vis.set(vis);
    let off = window(s.sel, s.list_off.get(), vis, shown.len());
    s.list_off.set(off);
    hits.push((lr, SaveHit::Lists));
    let ww = w as usize;
    let lines: Vec<Line> = shown
        .iter()
        .enumerate()
        .skip(off)
        .take(vis)
        .map(|(i, &pi)| {
            let p = &s.playlists[pi];
            let sel = i == s.sel;
            let base = if sel && focused { Style::default().bg(th.sel_bg) } else { Style::default() };
            let mark = if sel { format!("{} ", glyphs::CHEVRON.get(t)) } else { "  ".to_string() };
            let count = fit(p["count_text"].as_str().unwrap_or(""), ww / 3);
            let nw = ww.saturating_sub(mark.width() + count.width() + 1);
            let name = fit(p["title"].as_str().unwrap_or(""), nw);
            let gap = ww.saturating_sub(mark.width() + name.width() + count.width());
            Line::from(vec![
                Span::styled(mark, base.fg(th.accent)),
                Span::styled(name, if sel { base.fg(th.fg).add_modifier(Modifier::BOLD) } else { base.fg(th.fg) }),
                Span::styled(" ".repeat(gap), base),
                Span::styled(count, base.fg(th.dim)),
            ])
        })
        .collect();
    put(f, Rect { x, width: w, ..lr }, Paragraph::new(lines));
}

/// The bar's items laid out in lines of `w` cells: the options from the left, the actions
/// right-aligned (on the last line when they fit). (x, piece, click).
fn bar_lines(s: &SaveDlg, w: u16, th: &Theme, t: Tier) -> Vec<Vec<(u16, Piece, Option<SaveHit>)>> {
    let txt = |t: String, st: Style| {
        let width = t.width() as u16;
        Piece { spans: vec![Span::styled(t, st)], width }
    };
    let join = |mut a: Piece, b: Piece| {
        a.width += b.width;
        a.spans.extend(b.spans);
        a
    };
    let mut left: Vec<(Piece, Option<SaveHit>)> = vec![];
    if s.form.is_none() && s.signed_in {
        left.push((txt(format!("{}:", tr("Opções")), Style::default().fg(th.dim)), None));
        for (i, o) in s.options().into_iter().enumerate() {
            let mark = if o.on { "●" } else { "○" };
            let p = join(components::key(&o.key.to_string(), th.dim, t), txt(format!(" {mark} {}", o.label), Style::default().fg(if o.on { th.accent } else { th.fg })));
            left.push((p, Some(SaveHit::Opt(i))));
        }
    }
    let mut right: Vec<(Piece, Option<SaveHit>)> = vec![];
    if s.busy {
        right.push((txt(tr("Salvando…"), Style::default().fg(th.dim)), None));
    } else {
        let close = if s.form.is_some() { tr("Voltar") } else { tr("fechar") };
        right.push((join(components::key("Esc", th.dim, t), txt(format!(" {close}"), Style::default().fg(th.dim))), Some(SaveHit::Close)));
        let (label, hit) = if !s.signed_in {
            (tr("entrar"), SaveHit::Login)
        } else if s.form.is_some() {
            (tr("Criar e salvar"), SaveHit::Save)
        } else {
            (tr("Salvar"), SaveHit::Save)
        };
        if !s.loading {
            let p = join(components::pill(&label, th.on(th.accent), th.accent, th.panel, t, true), join(txt(" ".into(), Style::default()), components::key("Enter", th.dim, t)));
            right.push((p, Some(hit)));
        }
    }
    const GAP: u16 = 2;
    let mut lines: Vec<Vec<(u16, Piece, Option<SaveHit>)>> = vec![vec![]];
    let mut x = 0;
    for (p, h) in left {
        if x > 0 && x + p.width > w {
            lines.push(vec![]);
            x = 0;
        }
        let pw = p.width;
        lines.last_mut().unwrap().push((x, p, h));
        x += pw + GAP;
    }
    let rw: u16 = right.iter().map(|(p, _)| p.width).sum::<u16>() + GAP * right.len().saturating_sub(1) as u16;
    if x > 0 && x + rw > w {
        lines.push(vec![]);
    }
    let mut rx = w.saturating_sub(rw);
    for (p, h) in right {
        let pw = p.width;
        lines.last_mut().unwrap().push((rx, p, h));
        rx += pw + GAP;
    }
    lines
}
