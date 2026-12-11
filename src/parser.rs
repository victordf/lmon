//! Modelo de uma entrada de log e parser do formato Laravel/Monolog,
//! com fallback genérico por palavra-chave para linhas em outros formatos.

use std::sync::LazyLock;

use clap::ValueEnum;
use regex::Regex;
use serde_json::Value;

/// Níveis PSR-3, ordenados por gravidade (`Unknown` é o menor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Level {
    #[value(skip)]
    Unknown,
    Debug,
    Info,
    Notice,
    Warning,
    Error,
    Critical,
    Alert,
    Emergency,
}

impl Level {
    pub fn from_name(name: &str) -> Level {
        match name.to_ascii_lowercase().as_str() {
            "debug" | "trace" => Level::Debug,
            "info" => Level::Info,
            "notice" => Level::Notice,
            "warn" | "warning" => Level::Warning,
            "err" | "error" | "fatal" => Level::Error,
            "crit" | "critical" => Level::Critical,
            "alert" => Level::Alert,
            "emerg" | "emergency" => Level::Emergency,
            _ => Level::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Unknown => "",
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Notice => "NOTICE",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
            Level::Critical => "CRITICAL",
            Level::Alert => "ALERT",
            Level::Emergency => "EMERGENCY",
        }
    }

    /// Detecta o nível em uma linha de formato desconhecido pela primeira palavra-chave.
    fn detect(line: &str) -> Level {
        static KEYWORD: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?i)\b(emerg|emergency|alert|crit|critical|fatal|err|error|warn|warning|notice|info|debug|trace)\b",
            )
            .unwrap()
        });
        KEYWORD
            .find(line)
            .map(|m| Level::from_name(m.as_str()))
            .unwrap_or(Level::Unknown)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    /// Ex.: `2026-12-11 10:00:00` (None em linhas genéricas).
    pub timestamp: Option<String>,
    /// Ambiente/canal do Laravel (`local`, `production`...).
    pub env: Option<String>,
    pub level: Level,
    pub message: String,
    /// Contexto JSON do Monolog (sem a chave `exception`).
    pub context: Option<Value>,
    /// Resumo da exceção: `ErrorException(code: 0): ... at /arquivo.php:15`.
    pub exception: Option<String>,
    /// Linhas do stack trace (já sem `[stacktrace]` e sem o fechamento `"}`).
    pub trace: Vec<String>,
    /// Texto original completo (usado pelo `--grep`).
    pub raw: String,
}

static ENTRY_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[\d{4}-\d{2}-\d{2}[ T]").unwrap());

static LARAVEL_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[(\d{4}-\d{2}-\d{2}[ T][^\]]+)\] ([\w-]+)\.(\w+): ?(.*)$").unwrap()
});

const EXCEPTION_MARKER: &str = r#""exception":"[object] "#;

/// A linha abre uma nova entrada do Laravel?
pub fn is_entry_start(line: &str) -> bool {
    ENTRY_START.is_match(line)
}

/// Converte as linhas de uma entrada (cabeçalho + continuação) em `LogEntry`.
/// Se o cabeçalho não estiver no formato Laravel, cai no parser genérico.
pub fn parse_entry(lines: &[String]) -> LogEntry {
    let raw = lines.join("\n");
    let Some(caps) = lines.first().and_then(|l| LARAVEL_HEADER.captures(l)) else {
        return parse_generic(&raw);
    };

    let timestamp = caps[1].to_string();
    let env = caps[2].to_string();
    let level = Level::from_name(&caps[3]);
    let body = &caps[4];

    let (message, context, exception) = match body.find(EXCEPTION_MARKER) {
        Some(pos) => split_exception(body, pos),
        None => {
            let (msg, ctx) = split_context(body);
            (msg, ctx, None)
        }
    };

    let trace = lines[1..]
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.is_empty() && *l != "[stacktrace]" && !l.trim_start().starts_with("\"}"))
        .map(unescape)
        .collect();

    LogEntry {
        timestamp: Some(timestamp),
        env: Some(env),
        level,
        message,
        context,
        exception,
        trace,
        raw,
    }
}

/// Linha fora do formato Laravel: nível por palavra-chave, mensagem = linha inteira.
pub fn parse_generic(line: &str) -> LogEntry {
    LogEntry {
        timestamp: None,
        env: None,
        level: Level::detect(line),
        message: line.to_string(),
        context: None,
        exception: None,
        trace: Vec::new(),
        raw: line.to_string(),
    }
}

