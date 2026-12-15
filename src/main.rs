mod cli;
mod filter;
mod follower;
mod formatter;
mod grouper;
mod jobs;
mod parser;
mod plain;
mod source;
mod tail;
mod tui;
mod workspace;

use std::io::{self, BufWriter, IsTerminal};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;
use regex::Regex;

use cli::Args;
use filter::Filter;
use formatter::{Formatter, TraceMode};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        // `lmon x.log | head`: o leitor fechou o pipe, sair em silêncio.
        Err(e) if is_broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lmon: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args = Args::parse();

    let grep = args
        .grep
        .as_deref()
        .map(Regex::new)
        .transpose()
        .context("regex inválida em --grep")?;
    let filter = Filter {
        min_level: args.level,
        grep: grep.clone(),
    };
    let trace = match (args.no_trace, args.trace_lines) {
        (true, _) => TraceMode::Hide,
        (false, Some(n)) => TraceMode::Limit(n),
        (false, None) => TraceMode::All,
    };
    let fmt = Formatter::new(grep, trace);
    let target = workspace::resolve(args.path.as_deref())?;
    let tty = io::stdout().is_terminal();

    if args.plain || args.no_follow || !tty {
        let file = target.plain_file()?;
        let opts = plain::Options {
            lines: args.lines,
            follow: !args.no_follow,
            color: tty
                && !args.no_color
                && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && ansi_enabled(),
        };
        let mut out = BufWriter::new(io::stdout().lock());
        return plain::run(&file, &filter, fmt, opts, &mut out);
    }

    let mut app = tui::app::App::new(target, filter, fmt, args.max_entries);
    app.configure_jobs(jobs::JobsOptions {
        overrides: jobs::runtime::Overrides {
            php: args.php,
            container: args.container,
            workdir: args.workdir,
        },
        queues: args.queue,
    });
    tui::run(app)
}

/// No Windows, liga o processamento de sequências ANSI no console (conhost/PowerShell 5.1).
/// Se não for possível, o modo plain sai sem cores.
#[cfg(windows)]
fn ansi_enabled() -> bool {
    ratatui::crossterm::ansi_support::supports_ansi()
}

#[cfg(not(windows))]
fn ansi_enabled() -> bool {
    true
}

fn is_broken_pipe(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<io::Error>()
            .is_some_and(|io| io.kind() == io::ErrorKind::BrokenPipe)
    })
}
