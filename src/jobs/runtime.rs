//! Onde o PHP do projeto roda: no host, em um container Docker ou em lugar nenhum.
//!
//! Ordem da detecção: flags (`--php`, `--container`) → PHP do host (com `vendor/`)
//! → container cujo mount aponta para a raiz do projeto → indisponível.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::jobs::bridge::{self, Probe};
use crate::jobs::config::{Config, SavedContainer};
use crate::jobs::exec::{Cmd, Exec};

const DOCKER_TIMEOUT: Duration = Duration::from_secs(10);
/// Workdir usado quando nenhum mount do container aponta para o projeto.
pub const DEFAULT_WORKDIR: &str = "/var/www/html";

#[derive(Debug, Clone, PartialEq)]
pub enum Runtime {
    Host { php: PathBuf, root: PathBuf },
    Docker { container: String, workdir: String },
}

impl Runtime {
    /// `php <args>` no lugar certo (host na raiz do projeto, ou `docker exec -i -w`).
    pub fn php_cmd(&self, php_args: &[&str], env: &[(&str, &str)]) -> Cmd {
        match self {
            Runtime::Host { php, root } => {
                let mut cmd = Cmd::new(php.display().to_string(), php_args);
                cmd.cwd = Some(root.clone());
                cmd.env = env
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                cmd
            }
            Runtime::Docker { container, workdir } => {
                let mut args = vec!["exec".to_string(), "-i".to_string()];
                for (k, v) in env {
                    args.push("-e".into());
                    args.push(format!("{k}={v}"));
                }
                args.extend(["-w".to_string(), workdir.clone(), container.clone()]);
                args.push("php".into());
                args.extend(php_args.iter().map(|s| s.to_string()));
                Cmd {
                    program: "docker".into(),
                    args,
                    ..Cmd::default()
                }
            }
        }
    }

    /// Versão curta para a barra de status.
    pub fn short_label(&self) -> String {
        match self {
            Runtime::Host { .. } => "php do host".into(),
            Runtime::Docker { container, .. } => format!("docker: {container}"),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Runtime::Host { php, .. } => format!("php: {}", php.display()),
            Runtime::Docker { container, workdir } => format!("docker: {container} ({workdir})"),
        }
    }
}

