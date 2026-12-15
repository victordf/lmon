//! Saída do `queue:work` → execuções de jobs com seus logs.
//!
//! Formatos aceitos:
//! - texto (todas as versões ≥ 9): `  2026-12-15 10:42:03 App\Jobs\X ...... RUNNING`
//!   e `  2026-12-15 10:42:04 App\Jobs\X ...... 15.62ms DONE` (ou `FAIL`);
//! - texto antigo (≤ 8): `[2026-12-15 10:42:03][12] Processing: App\Jobs\X`;
//! - `--json` (Laravel 13+): `{"job":"App\\Jobs\\X","uuid":"…","status":"starting",…}`.
//!
//! Linhas que não são do worker (logs do Monolog no stderr, dumps) passam pelo `Grouper`
//! e são anexadas à execução em andamento daquela origem.

use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;
use std::time::Instant;

use regex::Regex;
use serde_json::Value;

use crate::grouper::Grouper;
use crate::parser::LogEntry;
use crate::plain::FLUSH_AFTER;

pub const MAX_EXECUTIONS: usize = 500;
/// Segundos depois do fim em que um log ainda pertence à execução.
const AFTER_FINISH: i64 = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExecStatus {
    Running,
    Done,
    Failed,
    /// Falhou e voltou para a fila (vai tentar de novo).
    Released,
}

impl ExecStatus {
    pub fn label(self) -> &'static str {
        match self {
            ExecStatus::Running => "RUNNING",
            ExecStatus::Done => "DONE",
            ExecStatus::Failed => "FAIL",
            ExecStatus::Released => "RETRY",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Execution {
    pub job: String,
    pub uuid: Option<String>,
    pub queue: Option<String>,
    /// De onde veio: "worker do lmon" ou "container X".
    pub origin: String,
    /// `YYYY-MM-DD HH:MM:SS`.
    pub started: String,
    pub finished: Option<String>,
    pub duration: Option<String>,
    pub status: ExecStatus,
    pub error: Option<String>,
    pub logs: Vec<LogEntry>,
    /// Algum log foi associado só pelo horário (pode ser de outra origem).
    pub logs_by_time: bool,
    /// Recebeu logs pelo próprio stream do worker (exatos): não precisa do horário.
    pub streamed: bool,
}

#[derive(Debug, PartialEq)]
pub enum WorkerLine {
    Start {
        time: String,
        job: String,
        uuid: Option<String>,
        queue: Option<String>,
    },
    Finish {
        time: String,
        job: String,
        uuid: Option<String>,
        duration: Option<String>,
        status: ExecStatus,
        error: Option<String>,
    },
    /// Linha do worker sem execução (STOPPED, PAUSED...).
    Ignore,
    Other,
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap());
static TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}) (.+?)\s*\b(RUNNING|DONE|FAIL)\s*$")
        .unwrap()
});
static TEXT_OTHER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} (Worker|Queue) ").unwrap()
});
static LEGACY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\[(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})\]\[[^\]]*\] (Processing|Processed|Failed): +(\S+)",
    )
    .unwrap()
});

pub fn strip_ansi(line: &str) -> String {
    ANSI.replace_all(line, "").into_owned()
}

pub fn parse_line(line: &str) -> WorkerLine {
    let t = line.trim();
    if t.starts_with('{') {
        return parse_json(t);
    }
    if let Some(c) = LEGACY.captures(line) {
        let time = c[1].to_string();
        let job = c[3].to_string();
        return match &c[2] {
            "Processing" => WorkerLine::Start {
                time,
                job,
                uuid: None,
                queue: None,
            },
            kind => WorkerLine::Finish {
                time,
                job,
                uuid: None,
                duration: None,
                status: if kind == "Processed" {
                    ExecStatus::Done
                } else {
                    ExecStatus::Failed
                },
                error: None,
            },
        };
    }
    if TEXT_OTHER.is_match(line) {
        return WorkerLine::Ignore;
    }
    let Some(c) = TEXT.captures(line) else {
        return WorkerLine::Other;
    };
    let time = c[1].to_string();
    let middle = c[2].trim();
    let job = middle.split_whitespace().next().unwrap_or("?").to_string();
    if &c[3] == "RUNNING" {
        return WorkerLine::Start {
            time,
            job,
            uuid: None,
            queue: None,
        };
    }
    // Depois dos pontos vem "15.62ms" (e "20MB" no modo verbose).
    let tail = match middle.rfind("..") {
        Some(i) => &middle[i..],
        None => &middle[job.len()..],
    };
    let duration: Vec<&str> = tail
        .trim_start_matches('.')
        .split_whitespace()
        .filter(|t| t.starts_with(|c: char| c.is_ascii_digit()) && !t.ends_with("MB"))
        .collect();
    WorkerLine::Finish {
        time,
        job,
        uuid: None,
        duration: (!duration.is_empty()).then(|| duration.join(" ")),
        status: if &c[3] == "DONE" {
            ExecStatus::Done
        } else {
            ExecStatus::Failed
        },
        error: None,
    }
}

