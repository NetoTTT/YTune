// Library > Local: the folder browser overlay. The current folder and how many songs it holds, its
// subfolders (Enter / click opens one, Backspace goes up), then Voltar, Adicionar esta pasta, Concluir.
use super::theme::Theme;
use super::{boxed, centered, components, fit, pad, put, tier};
use crate::app::folders::{FolderBrowser, FolderHit};
use crate::app::State;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use ytune_core::i18n::{tr, trf};

pub fn draw(f: &mut Frame, area: Rect, st: &State, b: &FolderBrowser, th: &Theme) {
    let t = tier(st);
    let r = centered(area, 76, area.height.saturating_sub(4).clamp(10, 26));
    let inner = boxed(f, r, &tr("Pastas de músicas"), th);
    let mut hits = vec![(r, FolderHit::Modal)];
    if inner.width < 12 || inner.height < 6 {
        st.hits.borrow_mut().folders.extend(hits);
        return;
    }
    let body = Rect { x: inner.x + 1, width: inner.width - 2, ..inner };
    let w = body.width as usize;
    let line = |i: u16| Rect { y: body.y + i, height: 1, ..body };
    put(f, line(0), Paragraph::new(Span::styled(fit(&b.where_(), w), Style::default().fg(th.fg).add_modifier(Modifier::BOLD))));
    let info = if !b.error.is_empty() {
        b.error.clone()
    } else if b.dir.is_none() {
        tr("Escolha um disco")
    } else {
        match b.songs {
            0 => tr("Nenhuma música nesta pasta"),
            1 => tr("1 música nesta pasta"),
            n => trf("{} músicas nesta pasta", &[&n.to_string()]),
        }
    };
    put(f, line(1), Paragraph::new(Span::styled(fit(&info, w), Style::default().fg(th.dim))));
    // the subfolders
    let list = Rect { y: body.y + 3, height: body.height.saturating_sub(5), ..body };
    let h = list.height as usize;
    if b.entries.is_empty() {
        put(f, list, Paragraph::new(Span::styled(tr("Sem subpastas"), Style::default().fg(th.dim))));
    } else if h > 0 {
        let mut off = b.off.get();
        if b.sel < off {
            off = b.sel;
        } else if b.sel >= off + h {
            off = b.sel + 1 - h;
        }
        off = off.min(b.entries.len().saturating_sub(h));
        b.off.set(off);
        let rows: Vec<Line> = b
            .entries
            .iter()
            .enumerate()
            .skip(off)
            .take(h)
            .map(|(i, (n, _))| {
                let text = pad(&format!(" {n}/"), w);
                if i == b.sel {
                    Line::from(Span::styled(text, Style::default().fg(th.on(th.accent)).bg(th.accent)))
                } else {
                    Line::from(Span::styled(text, Style::default().fg(th.fg)))
                }
            })
            .collect();
        put(f, list, Paragraph::new(rows));
        hits.push((list, FolderHit::Rows));
    }
    // the buttons
    let mut pieces = vec![];
    let at_top = b.dir.is_none() || (!cfg!(windows) && b.dir.as_deref() == Some(std::path::Path::new("/")));
    if !at_top {
        pieces.push((components::back_button(&tr("Voltar"), "Backspace", th, t), FolderHit::Up));
    }
    if b.dir.is_some() {
        pieces.push((components::button(&tr("Adicionar esta pasta"), "a", th.accent, th, t), FolderHit::Add));
    }
    pieces.push((components::button(&tr("Concluir"), "Esc", th.panel, th, t), FolderHit::Done));
    let y = body.bottom() - 1;
    let mut x = body.x;
    for (p, hit) in pieces {
        if x + p.width > body.right() {
            break;
        }
        let br = Rect { x, y, width: p.width, height: 1 };
        put(f, br, Paragraph::new(Line::from(p.spans)));
        hits.push((br, hit));
        x += p.width + 2;
    }
    st.hits.borrow_mut().folders.extend(hits);
}