/// Um container que pode rodar o PHP do projeto.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub name: String,
    pub workdir: String,
    /// Algum mount aponta para a raiz do projeto.
    pub matched: bool,
    /// Roda `queue:work`/`horizon` (seus logs são uma fonte de execuções).
    pub worker: bool,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Detection {
    Ready {
        runtime: Runtime,
        probe: Probe,
        /// Containers do projeto que rodam workers.
        workers: Vec<Candidate>,
        notes: Vec<String>,
    },
    /// Vários containers possíveis: o usuário escolhe na TUI.
    Choose {
        candidates: Vec<Candidate>,
        notes: Vec<String>,
    },
    Unavailable {
        notes: Vec<String>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub php: Option<PathBuf>,
    pub container: Option<String>,
    pub workdir: Option<String>,
}

pub fn detect(exec: &dyn Exec, root: &Path, ov: &Overrides, config: &Config) -> Detection {
    let mut notes = Vec::new();

    if let Some(container) = &ov.container {
        let containers = docker_containers(exec, root, &mut notes).unwrap_or_default();
        let workdir = ov
            .workdir
            .clone()
            .or_else(|| {
                containers
                    .iter()
                    .find(|c| &c.name == container)
                    .map(|c| c.workdir.clone())
            })
            .unwrap_or_else(|| DEFAULT_WORKDIR.into());
        let workers = containers
            .into_iter()
            .filter(|c| c.matched && c.worker)
            .collect();
        return ready_or_unavailable(exec, docker(container, &workdir), workers, notes);
    }

    // 1. PHP do host.
    let php = ov.php.clone().or_else(|| exec.which("php"));
    match php {
        Some(php) if exec.file_exists(&root.join("vendor/autoload.php")) => {
            let rt = Runtime::Host {
                php: php.clone(),
                root: root.to_path_buf(),
            };
            match bridge::probe(exec, &rt) {
                Ok(probe) => {
                    return Detection::Ready {
                        runtime: rt,
                        probe,
                        workers: Vec::new(),
                        notes,
                    };
                }
                Err(e) => notes.push(format!("PHP do host ({}) falhou: {e}", php.display())),
            }
        }
        Some(php) => notes.push(format!(
            "PHP encontrado ({}), mas o projeto não tem vendor/autoload.php no host",
            php.display()
        )),
        None => notes.push("PHP não encontrado no PATH".into()),
    }

    // 2. Docker.
    let Some(containers) = docker_containers(exec, root, &mut notes) else {
        return Detection::Unavailable { notes };
    };
    let workers: Vec<Candidate> = containers
        .iter()
        .filter(|c| c.matched && c.worker)
        .cloned()
        .collect();

    if let Some(saved) = config.container_for(root)
        && containers.iter().any(|c| c.name == saved.container)
    {
        let rt = docker(&saved.container, &saved.workdir);
        match bridge::probe(exec, &rt) {
            Ok(probe) => {
                return Detection::Ready {
                    runtime: rt,
                    probe,
                    workers,
                    notes,
                };
            }
            Err(e) => notes.push(format!("container salvo {} falhou: {e}", saved.container)),
        }
    }

    // Containers do projeto sem PHP (nginx, redis...) não servem para rodar comandos.
    let matched: Vec<Candidate> = containers
        .iter()
        .filter(|c| c.matched)
        .filter(|c| {
            let ok = has_php(exec, &c.name);
            if !ok {
                notes.push(format!("{} não tem php", c.name));
            }
            ok
        })
        .cloned()
        .collect();
    match matched.as_slice() {
        [] if containers.is_empty() => {
            notes.push("nenhum container Docker rodando".into());
            Detection::Unavailable { notes }
        }
        [] => {
            notes.push("nenhum container monta a pasta do projeto: escolha um".into());
            Detection::Choose {
                candidates: containers,
                notes,
            }
        }
        [only] => ready_or_unavailable(exec, docker(&only.name, &only.workdir), workers, notes),
        _ => Detection::Choose {
            candidates: matched,
            notes,
        },
    }
}

/// Valida a escolha feita na TUI.
pub fn choose(exec: &dyn Exec, c: &Candidate, workers: Vec<Candidate>) -> Detection {
    ready_or_unavailable(exec, docker(&c.name, &c.workdir), workers, Vec::new())
}

pub fn saved(rt: &Runtime) -> Option<SavedContainer> {
    match rt {
        Runtime::Docker { container, workdir } => Some(SavedContainer {
            container: container.clone(),
            workdir: workdir.clone(),
        }),
        Runtime::Host { .. } => None,
    }
}

fn docker(container: &str, workdir: &str) -> Runtime {
    Runtime::Docker {
        container: container.to_string(),
        workdir: workdir.to_string(),
    }
}

fn ready_or_unavailable(
    exec: &dyn Exec,
    rt: Runtime,
    workers: Vec<Candidate>,
    mut notes: Vec<String>,
) -> Detection {
    match bridge::probe(exec, &rt) {
        Ok(probe) => Detection::Ready {
            runtime: rt,
            probe,
            workers,
            notes,
        },
        Err(e) => {
            notes.push(format!("{} falhou: {e}", rt.label()));
            Detection::Unavailable { notes }
        }
    }
}

/// Containers rodando, ordenados: os que montam o projeto primeiro e, entre eles,
/// os que não são workers (o container `app` é o melhor para rodar comandos).
/// `None` quando o Docker não está disponível.
fn docker_containers(
    exec: &dyn Exec,
    root: &Path,
    notes: &mut Vec<String>,
) -> Option<Vec<Candidate>> {
    if exec.which("docker").is_none() {
        notes.push("Docker não encontrado no PATH".into());
        return None;
    }
    let ps = Cmd::new("docker", &["ps", "--format", "{{.Names}}"]);
    let names = match exec.run(&ps, None, DOCKER_TIMEOUT) {
        Ok(out) if out.success => out.stdout,
        Ok(out) => {
            notes.push(format!(
                "Docker não está acessível: {}",
                first_line(&out.stderr)
            ));
            return None;
        }
        Err(e) => {
            notes.push(format!("Docker não está acessível: {e}"));
            return None;
        }
    };
    let names: Vec<&str> = names
        .lines()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        return Some(Vec::new());
    }
    let mut args = vec!["inspect"];
    args.extend(&names);
    let inspected = match exec.run(&Cmd::new("docker", &args), None, DOCKER_TIMEOUT) {
        Ok(out) if out.success => out.stdout,
        _ => {
            notes.push("docker inspect falhou".into());
            return None;
        }
    };
    let mut list = candidates_from_inspect(&inspected, root);
    list.sort_by_key(|c| (!c.matched, c.worker, c.name.clone()));
    Some(list)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspect {
    name: String,
    #[serde(default)]
    mounts: Vec<Mount>,
    #[serde(default)]
    config: InspectConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mount {
    #[serde(default)]
    source: String,
    #[serde(default)]
    destination: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct InspectConfig {
    #[serde(default)]
    cmd: Option<Vec<String>>,
    #[serde(default)]
    entrypoint: Option<Vec<String>>,
    #[serde(default)]
    working_dir: String,
}

pub fn candidates_from_inspect(json: &str, root: &Path) -> Vec<Candidate> {
    let Ok(list) = serde_json::from_str::<Vec<Inspect>>(json) else {
        return Vec::new();
    };
    let root = normalize(&root.display().to_string());
    list.into_iter()
        .map(|c| {
            let command = c
                .config
                .entrypoint
                .unwrap_or_default()
                .into_iter()
                .chain(c.config.cmd.unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ");
            // O mount mais específico que contém a raiz do projeto.
            let mount = c
                .mounts
                .iter()
                .filter_map(|m| {
                    let src = normalize(&m.source);
                    let rest = root.strip_prefix(&src)?;
                    (rest.is_empty() || rest.starts_with('/')).then_some((src.len(), m, rest))
                })
                .max_by_key(|(len, ..)| *len);
            let (matched, workdir) = match mount {
                Some((_, m, rest)) => (
                    true,
                    format!("{}{}", m.destination.trim_end_matches('/'), rest),
                ),
                None if !c.config.working_dir.is_empty() && c.config.working_dir != "/" => {
                    (false, c.config.working_dir.clone())
                }
                None => (false, DEFAULT_WORKDIR.to_string()),
            };
            Candidate {
                name: c.name.trim_start_matches('/').to_string(),
                workdir,
                matched,
                worker: command.contains("queue:work") || command.contains("horizon"),
                command,
            }
        })
        .collect()
}

/// Caminhos comparáveis entre host e Docker: `/`, sem barra final; no Windows,
/// `C:\x` e `/run/desktop/mnt/host/c/x` viram `c:/x`.
fn normalize(path: &str) -> String {
    let mut p = path.replace('\\', "/");
    if let Some(rest) = p.strip_prefix("/run/desktop/mnt/host/") {
        p = format!("/{rest}");
    }
    let bytes = p.as_bytes();
    if bytes.len() >= 2
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && (bytes.len() == 2 || bytes[2] == b'/')
        && cfg!(windows)
    {
        p = format!("{}:{}", &p[1..2], &p[2..]);
    }
    if cfg!(windows) {
        p = p.to_lowercase();
    }
    let trimmed = p.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.to_string()
    }
}

fn has_php(exec: &dyn Exec, container: &str) -> bool {
    let cmd = Cmd::new("docker", &["exec", container, "sh", "-c", "command -v php"]);
    exec.run(&cmd, None, DOCKER_TIMEOUT)
        .is_ok_and(|o| o.success && !o.stdout.trim().is_empty())
}

fn first_line(s: &str) -> &str {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::exec::Output;
    use std::io;
    use std::sync::Mutex;

    const INSPECT: &str = r#"[
      {"Name":"/loja-queue-1","Mounts":[{"Source":"/home/ana/loja","Destination":"/var/www/html"}],
       "Config":{"Cmd":["php","artisan","queue:work"],"Entrypoint":null,"WorkingDir":"/var/www/html"}},
      {"Name":"/loja-app-1","Mounts":[{"Source":"/home/ana/loja","Destination":"/var/www/html/"},
                                       {"Source":"/home/ana/loja/docker/x.ini","Destination":"/etc/x.ini"}],
       "Config":{"Cmd":["php-fpm"],"WorkingDir":"/var/www/html"}},
      {"Name":"/mono","Mounts":[{"Source":"/home/ana","Destination":"/src"}],
       "Config":{"Cmd":["sh"],"WorkingDir":"/"}},
      {"Name":"/redis","Mounts":[],"Config":{"Cmd":["redis-server"],"WorkingDir":"/data"}}
    ]"#;

    #[test]
    fn candidates_match_mounts() {
        let list = candidates_from_inspect(INSPECT, Path::new("/home/ana/loja"));
        let by = |n: &str| list.iter().find(|c| c.name == n).unwrap().clone();
        assert!(by("loja-queue-1").matched && by("loja-queue-1").worker);
        assert_eq!(by("loja-app-1").workdir, "/var/www/html");
        assert!(!by("loja-app-1").worker);
        // Mount de uma pasta acima do projeto: o workdir desce até ele.
        assert_eq!(by("mono").workdir, "/src/loja");
        assert!(!by("redis").matched);
        assert_eq!(by("redis").workdir, "/data");
    }

    /// Exec falso: responde por prefixo do comando.
    struct Fake {
        php: bool,
        vendor: bool,
        docker: bool,
        inspect: &'static str,
        probe_ok_in: Vec<&'static str>,
        calls: Mutex<Vec<String>>,
    }

    impl Exec for Fake {
        fn run(&self, cmd: &Cmd, _stdin: Option<&str>, _t: Duration) -> io::Result<Output> {
            let line = format!("{} {}", cmd.program, cmd.args.join(" "));
            self.calls.lock().unwrap().push(line.clone());
            let ok = |stdout: String| {
                Ok(Output {
                    success: true,
                    stdout,
                    stderr: String::new(),
                })
            };
            if line.starts_with("docker ps") {
                let v: Vec<serde_json::Value> = serde_json::from_str(self.inspect).unwrap();
                let names: Vec<String> = v
                    .iter()
                    .map(|c| {
                        c["Name"]
                            .as_str()
                            .unwrap()
                            .trim_start_matches('/')
                            .to_string()
                    })
                    .collect();
                return ok(names.join("\n"));
            }
            if line.starts_with("docker inspect") {
                return ok(self.inspect.to_string());
            }
            if line.contains("command -v php") && !line.contains("mono") {
                return ok("/usr/local/bin/php\n".into());
            }
            // Probe (php -- probe), no host ou via docker exec.
            let probe = r#"__LMON__{"ok":true,"data":{"laravel":"13.1.0","php":"8.4.1","connection":"redis","driver":"redis","queue":"default","work_json":false,"horizon":false}}"#;
            if self.probe_ok_in.iter().any(|w| line.contains(w)) {
                return ok(probe.into());
            }
            Ok(Output {
                success: false,
                stdout: String::new(),
                stderr: "Could not open input file".into(),
            })
        }
        fn which(&self, program: &str) -> Option<PathBuf> {
            match program {
                "php" if self.php => Some("/usr/bin/php".into()),
                "docker" if self.docker => Some("/usr/bin/docker".into()),
                _ => None,
            }
        }
        fn file_exists(&self, _path: &Path) -> bool {
            self.vendor
        }
    }

    fn fake(php: bool, vendor: bool, docker: bool, probe_ok_in: Vec<&'static str>) -> Fake {
        Fake {
            php,
            vendor,
            docker,
            inspect: INSPECT,
            probe_ok_in,
            calls: Mutex::new(Vec::new()),
        }
    }

    const ROOT: &str = "/home/ana/loja";

    fn run(f: &Fake, config: &Config) -> Detection {
        detect(f, Path::new(ROOT), &Overrides::default(), config)
    }

    #[test]
    fn host_php_wins() {
        let f = fake(true, true, true, vec!["/usr/bin/php"]);
        match run(&f, &Config::default()) {
            Detection::Ready { runtime, probe, .. } => {
                assert!(matches!(runtime, Runtime::Host { .. }));
                assert_eq!(probe.driver.as_deref(), Some("redis"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn php_without_vendor_falls_back_to_docker_choice() {
        let f = fake(true, false, true, vec!["loja-app-1"]);
        match run(&f, &Config::default()) {
            Detection::Choose { candidates, notes } => {
                let names: Vec<_> = candidates.iter().map(|c| c.name.as_str()).collect();
                // Workers por último; `mono` monta o projeto mas não tem php.
                assert_eq!(names, ["loja-app-1", "loja-queue-1"]);
                assert!(notes[0].contains("vendor/autoload.php"), "{notes:?}");
                assert!(notes.contains(&"mono não tem php".to_string()), "{notes:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn saved_container_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::load(Some(dir.path().join("p.json")));
        cfg.set_container(
            Path::new(ROOT),
            SavedContainer {
                container: "loja-app-1".into(),
                workdir: "/var/www/html".into(),
            },
        )
        .unwrap();
        let f = fake(false, false, true, vec!["loja-app-1"]);
        match run(&f, &cfg) {
            Detection::Ready {
                runtime, workers, ..
            } => {
                assert_eq!(runtime.label(), "docker: loja-app-1 (/var/www/html)");
                assert_eq!(workers.len(), 1);
                assert_eq!(workers[0].name, "loja-queue-1");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nothing_available() {
        let f = fake(false, false, false, vec![]);
        match run(&f, &Config::default()) {
            Detection::Unavailable { notes } => {
                assert_eq!(
                    notes,
                    [
                        "PHP não encontrado no PATH",
                        "Docker não encontrado no PATH"
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn container_flag_and_php_cmd() {
        let f = fake(false, false, true, vec!["loja-queue-1"]);
        let ov = Overrides {
            container: Some("loja-queue-1".into()),
            ..Overrides::default()
        };
        let d = detect(&f, Path::new(ROOT), &ov, &Config::default());
        let Detection::Ready { runtime, .. } = d else {
            panic!("{d:?}")
        };
        let cmd = runtime.php_cmd(&["artisan", "queue:work"], &[("LOG_CHANNEL", "stderr")]);
        assert_eq!(cmd.program, "docker");
        assert_eq!(
            cmd.args.join(" "),
            "exec -i -e LOG_CHANNEL=stderr -w /var/www/html loja-queue-1 php artisan queue:work"
        );
    }
}
