//! Tela de Jobs: categorias (em execução, pendentes, falhas, execuções) à esquerda e a
//! lista da categoria à direita. Antes disso, os estados da detecção do PHP.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::formatter::{Formatter, frame_style};
use crate::jobs::bridge::{FailedJob, JobState, QueuedJob};
use crate::jobs::workerlog::{ExecStatus, Execution};
use crate::jobs::{Category, Item, JobsFocus, JobsState, Phase};
use crate::tui::app::{App, Mode};
use crate::tui::ui::{ACCENT, SELECTED_BG, bold, border, dark, truncate};

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    // As áreas da tela de Logs não estão na tela: cliques não podem cair nelas.
    app.sidebar_area = Rect::default();
    app.viewer_area = Rect::default();
    let normal = app.mode == Mode::Normal;
    let jobs = &mut app.jobs;
    jobs.categories_area = Rect::default();
    jobs.list_area = Rect::default();

    match &jobs.phase {
        Phase::Ready { .. } => draw_ready(f, area, jobs, normal),
        Phase::Choose {
            candidates,
            notes,
            selected,
        } => {
            let mut lines = vec![
                Line::styled("Escolha o container que roda o projeto", bold()),
                Line::default(),
            ];
            for (i, c) in candidates.iter().enumerate() {
                let mark = if i == *selected { "▶ " } else { "  " };
                let mut spans = vec![
                    Span::styled(mark, Style::new().fg(ACCENT)),
                    Span::styled(format!("{:<28}", c.name), name_style(i == *selected)),
                    Span::styled(c.workdir.clone(), dark()),
                ];
                if c.worker {
                    spans.push(Span::styled("  (worker)", Style::new().fg(Color::Yellow)));
                }
                if !c.matched {
                    spans.push(Span::styled("  (não monta o projeto)", dark()));
                }
                lines.push(Line::from(spans));
            }
            lines.push(Line::default());
            lines.push(Line::styled(
                "↑↓ escolhe · Enter confirma · a escolha fica salva para este projeto",
                dark(),
            ));
            lines.push(Line::styled(
                "Outro container ou pasta: lmon --container <nome> --workdir <dir>",
                dark(),
            ));
            lines.extend(notes_lines(notes));
            message_box(f, area, lines);
        }
        Phase::Unavailable { notes } => {
            let mut lines = vec![
                Line::styled(
                    "A tela de Jobs depende do PHP",
                    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ),
                Line::default(),
                Line::raw("Não foi possível executar o PHP deste projeto. Opções:"),
                Line::raw("  • instale o PHP no host (com o vendor/ do projeto), ou"),
                Line::raw("  • rode o projeto em um container Docker"),
                Line::styled(
                    "  • ou indique: lmon --php <caminho>  /  lmon --container <nome>",
                    dark(),
                ),
            ];
            lines.extend(notes_lines(notes));
            lines.push(Line::default());
            lines.push(Line::styled("c tenta de novo", dark()));
            message_box(f, area, lines);
        }
        Phase::Detecting => message_box(
            f,
            area,
            vec![Line::styled("Detectando o PHP do projeto…", bold())],
        ),
        Phase::NoProject => message_box(
            f,
            area,
            vec![
                Line::styled("Nenhum projeto Laravel encontrado", bold()),
                Line::styled(
                    "A tela de Jobs procura o arquivo artisan subindo a partir da pasta de logs.",
                    dark(),
                ),
            ],
        ),
        Phase::Off => message_box(f, area, vec![Line::styled("Iniciando…", dark())]),
    }
}

fn notes_lines(notes: &[String]) -> Vec<Line<'static>> {
    if notes.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![Line::default(), Line::styled("Verificado:", dark())];
    lines.extend(
        notes
            .iter()
            .map(|n| Line::styled(format!("  · {n}"), dark())),
    );
    lines
}

fn message_box(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    let block = Block::bordered()
        .title(Line::from(" Jobs ").style(bold()))
        .border_style(border(true));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let height = (lines.len() as u16).min(inner.height);
    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(inner);
    let [_, body, _] = Layout::horizontal([
        Constraint::Length(2),
        Constraint::Min(10),
        Constraint::Length(2),
    ])
    .areas(middle);
    f.render_widget(Paragraph::new(lines), body);
}

fn name_style(selected: bool) -> Style {
    if selected { bold() } else { Style::new() }
}