fn parse_json(line: &str) -> WorkerLine {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return WorkerLine::Other;
    };
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let Some(job) = s("job") else {
        return if v.get("status").is_some() {
            WorkerLine::Ignore
        } else {
            WorkerLine::Other
        };
    };
    let time = s("timestamp")
        .map(|t| normalize_time(&t))
        .unwrap_or_default();
    let uuid = s("uuid");
    match v["status"].as_str() {
        Some("starting") => WorkerLine::Start {
            time,
            job,
            uuid,
            queue: s("queue"),
        },
        Some(status) => {
            let error = match (s("exception"), s("message")) {
                (Some(e), Some(m)) => Some(format!("{e}: {m}")),
                (e, m) => e.or(m),
            };
            WorkerLine::Finish {
                time,
                job,
                uuid,
                duration: v["duration"].as_f64().map(format_seconds),
                status: match status {
                    "success" => ExecStatus::Done,
                    "released_after_exception" => ExecStatus::Released,
                    _ => ExecStatus::Failed,
                },
                error,
            }
        }
        None => WorkerLine::Other,
    }
}

/// `2026-12-15T10:42:03.123+00:00` → `2026-12-15 10:42:03`.
pub fn normalize_time(ts: &str) -> String {
    ts.get(..19).unwrap_or(ts).replacen('T', " ", 1)
}

/// `later - earlier` em segundos, para horários `YYYY-MM-DD HH:MM:SS` do mesmo dia.
fn seconds_after(earlier: &str, later: &str) -> Option<i64> {
    if earlier.get(..10)? != later.get(..10)? {
        return None;
    }
    let secs = |t: &str| -> Option<i64> {
        let h: i64 = t.get(11..13)?.parse().ok()?;
        let m: i64 = t.get(14..16)?.parse().ok()?;
        let s: i64 = t.get(17..19)?.parse().ok()?;
        Some(h * 3600 + m * 60 + s)
    };
    let d = secs(later)? - secs(earlier)?;
    (d >= 0).then_some(d)
}

fn format_seconds(s: f64) -> String {
    if s < 1.0 {
        format!("{:.2}ms", s * 1000.0)
    } else if s < 60.0 {
        format!("{s:.2}s")
    } else {
        format!("{}m {}s", (s / 60.0) as u64, (s % 60.0) as u64)
    }
}

/// Execuções conhecidas, das mais antigas para as mais novas.
#[derive(Default)]
pub struct Tracker {
    pub executions: VecDeque<Execution>,
    groupers: HashMap<String, (Grouper, Instant)>,
}

impl Tracker {
    /// Processa uma linha de uma origem. Devolve true se algo mudou.
    pub fn line(&mut self, origin: &str, raw: &str) -> bool {
        let line = strip_ansi(raw);
        match parse_line(&line) {
            WorkerLine::Start {
                time,
                job,
                uuid,
                queue,
            } => {
                self.flush(origin);
                self.push(Execution {
                    job,
                    uuid,
                    queue,
                    origin: origin.to_string(),
                    started: time,
                    finished: None,
                    duration: None,
                    status: ExecStatus::Running,
                    error: None,
                    logs: Vec::new(),
                    logs_by_time: false,
                    streamed: false,
                });
                true
            }
            WorkerLine::Finish {
                time,
                job,
                uuid,
                duration,
                status,
                error,
            } => {
                self.flush(origin);
                let exec = match self.running_mut(origin, &job, uuid.as_deref()) {
                    Some(e) => e,
                    None => {
                        // Começou antes de o lmon começar a ler.
                        self.push(Execution {
                            job,
                            uuid,
                            queue: None,
                            origin: origin.to_string(),
                            started: time.clone(),
                            finished: None,
                            duration: None,
                            status,
                            error: None,
                            logs: Vec::new(),
                            logs_by_time: false,
                            streamed: false,
                        });
                        self.executions.back_mut().expect("acabou de entrar")
                    }
                };
                exec.finished = Some(time);
                exec.duration = duration;
                exec.status = status;
                exec.error = error;
                true
            }
            WorkerLine::Ignore => false,
            WorkerLine::Other => {
                let (grouper, last) = self
                    .groupers
                    .entry(origin.to_string())
                    .or_insert_with(|| (Grouper::new(), Instant::now()));
                *last = Instant::now();
                let entries = grouper.push(&line);
                self.attach(origin, entries)
            }
        }
    }

