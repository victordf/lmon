//! Modo simples: imprime as entradas formatadas e acompanha o arquivo como um `tail -f`.
//! Usado com `--plain`, `--no-follow` ou quando a saída não é um terminal.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::filter::Filter;
use crate::follower::Follower;
use crate::formatter::{self, Formatter, date_of, to_ansi};
use crate::grouper::Grouper;
use crate::parser::LogEntry;
use crate::{tail, workspace};

/// Intervalo máximo entre verificações (garante o follow sem eventos do inotify, ex.: /mnt/c no WSL).
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Tempo sem linhas novas para emitir a entrada que ainda está aberta.
pub const FLUSH_AFTER: Duration = Duration::from_millis(300);

pub struct Options {
    pub lines: usize,
    pub follow: bool,
    pub color: bool,
}

/// Imprime entradas, inserindo o separador quando o dia muda.
struct Printer {
    fmt: Formatter,
    color: bool,
    last_date: Option<String>,
}

impl Printer {
    fn print(&mut self, out: &mut dyn Write, e: &LogEntry) -> io::Result<()> {
        if let Some(date) = date_of(e)
            && self.last_date.as_deref() != Some(date)
        {
            if self.last_date.is_some() {
                writeln!(out)?;
            }
            writeln!(
                out,
                "{}",
                to_ansi(&formatter::date_header(date), self.color)
            )?;
            self.last_date = Some(date.to_string());
        }
        for line in self.fmt.format(e) {
            writeln!(out, "{}", to_ansi(&line, self.color))?;
        }
        Ok(())
    }

    fn notice(&self, out: &mut dyn Write, msg: &str) -> io::Result<()> {
        writeln!(out, "{}", to_ansi(&formatter::notice(msg), self.color))
    }
}

pub fn run(
    path: &Path,
    filter: &Filter,
    fmt: Formatter,
    opts: Options,
    out: &mut impl Write,
) -> Result<()> {
    if path.is_dir() {
        bail!("{} é um diretório, informe um arquivo .log", path.display());
    }
    let mut printer = Printer {
        fmt,
        color: opts.color,
        last_date: None,
    };

    let (file, offset) = match File::open(path) {
        Ok(mut file) => {
            let (entries, end) = tail::read_initial(&mut file, opts.lines, filter)
                .with_context(|| format!("erro ao ler {}", path.display()))?;
            for e in &entries {
                printer.print(out, e)?;
            }
            out.flush()?;
            (Some(file), end)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && opts.follow => {
            printer.notice(out, &format!("{} não existe, aguardando", path.display()))?;
            out.flush()?;
            (None, 0)
        }
        Err(e) => {
            return Err(e).with_context(|| format!("não foi possível abrir {}", path.display()));
        }
    };

    if opts.follow {
        follow(path.to_path_buf(), file, offset, filter, &mut printer, out)?;
    }
    Ok(())
}

fn follow(
    path: PathBuf,
    file: Option<File>,
    offset: u64,
    filter: &Filter,
    printer: &mut Printer,
    out: &mut impl Write,
) -> Result<()> {
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || r.store(false, Ordering::SeqCst))
        .context("não foi possível registrar o handler de Ctrl+C")?;

    // O notify só acorda o laço; se ele falhar, o recv_timeout garante o polling.
    let (tx, rx) = mpsc::channel::<()>();
    let _watcher = workspace::watch_dir(&workspace::parent_dir(&path), tx.clone());
    let _keep_channel_open = tx;

    let mut follower = Follower::new(path, file, offset)?;
    let mut grouper = Grouper::new();
    let mut last_data = Instant::now();
    let emit = |printer: &mut Printer, out: &mut dyn Write, e: &LogEntry| -> io::Result<()> {
        if filter.matches(e) {
            printer.print(&mut *out, e)?;
        }
        Ok(())
    };

    while running.load(Ordering::SeqCst) {
        let _ = rx.recv_timeout(POLL_INTERVAL);
        while rx.try_recv().is_ok() {}

        let (lines, notice) = follower.poll()?;
        if let Some(notice) = notice {
            if let Some(e) = grouper.flush() {
                emit(printer, out, &e)?;
            }
            printer.notice(out, notice.message())?;
        }
        if !lines.is_empty() {
            last_data = Instant::now();
        }
        for line in &lines {
            for e in grouper.push(line) {
                emit(printer, out, &e)?;
            }
        }
        if grouper.has_pending()
            && last_data.elapsed() >= FLUSH_AFTER
            && let Some(e) = grouper.flush()
        {
            emit(printer, out, &e)?;
        }
        out.flush()?;
    }

    if let Some(e) = grouper.flush() {
        emit(printer, out, &e)?;
    }
    out.flush()?;
    Ok(())
}
