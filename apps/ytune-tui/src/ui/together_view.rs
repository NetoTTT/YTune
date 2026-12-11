// "Ouvir junto" screen (center panel, client mode). Not in a room: how to create or join one. In a
// room: the code and status, the members, the room rules (the host changes them with keys), then
// the shared room queue ("requests" mode) or the suggestions ("host" mode), each entry with who
// sent it; the cursor row is highlighted; the screen's keys at the bottom.
use super::components;
use super::theme::Theme;
use super::{fit, panel, put, tier, title_style};
use crate::app::{Focus, State};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;
use ytune_core::i18n::tr;

pub fn together(f: &mut Frame, r: Rect, st: &State, th: &Theme) {
    let t = &st.together;
    let tr_ = tier(st);
    let title = Line::from(Span::styled(format!(" {} ", components::brush(&tr("Ouvir junto"), tr_)), title_style(st, th, Focus::Main)));
    let inner = panel(f, r, st, th, Focus::Main, title, None);
    if inner.width < 10 || inner.height == 0 {
        return;
    }
    let w = inner.width.saturating_sub(2) as usize;
    let head = |s: String| Line::from(Span::styled(s, Style::default().fg(th.fg).add_modifier(Modifier::BOLD)));
    let dim = |s: String| Line::from(Span::styled(s, Style::default().fg(th.dim)));
    let mut lines: Vec<Line> = vec![dim(t.status_line()), Line::raw("")];
    if !t.in_room() {
        lines.push(Line::from(tr("Ouça com amigos: cada um toca no próprio player, em sincronia com o anfitrião.")));
    } else {
        let code = if t.code.is_empty() { "······".to_string() } else { t.code.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" ") };
        let role = if t.host() {
            tr("Você é o anfitrião")
        } else if t.dj() {
            tr("Você é DJ nesta sessão")
        } else {
            tr("Você é convidado")
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{}  ", tr("Código")), Style::default().fg(th.dim)),
            Span::styled(code, Style::default().fg(th.accent).add_modifier(Modifier::BOLD)),
            Span::styled(format!("   {role}"), Style::default().fg(th.dim)),
        ]));
        lines.push(Line::raw(""));
        // members on one line; DJs get a badge, the host's DJ key acts on the marked guest
        let picked = if t.host() { t.picked_member() } else { None };
        let mut ms = vec![Span::styled(format!("{}  ", tr("Membros")), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))];
        for (i, (id, n, h)) in t.members.iter().enumerate() {
            if i > 0 {
                ms.push(Span::raw(", "));
            }
            let name = crate::app::together::Together::member_label(n, *h);
            let style = if picked == Some(i) { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.fg) };
            ms.push(Span::styled(name, style));
            if t.is_dj(id) {
                ms.push(Span::styled(" [DJ]", Style::default().fg(th.accent).add_modifier(Modifier::BOLD)));
            }
        }
        lines.push(Line::from(ms));
        // the rules
        let on_off = |b: bool| if b { tr("sim") } else { tr("não") };
        let mode = if t.requests() { tr("Só músicas enviadas") } else { tr("Playlist do anfitrião") };
        let mut rules = vec![
            Span::styled(format!("{}  ", tr("Regras da sala")), Style::default().fg(th.fg).add_modifier(Modifier::BOLD)),
            Span::styled(mode, Style::default().fg(th.accent)),
            Span::styled(format!(" · {}: {}", tr("Aceitar envios"), on_off(t.settings.accept_sends)), Style::default().fg(th.dim)),
        ];
        if !t.requests() {
            rules.push(Span::styled(format!(" · {}: {}", tr("Tocar sugestões automaticamente"), on_off(t.settings.auto_play)), Style::default().fg(th.dim)));
        }
        lines.push(Line::from(rules));
        lines.push(Line::raw(""));
        // the room queue or the suggestions, with the sender
        let (name, empty) = if t.requests() { (tr("Fila da sala"), tr("Nenhuma música na fila da sala")) } else { (tr("Sugestões"), tr("Nenhuma sugestão ainda")) };
        lines.push(head(name));
        let list = t.list();
        if list.is_empty() {
            lines.push(dim(format!("  {empty}")));
        }
        for (i, e) in list.iter().enumerate() {
            let cur = i == t.sel.min(list.len() - 1) && st.focus == Focus::Main;
            let from = t.sender(e);
            let mut text = format!(" {}", crate::model::clean_text(&e.title));
            if !e.artist.is_empty() {
                text.push_str(&format!(" · {}", crate::model::clean_text(&e.artist)));
            }
            let dur = ytune_core::together::dur_text(e.dur);
            let num = if t.requests() { format!("{:>2}.", i + 1) } else { " •".to_string() };
            let right = if dur.is_empty() { format!("  {from}") } else { format!("  {dur}  {from}") };
            let room = w.saturating_sub(num.width() + right.width());
            let text = super::pad(&fit(&text, room), room);
            let style = if cur { Style::default().fg(th.on(th.accent)).bg(th.accent) } else { Style::default().fg(th.fg) };
            lines.push(Line::from(vec![
                Span::styled(num, Style::default().fg(th.dim)),
                Span::styled(text, style),
                Span::styled(right, Style::default().fg(th.dim)),
            ]));
        }
        if !t.can_send {
            lines.push(dim(format!("  {}", tr("A sala não está aceitando envios agora"))));
        }
    }
    lines.push(Line::raw(""));
    let mut keys = vec![];
    for (i, (k, what)) in st.together_hints().into_iter().enumerate() {
        if i > 0 {
            keys.push(Span::raw("  "));
        }
        keys.extend(components::key(k, th.accent, tr_).spans);
        keys.push(Span::styled(format!(" {what}"), Style::default().fg(th.dim)));
    }
    lines.push(Line::from(keys));
    let body = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    put(f, body, Paragraph::new(lines).wrap(Wrap { trim: false }));
}
