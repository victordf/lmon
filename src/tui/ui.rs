//! Desenho da TUI: header, sidebar de arquivos, visualizador, barra de status e popups.

use std::collections::VecDeque;
use std::path::Path;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::formatter::{Formatter, date_header, date_of, level_style};
use crate::source::LogSource;
use crate::tui::app::{App, Focus, Mode};
use crate::tui::wrap::wrap_line;

const ACCENT: Color = Color::Cyan;
const SELECTED_BG: Color = Color::Indexed(236);
const BAR_BG: Color = Color::Indexed(235);

pub fn draw(f: &mut Frame, app: &mut App) {
    app.sync_current();
    let [header, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(f.area());
    let side_width = (body.width / 4).clamp(24, 40).min(body.width / 2);
    let [side, main] =
        Layout::horizontal([Constraint::Length(side_width), Constraint::Min(10)]).areas(body);

    draw_header(f, header, app);
    draw_sidebar(f, side, app);
    draw_viewer(f, main, app);
    draw_status(f, status, app);
    match app.mode {
        Mode::Detail { .. } => draw_detail(f, app),
        Mode::Help => draw_help(f),
        _ => {}
    }
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

fn dark() -> Style {
    Style::new().fg(Color::DarkGray)
}

fn border(focused: bool) -> Style {
    if focused {
        Style::new().fg(ACCENT)
    } else {
        dark()
    }
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let right = format!("{} arquivo(s) ", app.sources.len());
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right.width() as u16)])
            .areas(area);
    let left = Line::from(vec![
        Span::styled(
            " lmon ",
            Style::new()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(display_path(&app.dir), bold()),
    ]);
    f.render_widget(Paragraph::new(left), left_area);
    f.render_widget(Paragraph::new(Span::styled(right, dark())), right_area);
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

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    f.render_widget(Block::new().style(Style::new().bg(BAR_BG)), area);

    let mut right = Vec::new();
    if let Some(src) = app.current() {
        if src.view.following {
            right.push(Span::styled(
                " ● SEGUINDO ",
                Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            ));
        } else {
            let y = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
            right.push(Span::styled(" ‖ PAUSADO ", y));
            if src.view.new_while_paused > 0 {
                right.push(Span::styled(
                    format!("▼ {} novas (End) ", src.view.new_while_paused),
                    y,
                ));
            }
        }
    }
    right.push(Span::styled(" ? ajuda ", dark()));
    let right = Line::from(right);

    let left: Line = match &app.mode {
        Mode::Search { text, error } => {
            let mut spans = vec![
                Span::styled(" / ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
                Span::raw(text.clone()),
                Span::styled("█", Style::new().fg(ACCENT)),
                Span::styled("  Enter aplica · Esc cancela · vazio limpa", dark()),
            ];
            if let Some(err) = error {
                spans.push(Span::styled(
                    format!("  ✗ {err}"),
                    Style::new().fg(Color::Red),
                ));
            }
            Line::from(spans)
        }
        _ => match app.status() {
            Some(msg) => Line::from(Span::styled(
                format!(" {msg}"),
                Style::new().fg(Color::Yellow),
            )),
            None => filters_line(app),
        },
    };

    let [l, r] = Layout::horizontal([Constraint::Min(0), Constraint::Length(right.width() as u16)])
        .areas(area);
    f.render_widget(Paragraph::new(left), l);
    f.render_widget(Paragraph::new(right), r);
}

fn filters_line(app: &App) -> Line<'static> {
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

fn draw_detail(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 90, 85);
    let block = Block::bordered()
        .title(" Detalhes ")
        .title_bottom(" ↑↓ PgUp PgDn rolam · Esc fecha ")
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(area);

    let Some(entry) = app
        .current()
        .and_then(|s| s.view.selected_seq().and_then(|seq| s.entry(seq)))
    else {
        app.mode = Mode::Normal;
        return;
    };
    let lines: Vec<Line> = app
        .fmt
        .format_detail(entry)
        .iter()
        .flat_map(|l| wrap_line(l, inner.width as usize))
        .collect();

    let max = lines.len().saturating_sub(inner.height as usize);
    let scroll = match &mut app.mode {
        Mode::Detail { scroll } => {
            *scroll = (*scroll).min(max);
            *scroll
        }
        _ => 0,
    };
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    f.render_widget(
        Paragraph::new(lines).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

const HELP: &[(&str, &str)] = &[
    ("Tab  ← →", "alterna o foco entre arquivos e visualizador"),
    ("↑ ↓  j k", "troca de arquivo / move a seleção de entrada"),
    ("PgUp PgDn", "página anterior / próxima"),
    ("Home g", "início (pausa o acompanhamento)"),
    ("End G", "fim: volta a seguir o arquivo"),
    (
        "Enter",
        "detalhes da entrada (JSON e stack trace completos)",
    ),
    (
        "/",
        "filtro por regex (minúsculas ignoram caixa; Ctrl+U limpa)",
    ),
    ("l  L", "sobe / desce o nível mínimo"),
    ("t", "stack trace: completo → resumido → oculto"),
    (
        "mouse",
        "roda rola · clique seleciona (Shift+arrastar copia texto)",
    ),
    ("q  Ctrl+C", "sair"),
];

fn draw_help(f: &mut Frame) {
    let height = HELP.len() as u16 + 4;
    let area = centered_fixed(f.area(), 72, height);
    let mut lines = vec![Line::default()];
    for (keys, desc) in HELP {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {keys:<12}"),
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::raw(*desc),
        ]));
    }
    let block = Block::bordered()
        .title(" Atalhos ")
        .title_bottom(" qualquer tecla fecha ")
        .border_style(Style::new().fg(ACCENT));
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn centered(area: Rect, pct_x: u16, pct_y: u16) -> Rect {
    let w = area.width * pct_x / 100;
    let h = area.height * pct_y / 100;
    centered_fixed(area, w, h)
}

fn centered_fixed(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

fn truncate(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw + 1 > max {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "K", "M", "G"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}B")
    } else {
        format!("{size:.1}{}", UNITS[unit])
    }
}

/// Caminho absoluto com `~` no lugar do HOME.
fn display_path(dir: &Path) -> String {
    let abs = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok());
    shorten_path(&abs.display().to_string(), home.as_deref())
}

/// Tira o prefixo `\\?\` que o `canonicalize` põe no Windows e troca o HOME por `~`.
fn shorten_path(path: &str, home: Option<&str>) -> String {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    match home {
        Some(h) if !h.is_empty() && path.starts_with(h) => format!("~{}", &path[h.len()..]),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(human_size(512), "512B");
        assert_eq!(human_size(2 * 1024 * 1024 + 100), "2.0M");
        assert_eq!(truncate("laravel-2026-12-11.log", 10), "laravel-2…");
        assert_eq!(truncate("a.log", 10), "a.log");
        assert_eq!(
            shorten_path(r"\\?\C:\Users\ana\loja\storage\logs", Some(r"C:\Users\ana")),
            r"~\loja\storage\logs"
        );
        assert_eq!(shorten_path("/home/ana/loja", Some("/home/ana")), "~/loja");
        assert_eq!(shorten_path("/srv/loja", Some("/home/ana")), "/srv/loja");
        assert_eq!(
            centered_fixed(Rect::new(0, 0, 100, 40), 50, 10),
            Rect::new(25, 15, 50, 10)
        );
    }
}
