//! Conversa com o Laravel: envia o `bridge.php` pelo stdin do `php` e lê a linha
//! `__LMON__{json}` que ele imprime.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::jobs::exec::{Exec, Output};
use crate::jobs::runtime::Runtime;

pub const SCRIPT: &str = include_str!("bridge.php");
const TIMEOUT: Duration = Duration::from_secs(20);
const MARKER: &str = "__LMON__";
/// O Xdebug dos containers de desenvolvimento tenta conectar a cada execução: atrasa
/// e escreve avisos. O lmon não precisa dele.
pub const NO_XDEBUG: (&str, &str) = ("XDEBUG_MODE", "off");

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Probe {
    pub laravel: String,
    pub php: String,
    pub connection: Option<String>,
    pub driver: Option<String>,
    pub queue: Option<String>,
    pub work_json: bool,
    pub horizon: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub connection: Option<String>,
    pub driver: Option<String>,
    /// Horário do servidor (unix), base para "há 3m".
    pub now: i64,
    pub jobs: Vec<QueuedJob>,
    pub sizes: BTreeMap<String, u64>,
    pub failed: Vec<FailedJob>,
    pub failed_total: usize,
    pub failed_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Running,
    #[default]
    Pending,
    Delayed,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct QueuedJob {
    pub id: Option<String>,
    pub queue: String,
    pub state: JobState,
    pub name: String,
    pub uuid: Option<String>,
    pub attempts: Option<u32>,
    pub max_tries: Option<u32>,
    pub timeout: Option<u32>,
    /// Database: quando foi reservado (running) ou criado.
    pub since: Option<i64>,
    /// Quando fica disponível (delayed) ou quando a reserva expira (running no redis).
    pub available_at: Option<i64>,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct FailedJob {
    pub id: String,
    pub connection: Option<String>,
    pub queue: Option<String>,
    pub name: String,
    pub failed_at: String,
    pub exception: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Message {
    pub message: String,
}

pub fn probe(exec: &dyn Exec, rt: &Runtime) -> Result<Probe, String> {
    call(exec, rt, &["probe"])
}

pub fn snapshot(
    exec: &dyn Exec,
    rt: &Runtime,
    limit: usize,
    queues: &[String],
) -> Result<Snapshot, String> {
    let limit = limit.to_string();
    let mut args = vec!["snapshot", limit.as_str()];
    args.extend(queues.iter().map(String::as_str));
    call(exec, rt, &args)
}

pub fn retry(exec: &dyn Exec, rt: &Runtime, id: &str) -> Result<Message, String> {
    call(exec, rt, &["retry", id])
}

pub fn forget(exec: &dyn Exec, rt: &Runtime, id: &str) -> Result<Message, String> {
    call(exec, rt, &["forget", id])
}

fn call<T: DeserializeOwned>(exec: &dyn Exec, rt: &Runtime, args: &[&str]) -> Result<T, String> {
    let mut php_args = vec!["--"];
    php_args.extend(args);
    let out = exec
        .run(&rt.php_cmd(&php_args, &[NO_XDEBUG]), Some(SCRIPT), TIMEOUT)
        .map_err(|e| e.to_string())?;
    let data = parse_response(&out)?;
    serde_json::from_value(data).map_err(|e| format!("resposta inesperada do bridge: {e}"))
}

/// Acha a linha `__LMON__` (ignorando avisos e ruído) e devolve o `data`.
pub fn parse_response(out: &Output) -> Result<Value, String> {
    let line = out
        .stdout
        .lines()
        .rev()
        .find_map(|l| l.find(MARKER).map(|i| &l[i + MARKER.len()..]));
    let Some(json) = line else {
        let why = [&out.stderr, &out.stdout]
            .iter()
            .flat_map(|s| s.lines())
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("sem resposta do PHP")
            .to_string();
        return Err(why);
    };
    let v: Value = serde_json::from_str(json).map_err(|e| format!("JSON inválido: {e}"))?;
    if v["ok"].as_bool() == Some(true) {
        Ok(v["data"].clone())
    } else {
        Err(v["error"]
            .as_str()
            .unwrap_or("erro desconhecido")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(stdout: &str, stderr: &str) -> Output {
        Output {
            success: true,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn parses_marker_ignoring_noise() {
        let o = out(
            "Warning: algo\n__LMON__{\"ok\":true,\"data\":{\"laravel\":\"11.0\"}}\n",
            "",
        );
        let p: Probe = serde_json::from_value(parse_response(&o).unwrap()).unwrap();
        assert_eq!(p.laravel, "11.0");
        assert!(!p.horizon);

        let o = out(
            "__LMON__{\"ok\":false,\"error\":\"PDOException: sem banco\"}",
            "",
        );
        assert_eq!(parse_response(&o).unwrap_err(), "PDOException: sem banco");

        let o = out("", "PHP Fatal error: boom\n");
        assert_eq!(parse_response(&o).unwrap_err(), "PHP Fatal error: boom");
        assert_eq!(
            parse_response(&out("", "")).unwrap_err(),
            "sem resposta do PHP"
        );
    }

    #[test]
    fn parses_snapshot() {
        let json = r#"{"connection":"database","driver":"database","now":1765800000,
          "jobs":[
            {"id":"1","queue":"default","state":"running","name":"App\\Jobs\\Enviar","attempts":1,
             "max_tries":3,"since":1765799990,"available_at":1765799990,"payload":{"uuid":"u1"}},
            {"id":"2","queue":"emails","state":"delayed","name":"App\\Jobs\\Lembrar","available_at":1765800600,"payload":{}}
          ],
          "sizes":{"default":1,"emails":1},
          "failed":[{"id":"f-1","queue":"default","name":"App\\Jobs\\Cobrar","failed_at":"2026-12-15 10:00:00",
                     "exception":"RuntimeException: falhou\n#0 /var/www/app/Jobs/Cobrar.php(20)","payload":{}}],
          "failed_total":7}"#;
        let s: Snapshot = serde_json::from_str(json).unwrap();
        assert_eq!(s.jobs[0].state, JobState::Running);
        assert_eq!(s.jobs[1].state, JobState::Delayed);
        assert_eq!(s.jobs[0].max_tries, Some(3));
        assert_eq!(s.sizes["emails"], 1);
        assert_eq!(s.failed[0].name, r"App\Jobs\Cobrar");
        assert_eq!(s.failed_total, 7);
    }
}