    /// Emite todas as entradas pendentes (testes).
    #[cfg(test)]
    pub fn tick_now(&mut self) {
        let origins: Vec<String> = self.groupers.keys().cloned().collect();
        for o in origins {
            self.flush(&o);
        }
    }

    /// Emite as entradas pendentes há mais de `FLUSH_AFTER` (chamar periodicamente).
    pub fn tick(&mut self) -> bool {
        let due: Vec<String> = self
            .groupers
            .iter()
            .filter(|(_, (g, last))| g.has_pending() && last.elapsed() >= FLUSH_AFTER)
            .map(|(o, _)| o.clone())
            .collect();
        let mut changed = false;
        for origin in due {
            changed |= self.flush(&origin);
        }
        changed
    }

    /// Associa uma entrada do `laravel.log` à execução que estava rodando naquele
    /// horário (aproximado: com workers em paralelo pode cair na execução errada).
    pub fn attach_by_time(&mut self, entry: &LogEntry) -> bool {
        let Some(ts) = entry.timestamp.as_deref().map(normalize_time) else {
            return false;
        };
        let found = self.executions.iter_mut().rev().find(|e| {
            !e.streamed
                && e.started.as_str() <= ts.as_str()
                && match &e.finished {
                    Some(end) => ts.as_str() <= end.as_str(),
                    None => e.status == ExecStatus::Running,
                }
        });
        match found {
            Some(e) => {
                e.logs.push(entry.clone());
                e.logs_by_time = true;
                true
            }
            None => false,
        }
    }

    #[cfg(test)]
    pub fn running(&self) -> usize {
        self.executions
            .iter()
            .filter(|e| e.status == ExecStatus::Running)
            .count()
    }

    fn flush(&mut self, origin: &str) -> bool {
        let entries: Vec<LogEntry> = self
            .groupers
            .get_mut(origin)
            .and_then(|(g, _)| g.flush())
            .into_iter()
            .collect();
        self.attach(origin, entries)
    }

    /// Anexa à execução em andamento da origem. Sem uma em andamento, à última que
    /// terminou há até [`AFTER_FINISH`] s: o Laravel reporta a exceção de um job (log
    /// ERROR com o trace) *depois* de escrever a linha FAIL. O resto (boot do
    /// worker etc.) é descartado.
    fn attach(&mut self, origin: &str, entries: Vec<LogEntry>) -> bool {
        let mut changed = false;
        for entry in entries {
            let mut mine = self
                .executions
                .iter_mut()
                .rev()
                .filter(|e| e.origin == origin);
            let Some(last) = mine.next() else { break };
            let target = if last.status == ExecStatus::Running {
                Some(last)
            } else {
                let ts = entry.timestamp.as_deref().map(normalize_time);
                match (&last.finished, ts) {
                    (Some(end), Some(ts))
                        if seconds_after(end, &ts).is_some_and(|d| d <= AFTER_FINISH) =>
                    {
                        Some(last)
                    }
                    _ => None,
                }
            };
            if let Some(exec) = target {
                exec.streamed = true;
                exec.logs.push(entry);
                changed = true;
            }
        }
        changed
    }

    fn running_mut(
        &mut self,
        origin: &str,
        job: &str,
        uuid: Option<&str>,
    ) -> Option<&mut Execution> {
        self.executions.iter_mut().rev().find(|e| {
            e.origin == origin
                && e.status == ExecStatus::Running
                && match (uuid, e.uuid.as_deref()) {
                    (Some(a), Some(b)) => a == b,
                    _ => e.job == job,
                }
        })
    }

