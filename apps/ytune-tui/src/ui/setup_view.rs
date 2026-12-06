// The icon font setup screen (app/setup.rs): what is missing, the choices as keycaps, results.
use super::components;
use super::glyphs::Tier;
use super::theme::Theme;
use super::{fit, put};
use crate::app::setup::{Stage, INSTALL_CMD};
use crate::app::State;
use crate::fontsetup::FontState;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use ytune_core::i18n::tr;

pub fn draw(f: &mut Frame, area: Rect, st: &State, th: &Theme) {
    let Some(s) = &st.setup else { return };
    // the screen is about the font not showing: keycaps and icons in Unicode
    let t = if st.cfg.icons == "ascii" { Tier::Ascii } else { Tier::Unicode };
    let w = area.width.saturating_sub(8).min(84);
    let r = Rect { x: area.x + (area.width.saturating_sub(w)) / 2, y: area.y + 1, width: w, height: area.height.saturating_sub(2) };
    let dim = Style::default().fg(th.dim);
    let text = Style::default().fg(th.fg);
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(tr("Ícones do YTune"), Style::default().fg(th.accent).add_modifier(Modifier::BOLD))),
        Line::from(""),
    ];
    let para = |lines: &mut Vec<Line>, s: String, st: Style| lines.push(Line::from(Span::styled(s, st)));
    let choice = |lines: &mut Vec<Line>, k: &str, label: String| {
        let mut sp = vec![Span::raw("  ")];
        sp.extend(components::key(k, th.accent, t).spans);
        sp.push(Span::styled(format!("  {label}"), text));
        lines.push(Line::from(sp));
    };
    match s.stage {
        Stage::Intro => {
            para(&mut lines, tr("O YTune desenha botões, capas e teclas com uma fonte própria de ícones (YTune TUI Icons)."), text);
            let why = match s.state {
                FontState::NotInstalled => tr("Ela ainda não está instalada."),
                _ => tr("Ela está instalada, mas este terminal não a usa."),
            };
            para(&mut lines, why, text);
            lines.push(Line::from(""));
            choice(&mut lines, "I", tr("instalar agora"));
            choice(&mut lines, "C", format!("{} ({INSTALL_CMD})", tr("copiar o comando")));
            choice(&mut lines, "U", tr("usar o modo Unicode (lembrado)"));
            choice(&mut lines, "Q", tr("sair"));
        }
        Stage::AskCmd => {
            para(&mut lines, tr("Instalar os comandos ytune e yt (pasta do usuário + PATH)?"), text);
            para(&mut lines, tr("Terminais novos passam a achar os comandos; nada precisa de administrador."), dim);
            lines.push(Line::from(""));
            choice(&mut lines, &crate::app::setup::yes_key(), tr("sim"));
            choice(&mut lines, "N", tr("não"));
        }
        Stage::AskWt => {
            para(&mut lines, tr("Adicionar a fonte ao Windows Terminal (padrão e perfis com fonte própria)?"), text);
            para(&mut lines, tr("Sua fonte continua primeiro; um backup do settings.json fica ao lado dele."), dim);
            lines.push(Line::from(""));
            choice(&mut lines, &crate::app::setup::yes_key(), tr("sim"));
            choice(&mut lines, "N", tr("não"));
        }
        Stage::AskVsCode => {
            para(&mut lines, tr("Adicionar também ao terminal do VS Code?"), text);
            para(&mut lines, tr("Sua fonte continua primeiro; um backup do settings.json fica ao lado dele."), dim);
            lines.push(Line::from(""));
            choice(&mut lines, &crate::app::setup::yes_key(), tr("sim"));
            choice(&mut lines, "N", tr("não"));
        }
        Stage::Done => {
            para(&mut lines, tr("Pronto. Feche o terminal e abra de novo — só desta vez."), text);
            para(&mut lines, tr("No Windows Terminal, feche todas as janelas dele."), dim);
            lines.push(Line::from(""));
            choice(&mut lines, "Enter", tr("sair"));
        }
        Stage::Check => {
            // the font's own play icon: rounded when the font is active
            let mut sp = vec![Span::styled(format!("{}  ", tr("Você vê um ▶ arredondado aqui?")), text)];
            sp.push(Span::styled(format!("{} ", super::glyphs::PLAY.lite), Style::default().fg(th.accent)));
            sp.push(Span::styled(format!(" [{}/n]", crate::app::setup::yes_key()), text));
            lines.push(Line::from(sp));
            lines.push(Line::from(""));
            choice(&mut lines, &crate::app::setup::yes_key(), tr("sim"));
            choice(&mut lines, "N", tr("não"));
        }
    }
    if s.busy {
        lines.push(Line::from(""));
        para(&mut lines, tr("Trabalhando…"), dim);
    }
    if !s.notes.is_empty() {
        lines.push(Line::from(""));
        for n in &s.notes {
            para(&mut lines, fit(n, w as usize), dim);
        }
    }
    put(f, r, Paragraph::new(lines).wrap(Wrap { trim: false }));
}
