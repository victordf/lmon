//! Execução de comandos externos (php, docker) com timeout.
//!
//! A detecção e o bridge usam o trait [`Exec`], para que os testes possam simular
//! "sem PHP", "Docker com dois containers" etc. sem rodar nada de verdade.

use std::env;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Um comando a executar: programa, argumentos, pasta e variáveis de ambiente.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

impl Cmd {
    pub fn new(program: impl Into<String>, args: &[&str]) -> Self {
        Self {
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            ..Self::default()
        }
    }

    pub fn to_command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.args);
        if let Some(dir) = &self.cwd {
            c.current_dir(dir);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c
    }
}

pub trait Exec: Send + Sync {
    /// Roda o comando até o fim (ou até o timeout), com `stdin` opcional.
    fn run(&self, cmd: &Cmd, stdin: Option<&str>, timeout: Duration) -> io::Result<Output>;
    /// Procura um programa no `PATH`.
    fn which(&self, program: &str) -> Option<PathBuf>;
    /// O arquivo existe na máquina local?
    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }
}

pub struct SystemExec;

impl Exec for SystemExec {
    fn run(&self, cmd: &Cmd, stdin: Option<&str>, timeout: Duration) -> io::Result<Output> {
        let mut child = cmd
            .to_command()
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        // stdin, stdout e stderr em threads: um pipe cheio não pode travar o outro.
        let input = stdin.map(str::to_owned);
        let mut child_in = child.stdin.take();
        let writer = thread::spawn(move || {
            if let (Some(pipe), Some(text)) = (child_in.as_mut(), input) {
                let _ = pipe.write_all(text.as_bytes());
            }
            // Fecha o stdin (o php só executa o script no EOF).
            drop(child_in);
        });
        let out = read_in_thread(child.stdout.take());
        let err = read_in_thread(child.stderr.take());

        let deadline = Instant::now() + timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{} não respondeu em {}s", cmd.program, timeout.as_secs()),
                ));
            }
            thread::sleep(Duration::from_millis(20));
        };
        let _ = writer.join();
        Ok(Output {
            success: status.success(),
            stdout: out.join().unwrap_or_default(),
            stderr: err.join().unwrap_or_default(),
        })
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        which(program)
    }
}

fn read_in_thread<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Busca simples no `PATH` (no Windows, também com as extensões executáveis).
pub fn which(program: &str) -> Option<PathBuf> {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let exts: Vec<String> = if cfg!(windows) {
        let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.BAT;.CMD".into());
        std::iter::once(String::new())
            .chain(pathext.split(';').map(str::to_lowercase))
            .collect()
    } else {
        vec![String::new()]
    };
    env::split_paths(&env::var_os("PATH")?).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{program}{ext}")))
            .find(|p| p.is_file())
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn runs_with_stdin_and_timeout() {
        let out = SystemExec
            .run(
                &Cmd::new("sh", &["-c", "cat; echo erro >&2"]),
                Some("olá\n"),
                Duration::from_secs(5),
            )
            .unwrap();
        assert!(out.success);
        assert_eq!(out.stdout, "olá\n");
        assert_eq!(out.stderr, "erro\n");

        let err = SystemExec
            .run(&Cmd::new("sleep", &["5"]), None, Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn finds_programs_in_path() {
        assert!(which("sh").is_some());
        assert!(which("programa-que-nao-existe-lmon").is_none());
    }
}
