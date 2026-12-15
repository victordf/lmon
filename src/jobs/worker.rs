//! Processos de longa duração: o worker do lmon (`queue:work`) e o `docker logs -f`
//! dos workers que já rodam no projeto. Cada linha lida vira um [`JobsEvent::Line`].

use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::jobs::JobsEvent;
use crate::jobs::exec::Cmd;
use crate::jobs::runtime::Runtime;

pub const LMON_ORIGIN: &str = "worker do lmon";
const PID_MARKER: &str = "__LMON_PID__";
const STOP_WAIT: Duration = Duration::from_secs(15);

/// `queue:work` iniciado pelo lmon, com os logs do Laravel no stderr.
pub struct ManagedWorker {
    child: Child,
    runtime: Runtime,
    /// PID do php dentro do container (no host é o próprio `child`).
    pid: Arc<Mutex<Option<String>>>,
}

impl ManagedWorker {
    pub fn start(
        rt: &Runtime,
        queues: &[String],
        json: bool,
        tx: Sender<JobsEvent>,
    ) -> io::Result<Self> {
        let mut work = vec!["artisan", "queue:work", "--sleep=1"];
        let queue_arg = format!("--queue={}", queues.join(","));
        if !queues.is_empty() {
            work.push(&queue_arg);
        }
        if json {
            work.push("--json");
        }
        let env = [
            ("LOG_CHANNEL", "stderr"),
            ("LOG_LEVEL", "debug"),
            crate::jobs::bridge::NO_XDEBUG,
        ];
        let cmd = match rt {
            Runtime::Host { .. } => rt.php_cmd(&work, &env),
            // `sh -c 'echo PID; exec php …'`: o PID permite parar o php dentro do
            // container (matar o `docker exec` não mata o processo lá dentro).
            Runtime::Docker { container, workdir } => {
                let mut args = vec!["exec".to_string()];
                for (k, v) in env {
                    args.extend(["-e".into(), format!("{k}={v}")]);
                }
                args.extend(["-w".into(), workdir.clone(), container.clone()]);
                args.extend([
                    "sh".into(),
                    "-c".into(),
                    format!("echo {PID_MARKER}$$; exec php {}", work.join(" ")),
                ]);
                Cmd {
                    program: "docker".into(),
                    args,
                    ..Cmd::default()
                }
            }
        };
        let mut child = cmd
            .to_command()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let pid = Arc::new(Mutex::new(match rt {
            Runtime::Host { .. } => Some(child.id().to_string()),
            Runtime::Docker { .. } => None,
        }));

        let out = child.stdout.take();
        let err = child.stderr.take();
        let pid_slot = pid.clone();
        let tx_out = tx.clone();
        thread::spawn(move || {
            forward(out, LMON_ORIGIN, &tx_out, Some(&pid_slot));
            let _ = tx_out.send(JobsEvent::WorkerExited);
        });
        thread::spawn(move || forward(err, LMON_ORIGIN, &tx, None));

        Ok(Self {
            child,
            runtime: rt.clone(),
            pid,
        })
    }

    /// SIGTERM (o worker termina o job atual e sai); depois de 15 s, mata.
    pub fn stop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        let pid = self.pid.lock().ok().and_then(|p| p.clone());
        if let Some(pid) = &pid
            && self.signal(pid, "TERM")
        {
            let deadline = Instant::now() + STOP_WAIT;
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
            // Não saiu a tempo: mata o php também dentro do container.
            self.signal(pid, "KILL");
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Envia um sinal ao php. No Docker usa o `kill` embutido do `sh`: imagens
    /// enxutas (php:*-cli) não têm o binário `kill`.
    fn signal(&self, pid: &str, sig: &str) -> bool {
        let cmd = match &self.runtime {
            Runtime::Docker { container, .. } => Cmd::new(
                "docker",
                &["exec", container, "sh", "-c", &format!("kill -{sig} {pid}")],
            ),
            Runtime::Host { .. } if cfg!(unix) => Cmd::new("kill", &[&format!("-{sig}"), pid]),
            Runtime::Host { .. } => return false,
        };
        cmd.to_command()
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

impl Drop for ManagedWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `docker logs -f` de um container que já roda `queue:work`.
pub struct Observer {
    child: Child,
}

impl Observer {
    pub fn start(container: &str, tx: Sender<JobsEvent>) -> io::Result<Self> {
        let mut child = Cmd::new("docker", &["logs", "-f", "--since", "10m", container])
            .to_command()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let origin = format!("container {container}");
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let (o2, tx2) = (origin.clone(), tx.clone());
        thread::spawn(move || forward(out, &origin, &tx, None));
        thread::spawn(move || forward(err, &o2, &tx2, None));
        Ok(Self { child })
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn forward<R: Read>(
    pipe: Option<R>,
    origin: &str,
    tx: &Sender<JobsEvent>,
    pid_slot: Option<&Arc<Mutex<Option<String>>>>,
) {
    let Some(pipe) = pipe else { return };
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches(['\n', '\r'])
            .to_string();
        if let Some(slot) = pid_slot
            && let Some(pid) = line.strip_prefix(PID_MARKER)
        {
            if let Ok(mut p) = slot.lock() {
                *p = Some(pid.trim().to_string());
            }
            continue;
        }
        let event = JobsEvent::Line {
            origin: origin.to_string(),
            line,
        };
        if tx.send(event).is_err() {
            break;
        }
    }
}
