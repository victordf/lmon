//! Um arquivo de log monitorado pela TUI.
//!
//! Enquanto não é aberto (`loaded = false`) ele só conta as entradas novas e os erros,
//! sem guardá-las. Ao ser selecionado pela primeira vez, carrega as últimas entradas
//! do disco e passa a guardar as novas (até `max_entries`).

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

use crate::filter::Filter;
use crate::follower::{Follower, Notice};
use crate::grouper::Grouper;
use crate::parser::{Level, LogEntry};
use crate::plain::FLUSH_AFTER;
use crate::tail;
use crate::tui::viewer::ViewState;
use crate::workspace::file_name;

pub struct LogSource {
    pub path: PathBuf,
    pub name: String,
    follower: Follower,
    grouper: Grouper,
    last_data: Instant,
    /// Entradas carregadas; `dropped` conta quantas já saíram pelo início
    /// (o número de sequência de `entries[i]` é `dropped + i`).
    pub entries: VecDeque<LogEntry>,
    pub dropped: u64,
    pub loaded: bool,
    /// É o arquivo aberto no visualizador (não acumula "não lidos").
    pub active: bool,
    pub unseen: usize,
    pub unseen_errors: usize,
    pub missing: bool,
    pub view: ViewState,
    max_entries: usize,
}

#[derive(Debug, Default, PartialEq)]
pub struct PollOutcome {
    pub changed: bool,
    pub notice: Option<Notice>,
    /// Entradas que chegaram neste poll (a tela de Jobs as associa às execuções).
    pub entries: Vec<LogEntry>,
}

impl LogSource {
    /// Começa no fim do arquivo, sem carregar nada.
    pub fn new(path: PathBuf, max_entries: usize) -> io::Result<Self> {
        let (file, offset) = open_at_end(&path)?;
        Ok(Self {
            name: file_name(&path),
            missing: file.is_none(),
            follower: Follower::new(path.clone(), file, offset)?,
            path,
            grouper: Grouper::new(),
            last_data: Instant::now(),
            entries: VecDeque::new(),
            dropped: 0,
            loaded: false,
            active: false,
            unseen: 0,
            unseen_errors: 0,
            view: ViewState::default(),
            max_entries: max_entries.max(1),
        })
    }

    pub fn size(&self) -> u64 {
        self.follower.offset()
    }

    /// Carrega as últimas `max_entries` entradas do disco (só na primeira vez).
    pub fn load(&mut self) -> io::Result<()> {
        if self.loaded {
            return Ok(());
        }
        let (entries, follower) = match File::open(&self.path) {
            Ok(mut file) => {
                let (entries, end) =
                    tail::read_initial(&mut file, self.max_entries, &Filter::default())?;
                (entries, Follower::new(self.path.clone(), Some(file), end)?)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                (Vec::new(), Follower::new(self.path.clone(), None, 0)?)
            }
            Err(e) => return Err(e),
        };
        self.entries = entries.into();
        self.dropped = 0;
        self.follower = follower;
        self.grouper = Grouper::new();
        self.loaded = true;
        self.view = ViewState::default();
        Ok(())
    }

    pub fn mark_seen(&mut self) {
        self.unseen = 0;
        self.unseen_errors = 0;
    }

    /// Lê o que chegou no arquivo desde a última chamada.
    pub fn poll(&mut self) -> io::Result<PollOutcome> {
        let (lines, notice) = self.follower.poll()?;
        let mut new = Vec::new();

        match notice {
            Some(Notice::Missing) => self.missing = true,
            Some(Notice::Created | Notice::Rotated) => self.missing = false,
            _ => {}
        }
        if notice.is_some() {
            new.extend(self.grouper.flush());
        }
        if !lines.is_empty() {
            self.last_data = Instant::now();
        }
        for line in &lines {
            new.extend(self.grouper.push(line));
        }
        if self.grouper.has_pending() && self.last_data.elapsed() >= FLUSH_AFTER {
            new.extend(self.grouper.flush());
        }

        let changed = !lines.is_empty() || !new.is_empty() || notice.is_some();
        for e in &new {
            self.add(e.clone());
        }
        Ok(PollOutcome {
            changed,
            notice,
            entries: new,
        })
    }

    fn add(&mut self, e: LogEntry) {
        if !self.active {
            self.unseen += 1;
            if e.level >= Level::Error {
                self.unseen_errors += 1;
            }
        }
        if self.loaded {
            self.entries.push_back(e);
            if self.entries.len() > self.max_entries {
                self.entries.pop_front();
                self.dropped += 1;
            }
        }
    }

    pub fn entry(&self, seq: u64) -> Option<&LogEntry> {
        let idx = seq.checked_sub(self.dropped)?;
        self.entries.get(idx as usize)
    }

    /// Atualiza a lista de entradas visíveis do visualizador (filtro e entradas novas).
    pub fn sync_view(&mut self, filter: &Filter, filter_gen: u64) {
        self.view
            .sync(&self.entries, self.dropped, filter, filter_gen);
    }
}

fn open_at_end(path: &PathBuf) -> io::Result<(Option<File>, u64)> {
    match File::open(path) {
        Ok(f) => {
            let len = f.metadata()?.len();
            Ok((Some(f), len))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, 0)),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::thread::sleep;

    fn append(path: &PathBuf, text: &str) {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    fn line(level: &str, msg: &str) -> String {
        format!("[2026-12-11 10:00:00] local.{level}: {msg}\n")
    }

    /// Faz poll até a entrada pendente ser emitida (ela espera FLUSH_AFTER sem linhas novas).
    fn poll_settled(s: &mut LogSource) {
        s.poll().unwrap();
        sleep(FLUSH_AFTER + std::time::Duration::from_millis(20));
        s.poll().unwrap();
    }

    #[test]
    fn counts_unseen_without_loading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("worker.log");
        append(&path, &line("INFO", "antiga"));
        let mut s = LogSource::new(path.clone(), 100).unwrap();

        append(&path, &line("INFO", "a"));
        append(&path, &line("ERROR", "b"));
        append(&path, &line("CRITICAL", "c"));
        poll_settled(&mut s);
        assert_eq!((s.unseen, s.unseen_errors), (3, 2));
        assert!(
            s.entries.is_empty(),
            "não guarda entradas antes de carregar"
        );

        s.mark_seen();
        s.load().unwrap();
        let msgs: Vec<_> = s.entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(msgs, ["antiga", "a", "b", "c"]);
    }

    #[test]
    fn loaded_source_keeps_new_entries_up_to_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("laravel.log");
        for i in 0..5 {
            append(&path, &line("INFO", &format!("m{i}")));
        }
        let mut s = LogSource::new(path.clone(), 3).unwrap();
        s.active = true;
        s.load().unwrap();
        assert_eq!(s.entries.len(), 3);
        assert_eq!(s.entries[0].message, "m2");

        append(&path, &line("ERROR", "nova"));
        poll_settled(&mut s);
        assert_eq!(s.entries.len(), 3);
        assert_eq!(s.dropped, 1);
        assert_eq!(s.entry(3).unwrap().message, "nova");
        assert_eq!(s.entry(0), None);
        assert_eq!(s.unseen, 0, "arquivo ativo não acumula não lidos");
    }

    #[test]
    fn missing_file_waits_and_appears() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("novo.log");
        let mut s = LogSource::new(path.clone(), 10).unwrap();
        assert!(s.missing);
        s.load().unwrap();
        append(&path, &line("INFO", "oi"));
        let out = s.poll().unwrap();
        assert_eq!(out.notice, Some(Notice::Created));
        assert!(!s.missing);
    }
}
