//! Transforma uma `LogEntry` em linhas estilizadas (`ratatui::text::Line`).
//! A TUI desenha essas linhas direto; o modo plain converte para ANSI com `to_ansi`.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use regex::Regex;

use crate::parser::{Level, LogEntry};

const INDENT: &str = "    ";
const TRACE_INDENT: &str = "      ";
/// Contexto JSON até esse tamanho fica na mesma linha da mensagem.
const INLINE_CONTEXT_MAX: usize = 80;
/// Linhas de trace no modo "resumido".
pub const TRACE_SUMMARY_LINES: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TraceMode {
    All,
    Hide,
    Limit(usize),
}

impl TraceMode {
    /// Ciclo da tecla `t`: completo → resumido → oculto.
    pub fn next(self) -> Self {
        match self {
            TraceMode::All => TraceMode::Limit(TRACE_SUMMARY_LINES),
            TraceMode::Limit(_) => TraceMode::Hide,
            TraceMode::Hide => TraceMode::All,
        }
    }

    pub fn label(self) -> String {
        match self {
            TraceMode::All => "completo".into(),
            TraceMode::Limit(n) => format!("{n} linhas"),
            TraceMode::Hide => "oculto".into(),
        }
    }
}

#[derive(Clone)]
pub struct Formatter {
    pub grep: Option<Regex>,
    pub trace: TraceMode,
}

impl Formatter {
    pub fn new(grep: Option<Regex>, trace: TraceMode) -> Self {
        Self { grep, trace }
    }

    /// Visão compacta de uma entrada (lista do visualizador / modo plain).
    pub fn format(&self, e: &LogEntry) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let time = e
            .timestamp
            .as_deref()
            .and_then(|ts| ts.get(11..19))
            .unwrap_or("");

        // HH:MM:SS  LEVEL      [env]  mensagem
        let mut main = vec![
            Span::styled(format!("{time:<8}"), dark()),
            Span::raw("  "),
            Span::styled(format!("{:<9}", e.level.label()), level_style(e.level)),
            Span::raw("  "),
        ];
        if let Some(env) = &e.env {
            main.push(Span::styled(
                format!("[{env}]"),
                Style::new().fg(Color::Magenta),
            ));
            main.push(Span::raw("  "));
        }
        main.extend(self.highlight(&e.message, message_style(e.level)));

        let mut context_lines = Vec::new();
        if let Some(ctx) = &e.context {
            let compact = ctx.to_string();
            if compact.chars().count() <= INLINE_CONTEXT_MAX {
                main.push(Span::raw(" "));
                main.extend(self.highlight(&compact, dim()));
            } else {
                let pretty = serde_json::to_string_pretty(ctx).unwrap_or(compact);
                for line in pretty.lines() {
                    context_lines.push(self.indented(INDENT, line, dim()));
                }
            }
        }
        lines.push(Line::from(main));
        lines.extend(context_lines);

        if let Some(exc) = &e.exception {
            let mut spans = vec![
                Span::raw(INDENT),
                Span::styled("↳ ", Style::new().fg(Color::Red)),
            ];
            spans.extend(self.highlight(exc, Style::new().fg(Color::Red)));
            lines.push(Line::from(spans));
        }

