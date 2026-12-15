//! Tela de Logs: sidebar com os arquivos `.log` e o visualizador do arquivo aberto.

use std::collections::VecDeque;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::formatter::{Formatter, date_header, date_of, level_style};
use crate::source::LogSource;
use crate::tui::app::{App, Focus, Mode};
use crate::tui::ui::{ACCENT, SELECTED_BG, bold, border, dark, display_path, human_size, truncate};
use crate::tui::wrap::wrap_line;

/// Divide o corpo da tela em sidebar (¼ da largura) e visualizador.
pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let side_width = (area.width / 4).clamp(24, 40).min(area.width / 2);
    let [side, main] =
        Layout::horizontal([Constraint::Length(side_width), Constraint::Min(10)]).areas(area);
    draw_sidebar(f, side, app);
    draw_viewer(f, main, app);
}

fn draw_sidebar(f: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.focus == Focus::Sidebar && app.mode == Mode::Normal;
    let block = Block::bordered()
        .title(" Arquivos ")
        .border_style(border(focused));
    let inner = block.inner(area);
    app.sidebar_area = inner;

    if app.sources.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled("nenhum .log", dark())).block(block),
            area,
        );
        return;
    }

    // 2 colunas para o símbolo "▶ ".
    let width = (inner.width as usize).saturating_sub(2);
    let items: Vec<ListItem> = app
        .sources
        .iter()
        .map(|s| ListItem::new(sidebar_line(s, width)))
        .collect();
    let list = List::new(items)
        .block(block)
        .highlight_symbol("▶ ")
        .highlight_style(Style::new().bg(SELECTED_BG).add_modifier(Modifier::BOLD));
    let mut state = ListState::default()
        .with_selected(Some(app.selected))
        .with_offset(app.sidebar_offset);
    f.render_stateful_widget(list, area, &mut state);
    app.sidebar_offset = state.offset();
}

/// `nome.log        2.1M` ou `nome.log   [3 ⚠1]` (não lidos / erros).
fn sidebar_line(s: &LogSource, width: usize) -> Line<'static> {
    let badge: Vec<Span> = if s.missing {
        vec![Span::styled("ausente", dark())]
    } else if s.unseen > 0 {
        let y = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
        let mut b = vec![Span::styled(format!("[{}", s.unseen), y)];
        if s.unseen_errors > 0 {
            b.push(Span::styled(
                format!(" ⚠{}", s.unseen_errors),
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            ));
        }
        b.push(Span::styled("]", y));
        b
    } else {
        vec![Span::styled(human_size(s.size()), dark())]
    };
    let badge_width: usize = badge.iter().map(|sp| sp.content.width()).sum();
    let name_room = width.saturating_sub(badge_width + 1);
    let name = truncate(&s.name, name_room);
    let pad = width.saturating_sub(name.width() + badge_width);

    let name_style = if s.active { bold() } else { Style::new() };
    let mut spans = vec![Span::styled(name, name_style), Span::raw(" ".repeat(pad))];
    spans.extend(badge);
    Line::from(spans)
}

fn draw_viewer(f: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.focus == Focus::Viewer && app.mode == Mode::Normal;
    let Some(src) = app.sources.get_mut(app.selected) else {
        let msg = format!(
            "Nenhum arquivo .log em {}\nAguardando arquivos…",
            display_path(&app.dir)
        );
        let block = Block::bordered().border_style(border(focused));
        f.render_widget(Paragraph::new(msg).style(dark()).block(block), area);
        app.viewer_area = Rect::default();
        return;
    };

    let block = Block::bordered()
        .title(Line::from(format!(" {} ", src.name)).style(bold()))
        .border_style(border(focused));
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.viewer_area = inner;

    if src.view.visible.is_empty() {
        let msg = if src.entries.is_empty() {
            "Arquivo vazio — aguardando novas entradas…"
        } else {
            "Nenhuma entrada com os filtros atuais (/ e l para mudar)"
        };
        f.render_widget(Paragraph::new(Span::styled(msg, dark())), inner);
        src.view.row_map.clear();
        return;
    }

    let height = inner.height as usize;
    let width = (inner.width as usize).saturating_sub(1); // 1 coluna para a marca "▌"
    let show_mark = focused || !src.view.following;
    let (chunks, anchor) = layout_entries(src, &app.fmt, width, height, show_mark);

    let mut rows = Vec::new();
    let mut row_map = Vec::new();
    let entries_shown = chunks.len();
    for (pos, lines) in chunks {
        for line in lines {
            rows.push(line);
            row_map.push(Some(pos));
        }
    }
    // Seguindo: alinhado pelo fim (corta o começo da primeira entrada se precisar).
    if src.view.following && rows.len() > height {
        let skip = rows.len() - height;
        rows.drain(..skip);
        row_map.drain(..skip);
    }
    rows.truncate(height);
    row_map.truncate(height);

    f.render_widget(Paragraph::new(rows), inner);
    src.view.anchor_top = anchor;
    src.view.row_map = row_map;
    src.view.page_entries = entries_shown.saturating_sub(1).max(1);
}

