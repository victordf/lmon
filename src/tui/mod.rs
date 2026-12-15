//! Interface de terminal: tela cheia (buffer alternativo), sidebar com os arquivos e
//! visualizador. O scroll é controlado pelo próprio lmon.

pub mod app;
mod screens;
mod ui;
pub mod viewer;
pub mod wrap;

#[cfg(test)]
mod tests;

use std::io;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, MouseEventKind,
};
use ratatui::crossterm::execute;

use crate::plain::POLL_INTERVAL;
use crate::workspace;
use app::App;

const RESCAN_INTERVAL: Duration = Duration::from_secs(2);
const INPUT_WAIT: Duration = Duration::from_millis(100);

/// Restaura o terminal (mouse, raw mode, buffer alternativo) ao sair, inclusive com erro.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        ratatui::restore();
    }
}

pub fn run(mut app: App) -> Result<()> {
    let mut terminal = ratatui::try_init().context("não foi possível iniciar o terminal")?;
    let _guard = TerminalGuard;
    execute!(io::stdout(), EnableMouseCapture)?;

    // O notify só acorda o laço; o polling periódico garante o funcionamento sem ele.
    let (tx, rx) = mpsc::channel::<()>();
    let _watcher = workspace::watch_dir(&app.dir, tx);

    let mut last_poll = Instant::now();
    let mut last_scan = Instant::now();
    let mut dirty = true;

    while !app.quit {
        if dirty {
            terminal.draw(|f| ui::draw(f, &mut app))?;
            dirty = false;
        }

        if event::poll(INPUT_WAIT)? {
            // Processa tudo o que já chegou antes de redesenhar (ex.: roda do mouse).
            loop {
                match event::read()? {
                    Event::Key(key) => {
                        app.on_key(key);
                        dirty = true;
                    }
                    Event::Mouse(m) if m.kind != MouseEventKind::Moved => {
                        app.on_mouse(m);
                        dirty = true;
                    }
                    Event::Resize(..) => dirty = true,
                    _ => {}
                }
                if app.quit || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }

        let woke = rx.try_iter().count() > 0;
        if woke || last_poll.elapsed() >= POLL_INTERVAL {
            dirty |= app.poll_sources();
            last_poll = Instant::now();
        }
        if last_scan.elapsed() >= RESCAN_INTERVAL {
            dirty |= app.rescan();
            last_scan = Instant::now();
        }
        dirty |= app.tick();
        dirty |= app.poll_jobs();
    }
    // Para o worker do lmon (SIGTERM, espera o job atual) com a tela ainda visível.
    if app.jobs.worker_running {
        app.set_status("parando o worker do lmon…".into());
        terminal.draw(|f| ui::draw(f, &mut app))?;
    }
    app.jobs.shutdown();
    Ok(())
}