/// Separa `mensagem {"contexto":1} [extra]` em mensagem + contexto.
/// O primeiro valor tem de ser um objeto (ou lista vazia) para não confundir
/// colchetes/chaves que fazem parte da própria mensagem.
fn split_context(body: &str) -> (String, Option<Value>) {
    for (i, _) in body.match_indices(['{', '[']) {
        if i == 0 || !body[..i].ends_with(' ') {
            continue;
        }
        let mut values = Vec::new();
        let mut valid = true;
        for v in serde_json::Deserializer::from_str(&body[i..]).into_iter::<Value>() {
            match v {
                Ok(v) if is_monolog_bag(&v) => values.push(v),
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if valid && !values.is_empty() {
            let context = values.into_iter().find(|v| !is_empty_json(v));
            return (body[..i].trim_end().to_string(), context);
        }
    }
    (body.to_string(), None)
}

/// Mensagem de exceção: `msg {"userId":1,"exception":"[object] (Exc(code: 0): x at f.php:1)`.
fn split_exception(body: &str, marker_pos: usize) -> (String, Option<Value>, Option<String>) {
    let ctx_start = body[..marker_pos].rfind(" {").map(|p| p + 1);
    let message = match ctx_start {
        Some(p) => body[..p].trim_end().to_string(),
        None => body[..marker_pos].trim_end().to_string(),
    };

    // Chaves que vêm antes de "exception" (ex.: {"userId":1,) formam o contexto.
    let context = ctx_start.and_then(|p| {
        let partial = body[p..marker_pos].trim_end().trim_end_matches(',');
        serde_json::from_str::<Value>(&format!("{partial}}}"))
            .ok()
            .filter(|v| !is_empty_json(v))
    });

    let summary = body[marker_pos + EXCEPTION_MARKER.len()..].trim();
    let summary = summary
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(summary);

    (message, context, Some(unescape(summary)))
}

fn is_monolog_bag(v: &Value) -> bool {
    match v {
        Value::Object(_) => true,
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn is_empty_json(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

/// O Monolog grava a exceção dentro de uma string JSON: desfaz `\\` e `\"`.
fn unescape(s: &str) -> String {
    s.replace("\\\\", "\\")
        .replace("\\\"", "\"")
        .replace("\\/", "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(String::from).collect()
    }

    #[test]
    fn level_ordering() {
        assert!(Level::Emergency > Level::Error);
        assert!(Level::Error > Level::Warning);
        assert!(Level::Debug > Level::Unknown);
    }

    #[test]
    fn parses_simple_line() {
        let e = parse_entry(&lines("[2026-12-11 10:00:00] local.INFO: Usuário logado"));
        assert_eq!(e.timestamp.as_deref(), Some("2026-12-11 10:00:00"));
        assert_eq!(e.env.as_deref(), Some("local"));
        assert_eq!(e.level, Level::Info);
        assert_eq!(e.message, "Usuário logado");
        assert_eq!(e.context, None);
    }

    #[test]
    fn parses_context_and_extra() {
        let e = parse_entry(&lines(
            r#"[2026-12-11 10:00:00] production.WARNING: Pagamento lento {"order_id":42,"ms":1500} []"#,
        ));
        assert_eq!(e.level, Level::Warning);
        assert_eq!(e.message, "Pagamento lento");
        assert_eq!(e.context.unwrap()["order_id"], 42);
    }

    #[test]
    fn brackets_inside_message_are_kept() {
        let e = parse_entry(&lines(
            "[2026-12-11 10:00:00] local.DEBUG: lista [1, 2] {x}",
        ));
        assert_eq!(e.message, "lista [1, 2] {x}");
        assert_eq!(e.context, None);
    }

    #[test]
    fn parses_iso_timestamp() {
        let e = parse_entry(&lines(
            "[2026-12-11T10:00:00.123456+00:00] testing.ERROR: falhou",
        ));
        assert_eq!(
            e.timestamp.as_deref(),
            Some("2026-12-11T10:00:00.123456+00:00")
        );
        assert_eq!(e.level, Level::Error);
    }

    #[test]
    fn parses_exception_with_trace() {
        let text = r#"[2026-12-11 10:00:00] local.ERROR: Undefined variable $x {"userId":7,"exception":"[object] (ErrorException(code: 0): Undefined variable $x at /var/www/app/Http/Controllers/HomeController.php:15)
[stacktrace]
#0 /var/www/vendor/laravel/framework/src/Illuminate/Foundation/Bootstrap/HandleExceptions.php(255): Illuminate\\Foundation\\Bootstrap\\HandleExceptions->handleError()
#1 /var/www/app/Http/Controllers/HomeController.php(15): foo()
#2 {main}
"} "#;
        let e = parse_entry(&lines(text));
        assert_eq!(e.level, Level::Error);
        assert_eq!(e.message, "Undefined variable $x");
        assert_eq!(e.context.unwrap()["userId"], 7);
        assert_eq!(
            e.exception.as_deref(),
            Some(
                "ErrorException(code: 0): Undefined variable $x at /var/www/app/Http/Controllers/HomeController.php:15"
            )
        );
        assert_eq!(e.trace.len(), 3);
        assert!(e.trace[0].contains(r"Illuminate\Foundation\Bootstrap"));
        assert_eq!(e.trace[2], "#2 {main}");
    }

    #[test]
    fn generic_fallback_detects_level() {
        let e = parse_generic("2026/12/11 nginx [warn] upstream lento");
        assert_eq!(e.level, Level::Warning);
        assert_eq!(e.timestamp, None);
        assert_eq!(parse_generic("tudo certo por aqui").level, Level::Unknown);
        assert_eq!(parse_generic("FATAL: banco fora").level, Level::Error);
    }
}
