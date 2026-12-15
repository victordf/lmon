//! Tela de Jobs: monitoramento dos jobs do Laravel (ainda não implementado).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use crate::tui::app::App;
use crate::tui::ui::{bold, border, dark};

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    // As áreas da tela de Logs não estão na tela: cliques não podem cair nelas.
    app.sidebar_area = Rect::default();
    app.viewer_area = Rect::default();

    let block = Block::bordered()
        .title(Line::from(" Jobs ").style(bold()))
        .border_style(border(true));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(2),
        Constraint::Fill(1),
    ])
    .areas(inner);
    let text = vec![
        Line::from(Span::styled("Monitor de jobs — em breve", bold())),
        Line::from(Span::styled("Use 1 (ou F1) para voltar aos logs", dark())),
    ];
    f.render_widget(Paragraph::new(text).centered(), middle);
}

/// Lado esquerdo da barra de status.
pub fn status_left() -> Line<'static> {
    Line::from(vec![
        Span::raw(" "),
        Span::styled("Jobs", bold()),
        Span::styled(" · em desenvolvimento", dark()),
    ])
}