        let shown = match self.trace {
            TraceMode::Hide => 0,
            TraceMode::All => e.trace.len(),
            TraceMode::Limit(n) => n.min(e.trace.len()),
        };
        for frame in &e.trace[..shown] {
            lines.push(self.indented(TRACE_INDENT, frame, frame_style(frame)));
        }
        let hidden = e.trace.len() - shown;
        if hidden > 0 {
            lines.push(Line::from(vec![
                Span::raw(TRACE_INDENT),
                Span::styled(
                    format!("… +{hidden} linhas de stack trace"),
                    dark().add_modifier(Modifier::ITALIC),
                ),
            ]));
        }
        lines
    }

    /// Visão completa para o popup de detalhes: contexto em JSON pretty e trace inteiro.
    pub fn format_detail(&self, e: &LogEntry) -> Vec<Line<'static>> {
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let mut lines = Vec::new();

        let mut head = vec![Span::styled(
            e.level.label().to_string(),
            level_style(e.level),
        )];
        if let Some(ts) = &e.timestamp {
            head.push(Span::raw("  "));
            head.push(Span::styled(ts.clone(), dark()));
        }
        if let Some(env) = &e.env {
            head.push(Span::raw("  "));
            head.push(Span::styled(
                format!("[{env}]"),
                Style::new().fg(Color::Magenta),
            ));
        }
        lines.push(Line::from(head));
        lines.push(Line::default());
        for l in e.message.lines() {
            lines.push(Line::from(
                self.highlight(l, message_style(e.level).add_modifier(Modifier::BOLD)),
            ));
        }

        if let Some(ctx) = &e.context {
            lines.push(Line::default());
            lines.push(Line::styled("Contexto", bold));
            let pretty = serde_json::to_string_pretty(ctx).unwrap_or_default();
            for l in pretty.lines() {
                lines.push(self.indented("  ", l, Style::new()));
            }
        }
        if let Some(exc) = &e.exception {
            lines.push(Line::default());
            lines.push(Line::styled("Exceção", bold));
            lines.push(self.indented("  ", exc, Style::new().fg(Color::Red)));
        }
        if !e.trace.is_empty() {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!("Stack trace ({} linhas)", e.trace.len()),
                bold,
            ));
            for frame in &e.trace {
                lines.push(self.indented("  ", frame, frame_style(frame)));
            }
        }
        lines
    }

    fn indented(&self, indent: &'static str, text: &str, style: Style) -> Line<'static> {
        let mut spans = vec![Span::raw(indent)];
        spans.extend(self.highlight(text, style));
        Line::from(spans)
    }

    /// Pinta o texto com `base` e realça (inverte) os trechos que casam com o `--grep`.
    fn highlight(&self, text: &str, base: Style) -> Vec<Span<'static>> {
        let Some(re) = &self.grep else {
            return vec![Span::styled(text.to_string(), base)];
        };
        let mut spans = Vec::new();
        let mut last = 0;
        for m in re.find_iter(text) {
            if m.start() == m.end() {
                continue;
            }
            if m.start() > last {
                spans.push(Span::styled(text[last..m.start()].to_string(), base));
            }
            spans.push(Span::styled(
                m.as_str().to_string(),
                base.add_modifier(Modifier::REVERSED | Modifier::BOLD),
            ));
            last = m.end();
        }
        if last < text.len() || spans.is_empty() {
            spans.push(Span::styled(text[last..].to_string(), base));
        }
        spans
    }
}

/// Data (`YYYY-MM-DD`) de uma entrada, para os separadores de dia.
pub fn date_of(e: &LogEntry) -> Option<&str> {
    e.timestamp.as_deref().and_then(|ts| ts.get(..10))
}

pub fn date_header(date: &str) -> Line<'static> {
    Line::styled(
        format!("── {date} ──────────────────────────"),
        dark().add_modifier(Modifier::BOLD),
    )
}

/// Mensagem de status do próprio monitor (truncamento, rotação...).
pub fn notice(msg: &str) -> Line<'static> {
    Line::styled(
        format!("── {msg} ──"),
        Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
    )
}

pub fn level_style(level: Level) -> Style {
    let bold = Modifier::BOLD;
    match level {
        Level::Unknown => Style::new(),
        Level::Debug => dark(),
        Level::Info => Style::new().fg(Color::LightBlue).add_modifier(bold),
        Level::Notice => Style::new().fg(Color::Cyan).add_modifier(bold),
        Level::Warning => Style::new().fg(Color::Yellow).add_modifier(bold),
        Level::Error => Style::new().fg(Color::Red).add_modifier(bold),
        Level::Critical | Level::Alert | Level::Emergency => Style::new()
            .fg(Color::White)
            .bg(Color::Red)
            .add_modifier(bold),
    }
}

fn message_style(level: Level) -> Style {
    match level {
        Level::Debug => dark(),
        Level::Error | Level::Critical | Level::Alert | Level::Emergency => {
            Style::new().add_modifier(Modifier::BOLD)
        }
        _ => Style::new(),
    }
}

/// Frames do código da aplicação (`app/`) em destaque; `vendor/` e `{main}` esmaecidos.
pub fn frame_style(line: &str) -> Style {
    if line.starts_with("[previous exception]") {
        Style::new().fg(Color::Red)
    } else if line.contains("/vendor/") || line.ends_with("{main}") {
        dark()
    } else if line.contains("/app/") {
        Style::new().fg(Color::Yellow)
    } else {
        dim()
    }
}

fn dark() -> Style {
    Style::new().fg(Color::DarkGray)
}

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

/// Converte uma `Line` em texto com sequências ANSI (ou texto puro se `color` = false).
pub fn to_ansi(line: &Line, color: bool) -> String {
    let mut out = String::new();
    for span in &line.spans {
        let style = line.style.patch(span.style);
        let codes = sgr_codes(style);
        if color && !codes.is_empty() {
            out += &format!("\x1b[{}m{}\x1b[0m", codes.join(";"), span.content);
        } else {
            out += &span.content;
        }
    }
    out
}