fn draw_ready(f: &mut Frame, area: Rect, jobs: &mut JobsState, normal: bool) {
    let [side, main] =
        Layout::horizontal([Constraint::Length(22), Constraint::Min(20)]).areas(area);

    // Categorias.
    let block = Block::bordered()
        .title(" Filas ")
        .border_style(border(normal && jobs.focus == JobsFocus::Categories));
    jobs.categories_area = block.inner(side);
    let width = jobs.categories_area.width.saturating_sub(2) as usize;
    let items: Vec<ListItem> = Category::ALL
        .iter()
        .map(|&c| {
            let count = jobs.count(c).to_string();
            let pad = width.saturating_sub(c.title().width() + count.width());
            let count_style = match c {
                Category::Failed if jobs.count(c) > 0 => Style::new().fg(Color::Red),
                Category::Running if jobs.count(c) > 0 => Style::new().fg(Color::Yellow),
                _ => dark(),
            };
            ListItem::new(Line::from(vec![
                Span::raw(c.title()),
                Span::raw(" ".repeat(pad)),
                Span::styled(count, count_style),
            ]))
        })
        .collect();
    let selected = Category::ALL.iter().position(|&c| c == jobs.category);
    let list = List::new(items)
        .block(block)
        .highlight_symbol("▶ ")
        .highlight_style(Style::new().bg(SELECTED_BG).add_modifier(Modifier::BOLD));
    f.render_stateful_widget(
        list,
        side,
        &mut ListState::default().with_selected(selected),
    );

    // Lista da categoria.
    let title = match &jobs.filter {
        Some(re) => format!(" {} · /{}/ ", jobs.category.title(), re.as_str()),
        None => format!(" {} ", jobs.category.title()),
    };
    let block = Block::bordered()
        .title(Line::from(title).style(bold()))
        .border_style(border(normal && jobs.focus == JobsFocus::List));
    let inner = block.inner(main);
    f.render_widget(block, main);
    jobs.list_area = inner;

    let now = jobs.snapshot.as_ref().map_or(0, |s| s.now);
    let items = jobs.items();
    if items.is_empty() {
        let msg = empty_message(jobs);
        f.render_widget(Paragraph::new(Span::styled(msg, dark())), inner);
        return;
    }
    let height = inner.height as usize;
    let sel = jobs.selected();
    // Rolagem mínima para a seleção ficar visível.
    let mut offset = jobs.list_offset.min(sel);
    if sel >= offset + height {
        offset = sel + 1 - height;
    }
    let width = inner.width as usize;
    let rows: Vec<Line> = items
        .iter()
        .enumerate()
        .skip(offset)
        .take(height)
        .map(|(i, item)| {
            let line = row(item, now, width.saturating_sub(1));
            let mark = if i == sel { "▌" } else { " " };
            let mut spans = vec![Span::styled(mark, Style::new().fg(ACCENT))];
            spans.extend(line.spans);
            let l = Line::from(spans);
            if i == sel {
                l.style(Style::new().bg(SELECTED_BG))
            } else {
                l
            }
        })
        .collect();
    f.render_widget(Paragraph::new(rows), inner);
    jobs.list_offset = offset;
    jobs.page = height.saturating_sub(1).max(1);
}

fn empty_message(jobs: &JobsState) -> String {
    let driver = jobs
        .snapshot
        .as_ref()
        .and_then(|s| s.driver.clone())
        .unwrap_or_default();
    match jobs.category {
        _ if jobs.filter.is_some() => "Nada com o filtro atual (/ para mudar)".into(),
        _ if jobs.snapshot.is_none() => "Carregando…".into(),
        Category::Running | Category::Pending
            if !matches!(driver.as_str(), "database" | "redis") =>
        {
            format!("O driver \"{driver}\" não permite listar os jobs da fila")
        }
        Category::Running => "Nenhum job em execução".into(),
        Category::Pending => "Fila vazia".into(),
        Category::Failed => match jobs.snapshot.as_ref().and_then(|s| s.failed_error.clone()) {
            Some(e) => format!("Não foi possível ler as falhas: {e}"),
            None => "Nenhuma falha registrada".into(),
        },
        Category::Executions => {
            "Nenhuma execução vista ainda. Execuções aparecem a partir dos workers do \
             projeto (docker logs) ou do worker do lmon (tecla w)."
                .into()
        }
    }
}

/// Uma linha da lista, conforme o tipo do item.
fn row(item: &Item, now: i64, width: usize) -> Line<'static> {
    let mut spans: Vec<Span> = match item {
        Item::Queued(j) => queued_row(j, now),
        Item::Failed(fj) => vec![
            Span::styled(format!("{:<19}  ", fj.failed_at), dark()),
            Span::styled(short_class(&fj.name), bold()),
            Span::styled(
                format!("  {}", fj.queue.clone().unwrap_or_default()),
                dark(),
            ),
            Span::styled(
                format!("  {}", first_line(&fj.exception)),
                Style::new().fg(Color::Red),
            ),
        ],
        Item::Exec(e) => exec_row(e),
    };
    // Corta pela largura total.
    let mut used = 0;
    let mut out = Vec::new();
    for s in spans.drain(..) {
        let w = s.content.width();
        if used + w <= width {
            used += w;
            out.push(s);
        } else {
            let rest = width.saturating_sub(used);
            if rest > 1 {
                out.push(Span::styled(truncate(&s.content, rest), s.style));
            }
            break;
        }
    }
    Line::from(out)
}