    fn push(&mut self, e: Execution) {
        self.executions.push_back(e);
        while self.executions.len() > MAX_EXECUTIONS {
            self.executions.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_generic;

    #[test]
    fn parses_text_lines() {
        assert_eq!(
            parse_line(r"  2026-12-15 10:42:03 App\Jobs\Enviar ................... RUNNING"),
            WorkerLine::Start {
                time: "2026-12-15 10:42:03".into(),
                job: r"App\Jobs\Enviar".into(),
                uuid: None,
                queue: None
            }
        );
        assert_eq!(
            parse_line(r"  2026-12-15 10:42:04 App\Jobs\Enviar ........... 15.62ms DONE"),
            WorkerLine::Finish {
                time: "2026-12-15 10:42:04".into(),
                job: r"App\Jobs\Enviar".into(),
                uuid: None,
                duration: Some("15.62ms".into()),
                status: ExecStatus::Done,
                error: None
            }
        );
        // Verbose (id, conexão, fila, memória) e sem pontos (terminal estreito).
        let WorkerLine::Finish {
            duration, status, ..
        } = parse_line(r"  2026-12-15 10:42:04 App\Jobs\X 12 redis default ..... 2.01s 24MB FAIL")
        else {
            panic!()
        };
        assert_eq!(
            (duration.as_deref(), status),
            (Some("2.01s"), ExecStatus::Failed)
        );
        let WorkerLine::Finish { duration, .. } =
            parse_line(r"  2026-12-15 10:42:04 App\Jobs\X  3.5ms DONE")
        else {
            panic!()
        };
        assert_eq!(duration.as_deref(), Some("3.5ms"));

        assert_eq!(
            parse_line("  2026-12-15 10:42:04 Worker STOPPED Memory exceeded"),
            WorkerLine::Ignore
        );
        assert_eq!(
            parse_line("[2026-12-15 10:00:00] local.INFO: oi"),
            WorkerLine::Other
        );
        assert!(matches!(
            parse_line(r"[2026-12-15 10:00:00][7] Processed:  App\Jobs\Velho"),
            WorkerLine::Finish {
                status: ExecStatus::Done,
                ..
            }
        ));
    }

    #[test]
    fn parses_json_lines() {
        let start = r#"{"level":"info","id":"1","uuid":"u-1","queue":"default","job":"App\\Jobs\\Enviar","status":"starting","attempts":1,"timestamp":"2026-12-15T10:42:03.123456-03:00"}"#;
        assert_eq!(
            parse_line(start),
            WorkerLine::Start {
                time: "2026-12-15 10:42:03".into(),
                job: r"App\Jobs\Enviar".into(),
                uuid: Some("u-1".into()),
                queue: Some("default".into())
            }
        );
        let fail = r#"{"level":"warning","uuid":"u-1","job":"App\\Jobs\\Enviar","status":"released_after_exception","exception":"RuntimeException","message":"SMTP fora","timestamp":"2026-12-15T10:42:05.0-03:00","duration":1.5}"#;
        let WorkerLine::Finish {
            status,
            error,
            duration,
            ..
        } = parse_line(fail)
        else {
            panic!()
        };
        assert_eq!(status, ExecStatus::Released);
        assert_eq!(error.as_deref(), Some("RuntimeException: SMTP fora"));
        assert_eq!(duration.as_deref(), Some("1.50s"));
        assert_eq!(
            parse_line(r#"{"status":"stopped","reason":"memory"}"#),
            WorkerLine::Ignore
        );
    }

    #[test]
    fn tracks_executions_with_logs() {
        let mut t = Tracker::default();
        let o = "worker do lmon";
        t.line(
            o,
            "\x1b[90m  2026-12-15 10:00:00\x1b[0m App\\Jobs\\A ..... RUNNING",
        );
        t.line(o, "[2026-12-15 10:00:00] local.INFO: enviando {\"id\":1}");
        t.line(o, "[2026-12-15 10:00:01] local.ERROR: deu ruim");
        t.line(o, "#0 /var/www/app/Jobs/A.php(10): x()");
        assert_eq!(t.running(), 1);
        t.line(o, "  2026-12-15 10:00:01 App\\Jobs\\A ..... 1.2s FAIL");
        t.line(o, "  2026-12-15 10:00:02 App\\Jobs\\B ..... RUNNING");
        t.line(o, "  2026-12-15 10:00:02 App\\Jobs\\B ..... 3ms DONE");

        let a = &t.executions[0];
        assert_eq!(a.status, ExecStatus::Failed);
        assert_eq!(a.duration.as_deref(), Some("1.2s"));
        assert_eq!(a.logs.len(), 2);
        assert_eq!(a.logs[1].trace.len(), 1);
        assert!(t.executions[1].logs.is_empty());

        // O report da exceção chega depois do FAIL: vai para a execução que acabou.
        t.line(o, "[2026-12-15 10:00:03] local.ERROR: report tardio");
        t.line(o, "[2026-12-15 10:00:30] local.INFO: worker ocioso");
        t.tick_now();
        assert_eq!(t.executions[1].logs.len(), 1);
        assert_eq!(t.executions[1].logs[0].message, "report tardio");
        assert_eq!(t.running(), 0);

        // Fim sem início conhecido: entra mesmo assim.
        t.line(
            "container q",
            "  2026-12-15 10:00:03 App\\Jobs\\C ..... 5ms DONE",
        );
        assert_eq!(t.executions[2].origin, "container q");

        // Associação pelo horário.
        t.line(
            "container q",
            "  2026-12-15 10:00:04 App\\Jobs\\D ..... RUNNING",
        );
        let mut e = parse_generic("x");
        e.timestamp = Some("2026-12-15T10:00:05".into());
        assert!(t.attach_by_time(&e));
        assert!(t.executions[3].logs_by_time);
        e.timestamp = Some("2026-12-15 09:00:00".into());
        assert!(!t.attach_by_time(&e));
    }
}