fn sgr_codes(style: Style) -> Vec<String> {
    let mut codes = Vec::new();
    let m = style.add_modifier;
    for (flag, code) in [
        (Modifier::BOLD, "1"),
        (Modifier::DIM, "2"),
        (Modifier::ITALIC, "3"),
        (Modifier::UNDERLINED, "4"),
        (Modifier::REVERSED, "7"),
    ] {
        if m.contains(flag) {
            codes.push(code.to_string());
        }
    }
    if let Some(fg) = style.fg {
        codes.extend(color_code(fg, false));
    }
    if let Some(bg) = style.bg {
        codes.extend(color_code(bg, true));
    }
    codes
}

fn color_code(color: Color, bg: bool) -> Option<String> {
    let basic = |n: u8| Some((if bg { n + 10 } else { n }).to_string());
    let ext = if bg { 48 } else { 38 };
    match color {
        Color::Reset => None,
        Color::Black => basic(30),
        Color::Red => basic(31),
        Color::Green => basic(32),
        Color::Yellow => basic(33),
        Color::Blue => basic(34),
        Color::Magenta => basic(35),
        Color::Cyan => basic(36),
        Color::Gray => basic(37),
        Color::DarkGray => basic(90),
        Color::LightRed => basic(91),
        Color::LightGreen => basic(92),
        Color::LightYellow => basic(93),
        Color::LightBlue => basic(94),
        Color::LightMagenta => basic(95),
        Color::LightCyan => basic(96),
        Color::White => basic(97),
        Color::Indexed(i) => Some(format!("{ext};5;{i}")),
        Color::Rgb(r, g, b) => Some(format!("{ext};2;{r};{g};{b}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grouper::group_all;

    fn plain(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| to_ansi(l, false))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn plain_layout() {
        let entries = group_all("[2026-12-11 10:00:00] local.ERROR: falhou {\"id\":1}");
        let f = Formatter::new(None, TraceMode::All);
        assert_eq!(
            plain(&f.format(&entries[0])),
            "10:00:00  ERROR      [local]  falhou {\"id\":1}"
        );
        assert_eq!(date_of(&entries[0]), Some("2026-12-11"));
    }

    #[test]
    fn trace_limit_and_hide() {
        let entries = group_all(
            "[2026-12-11 10:00:00] local.ERROR: x {\"exception\":\"[object] (E(code: 0): x at /a.php:1)\n\
             [stacktrace]\n#0 /var/www/app/A.php(1): a()\n#1 /var/www/vendor/B.php(2): b()\n#2 {main}\n\"} ",
        );
        let limited = plain(&Formatter::new(None, TraceMode::Limit(1)).format(&entries[0]));
        assert!(limited.contains("↳ E(code: 0): x at /a.php:1"));
        assert!(limited.contains("#0 /var/www/app/A.php"));
        assert!(!limited.contains("#1"));
        assert!(limited.contains("… +2 linhas de stack trace"));

        let hidden = plain(&Formatter::new(None, TraceMode::Hide).format(&entries[0]));
        assert!(!hidden.contains("#0"));
        assert!(hidden.contains("… +3 linhas"));

        let detail = plain(&Formatter::new(None, TraceMode::Hide).format_detail(&entries[0]));
        assert!(detail.contains("Stack trace (3 linhas)"));
        assert!(detail.contains("#2 {main}"));
    }

    #[test]
    fn grep_highlight_and_ansi() {
        let entries = group_all("[2026-12-11 10:00:00] local.INFO: pagamento aprovado");
        let f = Formatter::new(Some(Regex::new("pagamento").unwrap()), TraceMode::All);
        let lines = f.format(&entries[0]);
        let ansi = to_ansi(&lines[0], true);
        assert!(ansi.contains("\x1b[1;7mpagamento\x1b[0m"), "{ansi:?}");
        assert!(ansi.contains("\x1b[1;94mINFO"));
        assert_eq!(
            to_ansi(&lines[0], false),
            "10:00:00  INFO       [local]  pagamento aprovado"
        );
    }

    #[test]
    fn trace_mode_cycle() {
        assert_eq!(TraceMode::All.next(), TraceMode::Limit(TRACE_SUMMARY_LINES));
        assert_eq!(TraceMode::Limit(2).next(), TraceMode::Hide);
        assert_eq!(TraceMode::Hide.next(), TraceMode::All);
    }
}