fn queued_row(j: &QueuedJob, now: i64) -> Vec<Span<'static>> {
    let when = match j.state {
        JobState::Delayed => j
            .available_at
            .map(|t| format!("em {}", human_secs(t - now)))
            .unwrap_or_default(),
        _ => j
            .since
            .map(|t| format!("há {}", human_secs(now - t)))
            .unwrap_or_default(),
    };
    let tries = match (j.attempts, j.max_tries) {
        (Some(a), Some(m)) => format!("{a}/{m}"),
        (Some(a), None) => a.to_string(),
        _ => String::new(),
    };
    let state = match j.state {
        JobState::Running => Span::styled(
            "RUNNING ",
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        JobState::Delayed => Span::styled("ATRASADO", Style::new().fg(Color::Cyan)),
        JobState::Pending => Span::styled("NA FILA ", dark()),
    };
    vec![
        Span::styled(format!("{when:<9} "), dark()),
        state,
        Span::raw("  "),
        Span::styled(short_class(&j.name), bold()),
        Span::styled(format!("  {}", j.queue), Style::new().fg(Color::Magenta)),
        Span::styled(format!("  {tries}"), dark()),
    ]
}

fn exec_row(e: &Execution) -> Vec<Span<'static>> {
    let time = e.started.get(11..19).unwrap_or(&e.started).to_string();
    let logs = if e.logs.is_empty() {
        String::new()
    } else {
        format!("  {} log(s)", e.logs.len())
    };
    vec![
        Span::styled(format!("{time:<9} "), dark()),
        Span::styled(format!("{:<8}", e.status.label()), status_style(e.status)),
        Span::raw("  "),
        Span::styled(short_class(&e.job), bold()),
        Span::styled(
            format!("  {}", e.duration.clone().unwrap_or_default()),
            dark(),
        ),
        Span::styled(logs, Style::new().fg(ACCENT)),
        Span::styled(format!("  {}", e.origin), dark()),
    ]
}

pub fn status_style(s: ExecStatus) -> Style {
    let bold = Modifier::BOLD;
    match s {
        ExecStatus::Running => Style::new().fg(Color::Yellow).add_modifier(bold),
        ExecStatus::Done => Style::new().fg(Color::Green).add_modifier(bold),
        ExecStatus::Failed => Style::new().fg(Color::Red).add_modifier(bold),
        ExecStatus::Released => Style::new().fg(Color::Magenta).add_modifier(bold),
    }
}

/// `App\Jobs\Pedidos\EnviarEmail` → `Pedidos\EnviarEmail` (tira o prefixo comum).
fn short_class(name: &str) -> String {
    name.strip_prefix(r"App\Jobs\").unwrap_or(name).to_string()
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_string()
}

fn human_secs(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

// ── detalhes ─────────────────────────────────────────────────────────────

/// Conteúdo do popup de detalhes do item selecionado.
pub fn detail_lines(jobs: &JobsState, fmt: &Formatter) -> Option<Vec<Line<'static>>> {
    let now = jobs.snapshot.as_ref().map_or(0, |s| s.now);
    Some(match jobs.selected_item()? {
        Item::Queued(j) => queued_detail(j, now),
        Item::Failed(fj) => failed_detail(fj),
        Item::Exec(e) => exec_detail(e, fmt),
    })
}

fn field(label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<12}"), dark()),
        Span::raw(value.into()),
    ])
}

fn payload_lines(payload: &serde_json::Value) -> Vec<Line<'static>> {
    if payload.is_null() || payload.as_object().is_some_and(|o| o.is_empty()) {
        return Vec::new();
    }
    let mut lines = vec![Line::default(), Line::styled("Payload", bold())];
    let pretty = serde_json::to_string_pretty(payload).unwrap_or_default();
    lines.extend(
        pretty
            .lines()
            .map(|l| Line::styled(format!("  {l}"), dark())),
    );
    lines
}

