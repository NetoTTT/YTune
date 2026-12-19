// "Ouvir junto" screen (center panel, client mode). Not in a room: a landing with what it is and
// two buttons (create a room, join with a code). In a room: sections with aligned labels (Sala:
// code and role; Pessoas: the members, DJ badges; Regras: one line per rule with its value, the
// host's lines and buttons toggle it), the action buttons (send, leave), then the shared room queue
// ("requests" mode) or the suggestions ("host" mode) with who sent each entry, and the list's keys.
// Every button shows its key; buttons, rule lines and member rows are click areas (st.hits.together).
use super::components;
use super::glyphs::Tier;
use super::theme::Theme;
use super::{fit, pad, panel, put, tier, title_style};
use crate::app::together::TogetherHit;
use crate::app::{Focus, State};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;
use ytune_core::i18n::tr;

/// The keys the screen shows as buttons (left out of the hint line under the list).
const BUTTON_KEYS: &[&str] = &["c", "e", "u", "D", "M", "A", "P", "t", "x"];

/// The screen's rows, built top to bottom, with the click areas on them (row, x, width).
struct Out {
    lines: Vec<Line<'static>>,
    hits: Vec<(usize, u16, u16, TogetherHit)>,
}

impl Out {
    fn push(&mut self, l: Line<'static>) {
        self.lines.push(l);
    }

    fn blank(&mut self) {
        self.lines.push(Line::raw(""));
    }

    /// A click area on the next row pushed.
    fn hit_next(&mut self, x: u16, w: u16, h: TogetherHit) {
        self.hits.push((self.lines.len(), x, w, h));
    }

    /// Buttons from column `ind` on, wrapped to `w` columns (a label too long for a row is cut).
    fn buttons(&mut self, items: Vec<(String, &'static str, TogetherHit, bool)>, ind: u16, w: u16, th: &Theme, t: Tier) {
        let room = w.saturating_sub(ind).max(1);
        let mut spans: Vec<Span<'static>> = vec![];
        let mut x = ind;
        for (label, key, hit, primary) in items {
            let fill = if primary { th.accent } else { th.panel };
            let mut p = components::button(&label, key, fill, th, t);
            if p.width > room {
                let extra = p.width - label.width() as u16;
                p = components::button(&fit(&label, room.saturating_sub(extra) as usize), key, fill, th, t);
            }
            if x > ind && x + p.width > w {
                self.flush(&mut spans, ind);
                x = ind;
            }
            self.hits.push((self.lines.len(), x, p.width, hit));
            if !spans.is_empty() {
                spans.push(Span::raw("  "));
            }
            spans.extend(p.spans);
            x += p.width + 2;
        }
        self.flush(&mut spans, ind);
    }

    fn flush(&mut self, spans: &mut Vec<Span<'static>>, ind: u16) {
        if spans.is_empty() {
            return;
        }
        let mut l = vec![Span::raw(" ".repeat(ind as usize))];
        l.append(spans);
        self.lines.push(Line::from(l));
    }
}

pub fn together(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let tr_ = tier(st);
    let title = Line::from(vec![
        Span::styled(format!(" {} ", components::brush(&tr("Ouvir junto"), tr_)), title_style(st, th, Focus::Main)),
        Span::styled("BETA ", Style::default().fg(th.accent).add_modifier(Modifier::BOLD)),
    ]);
    let inner = panel(f, r, st, th, Focus::Main, title, None);
    if inner.width < 10 || inner.height == 0 {
        return;
    }
    let body = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    let w = body.width;
    let mut out = Out { lines: vec![], hits: vec![] };
    if st.together.in_room() {
        room(&mut out, st, th, w);
    } else {
        landing(&mut out, st, th, w);
    }
    // the click areas on the rows that are on screen
    let mut hits = st.hits.borrow_mut();
    for (row, x, bw, h) in out.hits {
        if row < body.height as usize && x < w {
            hits.together.push((Rect { x: body.x + x, y: body.y + row as u16, width: bw.min(w - x), height: 1 }, h));
        }
    }
    drop(hits);
    put(f, body, Paragraph::new(out.lines));
}

/// Not in a room: a heading (or why the last room ended), what it is, two buttons.
fn landing(out: &mut Out, st: &State, th: &Theme, w: u16) {
    let t = &st.together;
    let ws = w as usize;
    // the heading: "not in a room", or why the last room ended
    for l in super::views::wrap(&t.status_line(), ws) {
        out.push(Line::from(Span::styled(l, Style::default().fg(th.accent).add_modifier(Modifier::BOLD))));
    }
    out.blank();
    for l in super::views::wrap(&tr("Ouça com amigos: cada um toca no próprio player, em sincronia com o anfitrião."), ws) {
        out.push(Line::from(Span::styled(l, Style::default().fg(th.fg))));
    }
    out.blank();
    out.buttons(
        vec![(tr("Criar sala"), "c", TogetherHit::Key('c'), true), (tr("Entrar com um código"), "e", TogetherHit::Key('e'), false)],
        0,
        w,
        th,
        tier(st),
    );
}

/// In a room: Sala, Pessoas, Regras, the actions, then the room's list and its keys.
fn room(out: &mut Out, st: &State, th: &Theme, w: u16) {
    let t = &st.together;
    let tr_ = tier(st);
    let ws = w as usize;
    let (host, requests) = (t.host(), t.requests());
    let bold = Style::default().fg(th.fg).add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(th.dim);
    out.push(Line::from(Span::styled(fit(&t.status_line(), ws), dim)));
    out.blank();
    // labels in a column when there is room; else each label on its own row, the values under it
    let labels = [tr("Sala"), tr("Pessoas"), tr("Regras")];
    let lw = labels.iter().map(|l| l.width()).max().unwrap_or(0) + 3;
    let (lw, ind) = if ws >= 50 { (lw, lw as u16) } else { (0, 2) };
    let vw = w.saturating_sub(ind) as usize;
    // the first row of a section: the label in its column (or alone on a row), then the value
    let lead = |out: &mut Out, label: &str, first: bool| -> Span<'static> {
        if lw == 0 {
            if first {
                out.push(Line::from(Span::styled(fit(label, ws), bold)));
            }
            Span::raw("  ")
        } else if first {
            Span::styled(pad(label, lw), bold)
        } else {
            Span::raw(" ".repeat(lw))
        }
    };

