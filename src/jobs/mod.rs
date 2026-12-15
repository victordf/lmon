//! Monitor de jobs do Laravel: estado da tela e a thread que conversa com o PHP.
//!
//! A TUI nunca chama o PHP direto (bootar o Laravel leva centenas de ms, o `docker exec`
//! mais ainda). Ela manda [`JobsCmd`] para uma thread de serviço e recebe [`JobsEvent`],
//! lidos a cada volta do laço em [`JobsState::poll`].

pub mod bridge;
pub mod config;
pub mod exec;
pub mod runtime;
pub mod worker;
pub mod workerlog;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::parser::LogEntry;
use bridge::{FailedJob, JobState, Probe, QueuedJob, Snapshot};
use config::Config;
use exec::{Exec, SystemExec};
use runtime::{Candidate, Detection, Overrides, Runtime};
use worker::{LMON_ORIGIN, ManagedWorker, Observer};
use workerlog::{Execution, Tracker};

pub const REFRESH_EVERY: Duration = Duration::from_secs(3);
const SNAPSHOT_LIMIT: usize = 200;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(20);
/// Atraso antes de associar uma entrada do `laravel.log` a uma execução.
const ATTACH_DELAY: Duration = Duration::from_secs(1);

/// Opções vindas da linha de comando.
#[derive(Debug, Clone, Default)]
pub struct JobsOptions {
    pub overrides: Overrides,
    /// Filas do worker do lmon e filas extras para o snapshot do redis.
    pub queues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobAction {
    Retry(String),
    Forget(String),
}

#[derive(Debug)]
pub enum JobsCmd {
    /// Detecta o runtime; `ignore_saved` força uma nova escolha de container.
    Detect {
        ignore_saved: bool,
    },
    Choose(Candidate),
    Refresh,
    Action(JobAction),
    ToggleWorker,
    Shutdown,
}

#[derive(Debug)]
pub enum JobsEvent {
    Detected(Detection),
    Snapshot(Result<Snapshot, String>),
    Action(Result<String, String>),
    Worker { running: bool, message: String },
    WorkerExited,
    Line { origin: String, line: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Serviço não iniciado (a tela ainda não foi aberta, ou testes).
    Off,
    NoProject,
    Detecting,
    Choose {
        candidates: Vec<Candidate>,
        notes: Vec<String>,
        selected: usize,
    },
    Unavailable {
        notes: Vec<String>,
    },
    Ready {
        runtime: Runtime,
        probe: Probe,
        notes: Vec<String>,
        /// Containers de worker observados via `docker logs`.
        observed: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Category {
    Running,
    Pending,
    Failed,
    Executions,
}

impl Category {
    pub const ALL: [Category; 4] = [
        Category::Running,
        Category::Pending,
        Category::Failed,
        Category::Executions,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Category::Running => "Em execução",
            Category::Pending => "Pendentes",
            Category::Failed => "Falhas",
            Category::Executions => "Execuções",
        }
    }

    fn index(self) -> usize {
        Category::ALL.iter().position(|&c| c == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JobsFocus {
    Categories,
    List,
}

/// Um item da lista da categoria atual.
#[derive(Debug, Clone, Copy)]
pub enum Item<'a> {
    Queued(&'a QueuedJob),
    Failed(&'a FailedJob),
    Exec(&'a Execution),
}

impl Item<'_> {
    pub fn name(&self) -> &str {
        match self {
            Item::Queued(j) => &j.name,
            Item::Failed(f) => &f.name,
            Item::Exec(e) => &e.job,
        }
    }
}

struct Service {
    tx: Sender<JobsCmd>,
    rx: Receiver<JobsEvent>,
    done: Receiver<()>,
}

pub struct JobsState {
    pub phase: Phase,
    pub snapshot: Option<Snapshot>,
    /// Erro da última atualização (o snapshot anterior continua na tela).
    pub error: Option<String>,
    pub updated: Option<Instant>,
    pub tracker: Tracker,
    pub worker_running: bool,
    /// Uma atualização ou ação está em andamento.
    pub busy: bool,
    pub category: Category,
    pub focus: JobsFocus,
    selected: [usize; 4],
    pub filter: Option<Regex>,
    /// Mensagens para a barra de status (resultado de ações, worker).
    pub messages: Vec<String>,
    /// Última ação confirmada pelo usuário.
    pub last_action: Option<JobAction>,
    pending_logs: Vec<(Instant, LogEntry)>,
    /// Áreas do último desenho, para o mouse.
    pub categories_area: ratatui::layout::Rect,
    pub list_area: ratatui::layout::Rect,
    pub list_offset: usize,
    pub page: usize,
    root: Option<PathBuf>,
    opts: Option<JobsOptions>,
    service: Option<Service>,
    last_refresh: Option<Instant>,
}

impl JobsState {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            phase: Phase::Off,
            snapshot: None,
            error: None,
            updated: None,
            tracker: Tracker::default(),
            worker_running: false,
            busy: false,
            category: Category::Running,
            focus: JobsFocus::List,
            selected: [0; 4],
            filter: None,
            messages: Vec::new(),
            last_action: None,
            pending_logs: Vec::new(),
            categories_area: Default::default(),
            list_area: Default::default(),
            list_offset: 0,
            page: 10,
            root,
            opts: None,
            service: None,
            last_refresh: None,
        }
    }

    /// Habilita o serviço (sem isso a tela não executa nada; útil nos testes).
    pub fn configure(&mut self, opts: JobsOptions) {
        self.opts = Some(opts);
    }

    /// Chamado ao abrir a tela: inicia o serviço na primeira vez e atualiza.
    pub fn open(&mut self) {
        if self.phase == Phase::Off {
            let Some(root) = self.root.clone() else {
                self.phase = Phase::NoProject;
                return;
            };
            let Some(opts) = self.opts.clone() else {
                return;
            };
            self.service = Some(spawn_service(root, opts, Arc::new(SystemExec)));
            self.phase = Phase::Detecting;
            self.send(JobsCmd::Detect {
                ignore_saved: false,
            });
        } else if matches!(self.phase, Phase::Ready { .. }) {
            self.refresh();
        }
    }

    pub fn refresh(&mut self) {
        if matches!(self.phase, Phase::Ready { .. }) && !self.busy {
            self.last_refresh = Some(Instant::now());
            self.busy = self.send(JobsCmd::Refresh);
        }
    }

    /// Lê os eventos do serviço; com a tela aberta, atualiza a cada 3 s.
    pub fn poll(&mut self, on_screen: bool) -> bool {
        let mut changed = false;
        let events: Vec<JobsEvent> = match &self.service {
            Some(s) => s.rx.try_iter().collect(),
            None => Vec::new(),
        };
        for ev in events {
            changed |= self.handle_event(ev);
        }
        changed |= self.tracker.tick();
        changed |= self.attach_pending_logs();
        if on_screen
            && self
                .last_refresh
                .is_none_or(|t| t.elapsed() >= REFRESH_EVERY)
        {
            self.refresh();
        }
        changed
    }

    pub fn handle_event(&mut self, ev: JobsEvent) -> bool {
        match ev {
            JobsEvent::Detected(d) => {
                self.phase = match d {
                    Detection::Ready {
                        runtime,
                        probe,
                        workers,
                        notes,
                    } => Phase::Ready {
                        runtime,
                        probe,
                        notes,
                        observed: workers.into_iter().map(|w| w.name).collect(),
                    },
                    Detection::Choose { candidates, notes } => Phase::Choose {
                        candidates,
                        notes,
                        selected: 0,
                    },
                    Detection::Unavailable { notes } => Phase::Unavailable { notes },
                };
                self.busy = false;
                self.last_refresh = None;
            }
            JobsEvent::Snapshot(result) => {
                self.busy = false;
                match result {
                    Ok(s) => {
                        self.snapshot = Some(s);
                        self.error = None;
                        self.updated = Some(Instant::now());
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            JobsEvent::Action(result) => self.messages.push(match result {
                Ok(m) => m,
                Err(e) => format!("erro: {e}"),
            }),
            JobsEvent::Worker { running, message } => {
                self.worker_running = running;
                self.messages.push(message);
            }
            JobsEvent::WorkerExited => {
                if self.worker_running {
                    self.messages.push("o worker do lmon terminou".into());
                }
                self.worker_running = false;
            }
            JobsEvent::Line { origin, line } => return self.tracker.line(&origin, &line),
        }
        true
    }

    /// Entradas novas do `laravel.log` → execução que rodava naquele horário.
    /// Esperam [`ATTACH_DELAY`] antes de serem associadas: a linha RUNNING do
    /// `docker logs` pode chegar depois do log do próprio job.
    pub fn log_entries(&mut self, entries: &[LogEntry]) -> bool {
        if self.tracker.executions.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.pending_logs
            .extend(entries.iter().map(|e| (now, e.clone())));
        false
    }

    fn attach_pending_logs(&mut self) -> bool {
        let ready = self
            .pending_logs
            .iter()
            .take_while(|(t, _)| t.elapsed() >= ATTACH_DELAY)
            .count();
        let mut changed = false;
        for (_, e) in self.pending_logs.drain(..ready).collect::<Vec<_>>() {
            changed |= self.tracker.attach_by_time(&e);
        }
        changed
    }

    /// Envia ao serviço; false se ele não está rodando.
    pub fn send(&self, cmd: JobsCmd) -> bool {
        self.service
            .as_ref()
            .is_some_and(|s| s.tx.send(cmd).is_ok())
    }

    pub fn choose(&mut self) {
        if let Phase::Choose {
            candidates,
            selected,
            ..
        } = &self.phase
            && let Some(c) = candidates.get(*selected).cloned()
        {
            self.phase = Phase::Detecting;
            self.send(JobsCmd::Choose(c));
        }
    }

    pub fn pick_again(&mut self) {
        if self.service.is_some() {
            self.phase = Phase::Detecting;
            self.snapshot = None;
            self.send(JobsCmd::Detect { ignore_saved: true });
        }
    }

    pub fn toggle_worker(&mut self) {
        if matches!(self.phase, Phase::Ready { .. }) {
            self.send(JobsCmd::ToggleWorker);
        }
    }

    pub fn act(&mut self, action: JobAction) {
        self.last_action = Some(action.clone());
        self.busy = self.send(JobsCmd::Action(action));
    }

    // ── lista ────────────────────────────────────────────────────────────

    pub fn count(&self, c: Category) -> usize {
        match c {
            Category::Running | Category::Pending => self
                .snapshot
                .as_ref()
                .map_or(0, |s| s.jobs.iter().filter(|j| in_category(j, c)).count()),
            Category::Failed => self.snapshot.as_ref().map_or(0, |s| s.failed_total),
            Category::Executions => self.tracker.executions.len(),
        }
    }

    /// Itens da categoria atual que passam no filtro. Execuções: mais novas primeiro.
    pub fn items(&self) -> Vec<Item<'_>> {
        let keep = |name: &str| self.filter.as_ref().is_none_or(|re| re.is_match(name));
        let snap = self.snapshot.as_ref();
        let items: Vec<Item> = match self.category {
            Category::Running | Category::Pending => snap
                .into_iter()
                .flat_map(|s| &s.jobs)
                .filter(|j| in_category(j, self.category))
                .map(Item::Queued)
                .collect(),
            Category::Failed => snap
                .into_iter()
                .flat_map(|s| &s.failed)
                .map(Item::Failed)
                .collect(),
            Category::Executions => self
                .tracker
                .executions
                .iter()
                .rev()
                .map(Item::Exec)
                .collect(),
        };
        items.into_iter().filter(|i| keep(i.name())).collect()
    }

    pub fn selected(&self) -> usize {
        let n = self.items().len();
        self.selected[self.category.index()].min(n.saturating_sub(1))
    }

    pub fn selected_item(&self) -> Option<Item<'_>> {
        let i = self.selected();
        self.items().into_iter().nth(i)
    }

    pub fn select(&mut self, i: usize) {
        let n = self.items().len();
        self.selected[self.category.index()] = i.min(n.saturating_sub(1));
    }

    pub fn move_by(&mut self, delta: isize) {
        let cur = self.selected() as isize;
        self.select((cur + delta).max(0) as usize);
    }

    pub fn set_category(&mut self, c: Category) {
        self.category = c;
        self.list_offset = 0;
    }

    pub fn move_category(&mut self, delta: isize) {
        let i = (self.category.index() as isize + delta).clamp(0, 3) as usize;
        self.set_category(Category::ALL[i]);
    }

    /// Para os testes: injeta um runtime pronto sem serviço.
    #[cfg(test)]
    pub fn set_ready_for_test(&mut self, snapshot: Snapshot) {
        self.phase = Phase::Ready {
            runtime: Runtime::Docker {
                container: "loja-app-1".into(),
                workdir: "/var/www/html".into(),
            },
            probe: Probe {
                laravel: "13.0.0".into(),
                driver: Some("database".into()),
                ..Probe::default()
            },
            notes: Vec::new(),
            observed: Vec::new(),
        };
        self.snapshot = Some(snapshot);
        self.updated = Some(Instant::now());
        self.last_refresh = Some(Instant::now());
    }

    /// Para o worker do lmon e os observadores antes de sair.
    pub fn shutdown(&mut self) {
        if let Some(s) = self.service.take() {
            let _ = s.tx.send(JobsCmd::Shutdown);
            let _ = s.done.recv_timeout(SHUTDOWN_WAIT);
        }
    }
}

impl Drop for JobsState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn in_category(j: &QueuedJob, c: Category) -> bool {
    match c {
        Category::Running => j.state == JobState::Running,
        Category::Pending => j.state != JobState::Running,
        _ => false,
    }
}

// ── thread de serviço ────────────────────────────────────────────────────

fn spawn_service(root: PathBuf, opts: JobsOptions, exec: Arc<dyn Exec>) -> Service {
    let (cmd_tx, cmd_rx) = mpsc::channel::<JobsCmd>();
    let (ev_tx, ev_rx) = mpsc::channel::<JobsEvent>();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        let mut svc = ServiceLoop {
            root,
            opts,
            exec,
            tx: ev_tx,
            config: Config::load_default(),
            runtime: None,
            probe: None,
            candidates_workers: Vec::new(),
            worker: None,
            observers: Vec::new(),
        };
        loop {
            match cmd_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(JobsCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(cmd) => svc.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // Drop para o worker (SIGTERM) e os `docker logs`.
        svc.worker.take();
        svc.observers.clear();
        let _ = done_tx.send(());
    });
    Service {
        tx: cmd_tx,
        rx: ev_rx,
        done: done_rx,
    }
}

struct ServiceLoop {
    root: PathBuf,
    opts: JobsOptions,
    exec: Arc<dyn Exec>,
    tx: Sender<JobsEvent>,
    config: Config,
    runtime: Option<Runtime>,
    probe: Option<Probe>,
    /// Workers encontrados na última detecção que pediu escolha.
    candidates_workers: Vec<Candidate>,
    worker: Option<ManagedWorker>,
    observers: Vec<Observer>,
}

impl ServiceLoop {
    fn handle(&mut self, cmd: JobsCmd) {
        let exec = self.exec.clone();
        match cmd {
            JobsCmd::Detect { ignore_saved } => {
                let empty = Config::default();
                let config = if ignore_saved { &empty } else { &self.config };
                let d = runtime::detect(exec.as_ref(), &self.root, &self.opts.overrides, config);
                if let Detection::Choose { candidates, .. } = &d {
                    self.candidates_workers = candidates
                        .iter()
                        .filter(|c| c.matched && c.worker)
                        .cloned()
                        .collect();
                }
                self.ready(d);
            }
            JobsCmd::Choose(c) => {
                let d = runtime::choose(exec.as_ref(), &c, self.candidates_workers.clone());
                self.ready(d);
            }
            JobsCmd::Refresh => self.snapshot(),
            JobsCmd::Action(action) => {
                let Some(rt) = &self.runtime else { return };
                let result = match &action {
                    JobAction::Retry(id) => bridge::retry(exec.as_ref(), rt, id)
                        .map(|m| non_empty(m.message, &format!("job {id} reenfileirado"))),
                    JobAction::Forget(id) => bridge::forget(exec.as_ref(), rt, id)
                        .map(|m| non_empty(m.message, &format!("falha {id} apagada"))),
                };
                let _ = self.tx.send(JobsEvent::Action(result));
                self.snapshot();
            }
            JobsCmd::ToggleWorker => self.toggle_worker(),
            JobsCmd::Shutdown => {}
        }
    }

    /// Guarda o runtime, salva a escolha do container e liga os observadores.
    fn ready(&mut self, d: Detection) {
        if let Detection::Ready {
            runtime,
            workers,
            probe,
            ..
        } = &d
        {
            if self.opts.overrides.container.is_none()
                && let Some(saved) = runtime::saved(runtime)
            {
                let _ = self.config.set_container(&self.root, saved);
            }
            self.runtime = Some(runtime.clone());
            self.probe = Some(probe.clone());
            self.observers.clear();
            for w in workers {
                if let Ok(o) = Observer::start(&w.name, self.tx.clone()) {
                    self.observers.push(o);
                }
            }
        }
        let _ = self.tx.send(JobsEvent::Detected(d));
    }

    fn snapshot(&mut self) {
        let Some(rt) = &self.runtime else { return };
        let s = bridge::snapshot(self.exec.as_ref(), rt, SNAPSHOT_LIMIT, &self.opts.queues);
        let _ = self.tx.send(JobsEvent::Snapshot(s));
    }

    fn toggle_worker(&mut self) {
        if let Some(mut w) = self.worker.take() {
            w.stop();
            let _ = self.tx.send(JobsEvent::Worker {
                running: false,
                message: "worker do lmon parado".into(),
            });
            return;
        }
        let Some(rt) = &self.runtime else { return };
        let json = self.probe.as_ref().is_some_and(|p| p.work_json);
        let event = match ManagedWorker::start(rt, &self.opts.queues, json, self.tx.clone()) {
            Ok(w) => {
                self.worker = Some(w);
                JobsEvent::Worker {
                    running: true,
                    message: format!("{LMON_ORIGIN} iniciado"),
                }
            }
            Err(e) => JobsEvent::Worker {
                running: false,
                message: format!("não foi possível iniciar o worker: {e}"),
            },
        };
        let _ = self.tx.send(event);
    }
}

fn non_empty(text: String, fallback: &str) -> String {
    let line = text
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.is_empty() {
        fallback.to_string()
    } else {
        line.to_string()
    }
}