fn queued_detail(j: &QueuedJob, now: i64) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::styled(j.name.clone(), bold()),
        Line::default(),
        field("fila", j.queue.clone()),
        field(
            "estado",
            match j.state {
                JobState::Running => "em execução",
                JobState::Pending => "na fila",
                JobState::Delayed => "atrasado",
            },
        ),
    ];
    if let Some(id) = &j.id {
        lines.push(field("id", id.clone()));
    }
    if let Some(u) = &j.uuid {
        lines.push(field("uuid", u.clone()));
    }
    if let Some(a) = j.attempts {
        let max = j.max_tries.map(|m| format!(" de {m}")).unwrap_or_default();
        lines.push(field("tentativas", format!("{a}{max}")));
    }
    if let Some(t) = j.timeout {
        lines.push(field("timeout", format!("{t}s")));
    }
    if let Some(t) = j.since {
        lines.push(field("desde", format!("há {}", human_secs(now - t))));
    }
    if j.state == JobState::Delayed
        && let Some(t) = j.available_at
    {
        lines.push(field("disponível", format!("em {}", human_secs(t - now))));
    }
    lines.extend(payload_lines(&j.payload));
    lines
}

fn failed_detail(fj: &FailedJob) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::styled(fj.name.clone(), bold()),
        Line::default(),
        field("id", fj.id.clone()),
        field("falhou em", fj.failed_at.clone()),
        field("fila", fj.queue.clone().unwrap_or_default()),
        field("conexão", fj.connection.clone().unwrap_or_default()),
        Line::default(),
        Line::styled("Exceção", bold()),
    ];
    let mut exc = fj.exception.lines();
    if let Some(first) = exc.next() {
        lines.push(Line::styled(
            format!("  {first}"),
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
    }
    for l in exc {
        lines.push(Line::styled(format!("  {l}"), frame_style(l.trim())));
    }
    lines.push(Line::default());
    lines.push(Line::styled("r reenfileira · x apaga a falha", dark()));
    lines.extend(payload_lines(&fj.payload));
    lines
}

fn exec_detail(e: &Execution, fmt: &Formatter) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(format!("{} ", e.status.label()), status_style(e.status)),
            Span::styled(e.job.clone(), bold()),
        ]),
        Line::default(),
        field("origem", e.origin.clone()),
        field("início", e.started.clone()),
    ];
    if let Some(end) = &e.finished {
        lines.push(field("fim", end.clone()));
    }
    if let Some(d) = &e.duration {
        lines.push(field("duração", d.clone()));
    }
    if let Some(q) = &e.queue {
        lines.push(field("fila", q.clone()));
    }
    if let Some(u) = &e.uuid {
        lines.push(field("uuid", u.clone()));
    }
    if let Some(err) = &e.error {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "erro"), dark()),
            Span::styled(err.clone(), Style::new().fg(Color::Red)),
        ]));
    }
    lines.push(Line::default());
    let title = format!("Logs ({})", e.logs.len());
    lines.push(Line::styled(title, bold()));
    if e.logs_by_time {
        lines.push(Line::styled(
            "  associados pelo horário do laravel.log: com vários workers podem ser de outro job",
            dark(),
        ));
    }
    if e.logs.is_empty() {
        lines.push(Line::styled("  nenhum log durante esta execução", dark()));
    }
    for entry in &e.logs {
        lines.extend(fmt.format(entry));
    }
    lines
}

/// Lado esquerdo da barra de status.
pub fn status_left(jobs: &JobsState) -> Line<'static> {
    let sep = || Span::styled(" · ", dark());
    let mut spans = vec![Span::raw(" ")];
    match &jobs.phase {
        Phase::Ready { runtime, probe, .. } => {
            spans.push(Span::styled(runtime.short_label(), bold()));
            spans.push(sep());
            let driver = jobs
                .snapshot
                .as_ref()
                .and_then(|s| s.driver.clone())
                .or(probe.driver.clone())
                .unwrap_or_default();
            spans.push(Span::raw(format!("Laravel {} · {driver}", probe.laravel)));
            spans.push(sep());
            match (&jobs.error, jobs.updated) {
                (Some(e), _) => spans.push(Span::styled(
                    format!("erro: {}", first_line(e)),
                    Style::new().fg(Color::Red),
                )),
                (None, Some(t)) => spans.push(Span::styled(
                    format!("atualizado há {}s", t.elapsed().as_secs()),
                    dark(),
                )),
                (None, None) => spans.push(Span::styled("carregando…", dark())),
            }
        }
        _ => spans.push(Span::styled("Jobs", bold())),
    }
    Line::from(spans)
}

/// Lado direito da barra de status: estado do worker do lmon.
pub fn status_right(jobs: &JobsState) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if jobs.busy {
        spans.push(Span::styled(" ⟳ ", Style::new().fg(ACCENT)));
    }
    if let Phase::Ready { observed, .. } = &jobs.phase
        && !observed.is_empty()
    {
        spans.push(Span::styled(format!(" ◉ {} ", observed.join(", ")), dark()));
    }
    if jobs.worker_running {
        spans.push(Span::styled(
            " ● worker lmon ",
            Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
        ));
    } else if matches!(jobs.phase, Phase::Ready { .. }) {
        spans.push(Span::styled(" w worker ", dark()));
    }
    spans
}
