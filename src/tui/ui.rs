//! Desenho da TUI: menu superior, tela ativa (ver `screens/`), barra de status e popups.

use std::path::Path;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::{App, Mode, Screen};
use crate::tui::screens;
use crate::tui::wrap::wrap_line;

pub(super) const ACCENT: Color = Color::Cyan;
pub(super) const SELECTED_BG: Color = Color::Indexed(236);
const BAR_BG: Color = Color::Indexed(235);

pub fn draw(f: &mut Frame, app: &mut App) {
    app.sync_current();
    let [header, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(f.area());

    draw_header(f, header, app);
    match app.screen {
        Screen::Logs => screens::logs::draw(f, body, app),
        Screen::Jobs => screens::jobs::draw(f, body, app),
    }
    draw_status(f, status, app);
    match app.mode {
        Mode::Detail { .. } => draw_detail(f, app),
        Mode::Help => draw_help(f),
        _ => {}
    }
}

pub(super) fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub(super) fn dark() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub(super) fn border(focused: bool) -> Style {
    if focused {
        Style::new().fg(ACCENT)
    } else {
        dark()
    }
}

/// Menu superior: ` lmon   1 Logs   2 Jobs        caminho · N arquivo(s) `.
/// Guarda a área de cada aba em `app.menu_areas` para o clique do mouse.
fn draw_header(f: &mut Frame, area: Rect, app: &mut App) {
    let mut spans = vec![
        Span::styled(
            " lmon ",
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
    ];
    let mut x = area.x + spans.iter().map(|s| s.width() as u16).sum::<u16>();
    app.menu_areas.clear();
    for screen in Screen::ALL {
        let tab = if screen == app.screen {
            vec![Span::styled(
                format!(" {} {} ", screen.number(), screen.title()),
                Style::new()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            )]
        } else {
            vec![
                Span::styled(format!(" {}", screen.number()), Style::new().fg(ACCENT)),
                Span::styled(format!(" {} ", screen.title()), dark()),
            ]
        };
        let width: u16 = tab.iter().map(|s| s.width() as u16).sum();
        let tab_area = Rect::new(x, area.y, width, 1).intersection(area);
        app.menu_areas.push((screen, tab_area));
        spans.extend(tab);
        spans.push(Span::raw(" "));
        x += width + 1;
    }
    let menu = Line::from(spans);

    let [left_area, right_area] =
        Layout::horizontal([Constraint::Length(menu.width() as u16), Constraint::Min(0)])
            .areas(area);
    // O contador sempre aparece; o caminho é cortado pela esquerda para caber.
    let count = format!(" · {} arquivo(s) ", app.sources.len());
    let room = (right_area.width as usize).saturating_sub(count.width() + 1);
    let right = Line::from(vec![
        Span::styled(truncate_left(&display_path(&app.dir), room), bold()),
        Span::styled(count, dark()),
    ]);
    f.render_widget(Paragraph::new(menu), left_area);
    f.render_widget(Paragraph::new(right).right_aligned(), right_area);
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    f.render_widget(Block::new().style(Style::new().bg(BAR_BG)), area);

    let mut right = match app.screen {
        Screen::Logs => screens::logs::status_right(app),
        Screen::Jobs => screens::jobs::status_right(&app.jobs),
    };
    right.push(Span::styled(" ? ajuda ", dark()));
    let right = Line::from(right);

    let left: Line = match &app.mode {
        Mode::Confirm { prompt, .. } => Line::from(vec![
            Span::styled(
                " ? ",
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ),
            Span::styled(prompt.clone(), Style::new().fg(Color::Yellow)),
        ]),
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
            None => match app.screen {
                Screen::Logs => screens::logs::filters_line(app),
                Screen::Jobs => screens::jobs::status_left(&app.jobs),
            },
        },
    };

    let [l, r] = Layout::horizontal([Constraint::Min(0), Constraint::Length(right.width() as u16)])
        .areas(area);
    f.render_widget(Paragraph::new(left), l);
    f.render_widget(Paragraph::new(right), r);
}

fn draw_detail(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 90, 85);
    let block = Block::bordered()
        .title(" Detalhes ")
        .title_bottom(" ↑↓ PgUp PgDn rolam · Esc fecha ")
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(area);

    let content = match app.screen {
        Screen::Logs => app
            .current()
            .and_then(|s| s.view.selected_seq().and_then(|seq| s.entry(seq)))
            .map(|entry| app.fmt.format_detail(entry)),
        Screen::Jobs => screens::jobs::detail_lines(&app.jobs, &app.fmt),
    };
    let Some(content) = content else {
        app.mode = Mode::Normal;
        return;
    };
    let lines: Vec<Line> = content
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
    ("1 2  F1 F2", "troca de tela (Logs / Jobs)"),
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
    ("", ""),
    (
        "Jobs",
        "Tab ← → foco · ↑↓ navega · Enter detalhes · / filtra",
    ),
    ("F5", "atualiza agora (sozinho a cada 3 s)"),
    ("w", "liga/desliga o worker do lmon (queue:work)"),
    ("r  x", "em Falhas: reenfileira / apaga (pede confirmação)"),
    ("c", "escolhe o container de novo"),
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

pub(super) fn truncate(s: &str, max: usize) -> String {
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

/// Mantém o fim do texto (`…/storage/logs`); sem espaço nenhum, devolve vazio.
fn truncate_left(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    if max < 2 {
        return String::new();
    }
    let mut tail = Vec::new();
    let mut w = 1; // o "…"
    for ch in s.chars().rev() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > max {
            break;
        }
        tail.push(ch);
        w += cw;
    }
    std::iter::once('…').chain(tail.into_iter().rev()).collect()
}

pub(super) fn human_size(bytes: u64) -> String {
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
pub(super) fn display_path(dir: &Path) -> String {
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
        assert_eq!(truncate_left("/srv/app/storage/logs", 13), "…storage/logs");
        assert_eq!(truncate_left("/srv/app", 20), "/srv/app");
        assert_eq!(truncate_left("/srv/app", 1), "");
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