/// Escolhe quais entradas desenhar. Seguindo: do fim para trás até encher a tela.
/// Pausado: a partir de `anchor_top`, ajustado para a entrada selecionada ficar visível.
fn layout_entries(
    src: &LogSource,
    fmt: &Formatter,
    width: usize,
    height: usize,
    show_mark: bool,
) -> (Vec<(usize, Vec<Line<'static>>)>, usize) {
    let view = &src.view;
    let n = view.visible.len();
    let sel = view.selected.min(n - 1);
    let rows = |pos: usize| entry_rows(src, pos, fmt, width, show_mark && pos == sel);

    if view.following {
        let mut chunks = VecDeque::new();
        let mut total = 0;
        let mut pos = n;
        while pos > 0 && total < height {
            pos -= 1;
            let r = rows(pos);
            total += r.len();
            chunks.push_front((pos, r));
        }
        return (chunks.into(), pos);
    }

    let mut anchor = view.anchor_top.min(sel);
    let mut chunks: VecDeque<_> = (anchor..=sel).map(|p| (p, rows(p))).collect();
    let mut total: usize = chunks.iter().map(|(_, r)| r.len()).sum();
    while total > height && anchor < sel {
        if let Some((_, r)) = chunks.pop_front() {
            total -= r.len();
        }
        anchor += 1;
    }
    let mut next = sel + 1;
    while total < height && next < n {
        let r = rows(next);
        total += r.len();
        chunks.push_back((next, r));
        next += 1;
    }
    (chunks.into(), anchor)
}

/// Linhas (já quebradas) de uma entrada, com o separador de data quando o dia muda.
fn entry_rows(
    src: &LogSource,
    pos: usize,
    fmt: &Formatter,
    width: usize,
    marked: bool,
) -> Vec<Line<'static>> {
    let visible = &src.view.visible;
    let Some(e) = src.entry(visible[pos]) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let date = date_of(e);
    let prev_date = pos
        .checked_sub(1)
        .and_then(|p| src.entry(visible[p]))
        .and_then(date_of);
    if let Some(d) = date
        && Some(d) != prev_date
    {
        out.push(with_gutter(date_header(d), false));
    }
    for line in fmt.format(e) {
        for row in wrap_line(&line, width) {
            out.push(with_gutter(row, marked));
        }
    }
    out
}

fn with_gutter(line: Line<'static>, marked: bool) -> Line<'static> {
    let mark = if marked { "▌" } else { " " };
    let mut spans = vec![Span::styled(mark, Style::new().fg(ACCENT))];
    spans.extend(line.spans);
    let style = if marked {
        line.style.bg(SELECTED_BG)
    } else {
        line.style
    };
    Line::from(spans).style(style)
}

pub fn filters_line(app: &App) -> Line<'static> {
    let sep = || Span::styled(" · ", dark());
    let mut spans = vec![Span::raw(" ")];
    if let Some(src) = app.current() {
        spans.push(Span::styled(src.name.clone(), bold()));
        spans.push(sep());
    }
    match app.filter.min_level {
        Some(l) => {
            spans.push(Span::raw("nível ≥ "));
            spans.push(Span::styled(l.label().to_string(), level_style(l)));
        }
        None => spans.push(Span::styled("todos os níveis", dark())),
    }
    if let Some(re) = &app.filter.grep {
        spans.push(sep());
        spans.push(Span::styled(
            format!("/{}/", re.as_str()),
            Style::new().fg(ACCENT),
        ));
    }
    spans.push(sep());
    spans.push(Span::styled(
        format!("trace: {}", app.fmt.trace.label()),
        dark(),
    ));
    Line::from(spans)
}

/// Lado direito da barra de status: `● SEGUINDO` ou `‖ PAUSADO ▼ N novas (End)`.
pub fn status_right(app: &App) -> Vec<Span<'static>> {
    let Some(src) = app.current() else {
        return Vec::new();
    };
    if src.view.following {
        return vec![Span::styled(
            " ● SEGUINDO ",
            Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
        )];
    }
    let y = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::styled(" ‖ PAUSADO ", y)];
    if src.view.new_while_paused > 0 {
        spans.push(Span::styled(
            format!("▼ {} novas (End) ", src.view.new_while_paused),
            y,
        ));
    }
    spans
}