    // Sala: the code, then the role (on the next row when they do not fit together)
    let code = if t.code.is_empty() { "······".to_string() } else { t.code.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" ") };
    let role = if host {
        tr("Você é o anfitrião")
    } else if t.dj() {
        tr("Você é DJ nesta sessão")
    } else {
        tr("Você é convidado")
    };
    let l = lead(out, &labels[0], true);
    // clicking the code copies it
    if !t.code.is_empty() {
        out.hit_next(ind, code.width() as u16, TogetherHit::Code);
    }
    let code_s = Span::styled(code.clone(), Style::default().fg(th.accent).add_modifier(Modifier::BOLD));
    if code.width() + 3 + role.width() <= vw {
        out.push(Line::from(vec![l, code_s, Span::styled(format!(" · {role}"), dim)]));
    } else {
        out.push(Line::from(vec![l, code_s]));
        let l = lead(out, &labels[0], false);
        out.push(Line::from(vec![l, Span::styled(fit(&role, vw), dim)]));
    }
    out.blank();

    // Pessoas: one member per row; the host picks the guest the DJ button acts on
    let picked = if host { t.picked_member() } else { None };
    let guests = t.guests();
    for (i, (id, n, h)) in t.members.iter().enumerate() {
        let l = lead(out, &labels[1], i == 0);
        let dj = t.is_dj(id);
        let badge = if dj { " [DJ]" } else { "" };
        // which YTune the member runs (a terminal has no icon font: a short tag)
        let app = match t.app_of(id) {
            "lite" => " · PC",
            "tui" => " · TUI",
            "android" => " · Android",
            _ => "",
        };
        let name = fit(&crate::app::together::Together::member_label(n, *h), vw.saturating_sub(badge.width() + app.width()));
        let style = if picked == Some(i) { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.fg) };
        if host && guests.contains(&i) {
            out.hit_next(ind, (name.width() + badge.width()) as u16, TogetherHit::Member(i));
        }
        let mut row = vec![l, Span::styled(name, style)];
        if !app.is_empty() {
            row.push(Span::styled(app, Style::default().fg(th.dim)));
        }
        if dj {
            row.push(Span::styled(badge, Style::default().fg(th.accent).add_modifier(Modifier::BOLD)));
        }
        out.push(Line::from(row));
    }
    if host && !guests.is_empty() {
        out.buttons(
            vec![(tr("Escolher membro"), "u", TogetherHit::Key('u'), false), (tr("Dar / tirar DJ"), "D", TogetherHit::Key('D'), false)],
            ind,
            w,
            th,
            tr_,
        );
    }
    out.blank();

    // Regras: one per row with its value; the host's row (and its button) toggles it
    let on_off = |b: bool| if b { tr("sim") } else { tr("não") };
    let flip = |b: bool| if b { tr("Desativar") } else { tr("Ativar") };
    let mode = if requests { tr("Só músicas enviadas") } else { tr("Playlist do anfitrião") };
    let mut rules = vec![(tr("Modo"), mode, "M", tr("Trocar")), (tr("Aceitar envios"), on_off(t.settings.accept_sends), "A", flip(t.settings.accept_sends))];
    if !requests {
        rules.push((tr("Tocar sugestões automaticamente"), on_off(t.settings.auto_play), "P", flip(t.settings.auto_play)));
    }
    for (i, (name, value, key, act)) in rules.into_iter().enumerate() {
        let k = key.chars().next().unwrap_or('M');
        let l = lead(out, &labels[2], i == 0);
        let text = fit(&format!("{name}: {value}"), vw);
        let (head, val) = text.split_once(": ").map(|(a, b)| (format!("{a}: "), b.to_string())).unwrap_or((text.clone(), String::new()));
        let mut row = vec![l, Span::styled(head, Style::default().fg(th.fg)), Span::styled(val, Style::default().fg(th.accent))];
        if !host {
            out.push(Line::from(row));
            continue;
        }
        let b = components::button(&act, key, th.panel, th, tr_);
        let tw = text.width() as u16;
        let row_y = out.lines.len();
        if tw as usize + 2 + b.width as usize <= vw {
            out.hits.push((row_y, ind, tw + 2 + b.width, TogetherHit::Key(k)));
            row.push(Span::raw("  "));
            row.extend(b.spans);
            out.push(Line::from(row));
        } else {
            out.hits.push((row_y, ind, tw, TogetherHit::Key(k)));
            out.push(Line::from(row));
            out.buttons(vec![(act, key, TogetherHit::Key(k), false)], ind, w, th, tr_);
        }
    }
    out.blank();

    // the actions: send the song, leave
    let mut acts = vec![];
    if t.can_send {
        let label = if t.dj() && t.can_control { tr("Adicionar à fila da sala") } else { tr("Enviar música") };
        acts.push((label, "t", TogetherHit::Send, true));
    }
    acts.push((tr("Sair da sala"), "x", TogetherHit::Key('x'), false));
    out.buttons(acts, 0, w, th, tr_);
    if !t.can_send {
        out.push(Line::from(Span::styled(fit(&tr("A sala não está aceitando envios agora"), ws), dim)));
    }
    out.blank();

    // the room queue or the suggestions: who sent each, who liked it
    let (name, empty) = if requests { (tr("Fila da sala"), tr("Nenhuma música na fila da sala")) } else { (tr("Sugestões"), tr("Nenhuma sugestão ainda")) };
    out.push(Line::from(Span::styled(fit(&name, ws), bold)));
    let list = t.list();
    if list.is_empty() {
        out.push(Line::from(Span::styled(fit(&format!("  {empty}"), ws), dim)));
    }
    for (i, e) in list.iter().enumerate() {
        let cur = i == t.sel.min(list.len() - 1) && st.focus == Focus::Main;
        let from = t.sender(e);
        let mut text = format!(" {}", crate::model::clean_text(&e.title));
        if !e.artist.is_empty() {
            text.push_str(&format!(" · {}", crate::model::clean_text(&e.artist)));
        }
        // who added / suggested it, after the artist (cut first when the row is narrow)
        text.push_str(&format!(" · {from}"));
        // who in the room liked it (v5), beside the duration
        let mark = crate::app::together::like_mark(t, &e.vid, super::glyphs::LIKE.get(tr_));
        let dur = ytune_core::together::dur_text(e.dur);
        let num = if requests { format!("{:>2}.", i + 1) } else { " •".to_string() };
        let right: String = [mark, dur].iter().filter(|s| !s.is_empty()).map(|s| format!("  {s}")).collect();
        let right = fit(&right, ws.saturating_sub(num.width() + 4));
        let room = ws.saturating_sub(num.width() + right.width());
        let text = pad(&fit(&text, room), room);
        let style = if cur { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.fg) };
        out.push(Line::from(vec![Span::styled(num, dim), Span::styled(text, style), Span::styled(right, dim)]));
    }

    // the list's keys (the others are on the buttons), wrapped by whole hints
    let hints: Vec<_> = st.together_hints().into_iter().filter(|(k, _)| !BUTTON_KEYS.contains(k)).collect();
    if hints.is_empty() {
        return;
    }
    out.blank();
    let mut spans: Vec<Span<'static>> = vec![];
    let mut x = 0u16;
    for (k, what) in hints {
        let mut p = components::key(k, th.accent, tr_);
        let what = format!(" {what}");
        let pw = p.width + what.width() as u16;
        if x > 0 && x + 2 + pw > w {
            out.push(Line::from(std::mem::take(&mut spans)));
            x = 0;
        }
        if x > 0 {
            spans.push(Span::raw("  "));
            x += 2;
        }
        spans.append(&mut p.spans);
        spans.push(Span::styled(fit(&what, w.saturating_sub(x + p.width) as usize), dim));
        x += pw;
    }
    out.push(Line::from(spans));
}

