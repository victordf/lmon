//! Estado global da TUI: arquivos, foco, modo (normal/busca/detalhes/ajuda),
//! filtros e tratamento de teclado e mouse.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use regex::{Regex, RegexBuilder};

use crate::filter::Filter;
use crate::formatter::Formatter;
use crate::jobs::{Category, JobAction, JobsFocus, JobsOptions, JobsState, Phase};
use crate::parser::Level;
use crate::source::LogSource;
use crate::tui::viewer::ViewState;
use crate::workspace::{self, Target, file_name};

const STATUS_TTL: Duration = Duration::from_secs(5);
const WHEEL_STEP: usize = 3;
const LEVELS: [Level; 8] = [
    Level::Debug,
    Level::Info,
    Level::Notice,
    Level::Warning,
    Level::Error,
    Level::Critical,
    Level::Alert,
    Level::Emergency,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus {
    Sidebar,
    Viewer,
}

/// Telas do menu superior.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Screen {
    Logs,
    Jobs,
}

impl Screen {
    /// Ordem do menu. Uma tela nova só precisa entrar aqui.
    pub const ALL: [Screen; 2] = [Screen::Logs, Screen::Jobs];

    pub fn title(self) -> &'static str {
        match self {
            Screen::Logs => "Logs",
            Screen::Jobs => "Jobs",
        }
    }

    /// Número do menu: é o rótulo e a tecla (`1`, `F1`...).
    pub fn number(self) -> u8 {
        Screen::ALL.iter().position(|&s| s == self).unwrap_or(0) as u8 + 1
    }

    fn for_key(code: KeyCode) -> Option<Screen> {
        let n = match code {
            KeyCode::Char(c @ '1'..='9') => c as u8 - b'0',
            KeyCode::F(n) => n,
            _ => return None,
        };
        Screen::ALL.into_iter().find(|s| s.number() == n)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    Search {
        text: String,
        error: Option<String>,
    },
    Detail {
        scroll: usize,
    },
    Help,
    /// Pergunta "s/n" na barra de status antes de uma ação da tela de Jobs.
    Confirm {
        action: JobAction,
        prompt: String,
    },
}

pub struct App {
    pub dir: PathBuf,
    pub sources: Vec<LogSource>,
    pub selected: usize,
    pub screen: Screen,
    pub focus: Focus,
    pub mode: Mode,
    pub filter: Filter,
    filter_gen: u64,
    pub fmt: Formatter,
    status: Option<(String, Instant)>,
    pub quit: bool,
    max_entries: usize,
    /// Áreas do último desenho, para o mouse.
    pub menu_areas: Vec<(Screen, Rect)>,
    pub sidebar_area: Rect,
    pub sidebar_offset: usize,
    pub viewer_area: Rect,
    pub jobs: JobsState,
}

impl App {
    pub fn new(target: Target, filter: Filter, fmt: Formatter, max_entries: usize) -> Self {
        let mut app = Self {
            sources: Vec::new(),
            selected: 0,
            screen: Screen::Logs,
            focus: Focus::Viewer,
            mode: Mode::Normal,
            filter,
            filter_gen: 0,
            fmt,
            status: None,
            quit: false,
            max_entries,
            menu_areas: Vec::new(),
            sidebar_area: Rect::default(),
            sidebar_offset: 0,
            viewer_area: Rect::default(),
            jobs: JobsState::new(workspace::project_root(&target.dir)),
            dir: target.dir,
        };

        // Arquivo pedido que ainda não existe: entra na lista mesmo assim e espera.
        if let Some(file) = &target.file
            && let Ok(src) = LogSource::new(app.dir.join(file_name(file)), max_entries)
        {
            app.sources.push(src);
        }
        app.rescan();
        let start = target
            .file
            .as_ref()
            .and_then(|f| app.position_of(&file_name(f)))
            .unwrap_or(0);
        app.select(start);
        app
    }

    fn position_of(&self, name: &str) -> Option<usize> {
        self.sources.iter().position(|s| s.name == name)
    }

    pub fn current(&self) -> Option<&LogSource> {
        self.sources.get(self.selected)
    }

    fn view(&mut self) -> Option<&mut ViewState> {
        self.sources.get_mut(self.selected).map(|s| &mut s.view)
    }

    pub fn select(&mut self, i: usize) {
        if let Some(old) = self.sources.get_mut(self.selected) {
            old.active = false;
        }
        self.selected = i;
        let mut error = None;
        if let Some(s) = self.sources.get_mut(i) {
            s.active = true;
            s.mark_seen();
            if let Err(e) = s.load() {
                error = Some(format!("{}: {e}", s.name));
            }
        }
        if let Some(msg) = error {
            self.set_status(msg);
        }
    }

    /// Relê a pasta: adiciona arquivos novos e remove os que sumiram (menos o aberto).
    pub fn rescan(&mut self) -> bool {
        let Ok(paths) = workspace::scan(&self.dir) else {
            return false;
        };
        let names: Vec<String> = paths.iter().map(|p| file_name(p)).collect();
        let current = self.current().map(|s| s.name.clone());
        let before: Vec<String> = self.sources.iter().map(|s| s.name.clone()).collect();

        self.sources
            .retain(|s| names.contains(&s.name) || current.as_ref() == Some(&s.name));
        for path in &paths {
            let name = file_name(path);
            if self.position_of(&name).is_none()
                && let Ok(src) = LogSource::new(path.clone(), self.max_entries)
            {
                self.sources.push(src);
            }
        }
        let order = |name: &String| names.iter().position(|n| n == name).unwrap_or(usize::MAX);
        self.sources.sort_by_key(|s| order(&s.name));

        match current.and_then(|c| self.position_of(&c)) {
            Some(i) => self.selected = i,
            None if !self.sources.is_empty() => self.select(0),
            None => self.selected = 0,
        }
        before
            != self
                .sources
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>()
    }

    /// Lê as novidades de todos os arquivos. Devolve true se algo mudou.
    pub fn poll_sources(&mut self) -> bool {
        let mut changed = false;
        let mut messages = Vec::new();
        for (i, s) in self.sources.iter_mut().enumerate() {
            match s.poll() {
                Ok(out) => {
                    changed |= out.changed;
                    changed |= self.jobs.log_entries(&out.entries);
                    if let Some(n) = out.notice
                        && i == self.selected
                    {
                        messages.push(format!("{}: {}", s.name, n.message()));
                    }
                }
                Err(e) => messages.push(format!("{}: {e}", s.name)),
            }
        }
        for m in messages {
            self.set_status(m);
            changed = true;
        }
        changed
    }

    /// Aplica filtro e entradas novas ao visualizador do arquivo aberto.
    pub fn sync_current(&mut self) {
        if let Some(s) = self.sources.get_mut(self.selected) {
            s.sync_view(&self.filter, self.filter_gen);
        }
    }

    pub fn set_status(&mut self, msg: String) {
        self.status = Some((msg, Instant::now()));
    }

    pub fn status(&self) -> Option<&str> {
        self.status
            .as_ref()
            .filter(|(_, t)| t.elapsed() < STATUS_TTL)
            .map(|(m, _)| m.as_str())
    }

    /// Expira a mensagem de status. Devolve true se precisa redesenhar.
    pub fn tick(&mut self) -> bool {
        if self
            .status
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= STATUS_TTL)
        {
            self.status = None;
            return true;
        }
        false
    }

    fn filter_changed(&mut self) {
        self.filter_gen += 1;
        self.fmt.grep = self.filter.grep.clone();
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        let modified = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match &mut self.mode {
            Mode::Help => self.mode = Mode::Normal,
            Mode::Confirm { action, .. } => {
                if matches!(key.code, KeyCode::Char('s' | 'S' | 'y' | 'Y')) {
                    let action = action.clone();
                    self.jobs.act(action);
                }
                self.mode = Mode::Normal;
            }
            Mode::Detail { scroll } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.mode = Mode::Normal,
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll += 1,
                KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                KeyCode::PageDown | KeyCode::Char(' ') => *scroll += 10,
                KeyCode::Home | KeyCode::Char('g') => *scroll = 0,
                // O desenho limita ao máximo real.
                KeyCode::End | KeyCode::Char('G') => *scroll = usize::MAX,
                _ => {}
            },
            Mode::Search { text, error } => match key.code {
                KeyCode::Esc => self.mode = Mode::Normal,
                KeyCode::Enter => {
                    let text = text.clone();
                    self.apply_search(text);
                }
                KeyCode::Backspace => {
                    text.pop();
                    *error = None;
                }
                KeyCode::Char('u') if modified => {
                    text.clear();
                    *error = None;
                }
                KeyCode::Char(c) if !modified => {
                    text.push(c);
                    *error = None;
                }
                _ => {}
            },
            // Atalhos são teclas simples: Ctrl+L não pode virar `l`.
            Mode::Normal if !modified => self.on_normal_key(key.code),
            Mode::Normal => {}
        }
    }

    /// Teclas globais (valem em qualquer tela) e, depois, as da tela ativa.
    fn on_normal_key(&mut self, code: KeyCode) {
        if let Some(screen) = Screen::for_key(code) {
            self.set_screen(screen);
            return;
        }
        match code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.mode = Mode::Help,
            _ => match self.screen {
                Screen::Logs => self.on_logs_key(code),
                Screen::Jobs => self.on_jobs_key(code),
            },
        }
    }

    pub fn set_screen(&mut self, screen: Screen) {
        self.screen = screen;
        if screen == Screen::Jobs {
            self.jobs.open();
        }
    }

    /// Habilita a tela de Jobs (executar PHP/Docker); sem isso ela fica inativa.
    pub fn configure_jobs(&mut self, opts: JobsOptions) {
        self.jobs.configure(opts);
    }

    /// Eventos da tela de Jobs (snapshot, worker, linhas). Devolve true se mudou algo.
    pub fn poll_jobs(&mut self) -> bool {
        let changed = self.jobs.poll(self.screen == Screen::Jobs);
        let msgs = std::mem::take(&mut self.jobs.messages);
        for m in &msgs {
            self.set_status(m.clone());
        }
        changed || !msgs.is_empty()
    }

    fn on_jobs_key(&mut self, code: KeyCode) {
        let jobs = &mut self.jobs;
        if let Phase::Choose {
            candidates,
            selected,
            ..
        } = &mut jobs.phase
        {
            match code {
                KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *selected = (*selected + 1).min(candidates.len().saturating_sub(1))
                }
                KeyCode::Enter => jobs.choose(),
                _ => {}
            }
            return;
        }
        if !matches!(jobs.phase, Phase::Ready { .. }) {
            if code == KeyCode::Char('c') {
                jobs.pick_again();
            }
            return;
        }
        let page = jobs.page.max(1) as isize;
        match code {
            KeyCode::Tab | KeyCode::BackTab => {
                jobs.focus = match jobs.focus {
                    JobsFocus::Categories => JobsFocus::List,
                    JobsFocus::List => JobsFocus::Categories,
                }
            }
            KeyCode::Left => jobs.focus = JobsFocus::Categories,
            KeyCode::Right => jobs.focus = JobsFocus::List,
            KeyCode::Up | KeyCode::Char('k') => match jobs.focus {
                JobsFocus::Categories => jobs.move_category(-1),
                JobsFocus::List => jobs.move_by(-1),
            },
            KeyCode::Down | KeyCode::Char('j') => match jobs.focus {
                JobsFocus::Categories => jobs.move_category(1),
                JobsFocus::List => jobs.move_by(1),
            },
            KeyCode::PageUp => jobs.move_by(-page),
            KeyCode::PageDown => jobs.move_by(page),
            KeyCode::Home | KeyCode::Char('g') => jobs.select(0),
            KeyCode::End | KeyCode::Char('G') => jobs.select(usize::MAX),
            KeyCode::Enter => match jobs.focus {
                JobsFocus::Categories => jobs.focus = JobsFocus::List,
                JobsFocus::List => {
                    if jobs.selected_item().is_some() {
                        self.mode = Mode::Detail { scroll: 0 };
                    }
                }
            },
            KeyCode::Char('/') => {
                let text = jobs
                    .filter
                    .as_ref()
                    .map(|r| r.as_str().to_string())
                    .unwrap_or_default();
                self.mode = Mode::Search { text, error: None };
            }
            KeyCode::F(5) => {
                jobs.refresh();
            }
            KeyCode::Char('w') => jobs.toggle_worker(),
            KeyCode::Char('c') => jobs.pick_again(),
            KeyCode::Char(c @ ('r' | 'x')) if jobs.category == Category::Failed => {
                if let Some(crate::jobs::Item::Failed(f)) = jobs.selected_item() {
                    let (action, verb) = if c == 'r' {
                        (JobAction::Retry(f.id.clone()), "Reenfileirar")
                    } else {
                        (JobAction::Forget(f.id.clone()), "Apagar a falha de")
                    };
                    let prompt = format!("{verb} {} ({})? s/n", f.name, f.id);
                    self.mode = Mode::Confirm { action, prompt };
                }
            }
            _ => {}
        }
    }

    fn on_logs_key(&mut self, code: KeyCode) {
        let page = self.current().map_or(10, |s| s.view.page_entries.max(1));
        match code {
            KeyCode::Char('/') => {
                let text = self
                    .filter
                    .grep
                    .as_ref()
                    .map(|r| r.as_str().to_string())
                    .unwrap_or_default();
                self.mode = Mode::Search { text, error: None };
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Sidebar => Focus::Viewer,
                    Focus::Viewer => Focus::Sidebar,
                }
            }
            KeyCode::Left => self.focus = Focus::Sidebar,
            KeyCode::Right => self.focus = Focus::Viewer,
            KeyCode::Char('l') => self.cycle_level(true),
            KeyCode::Char('L') => self.cycle_level(false),
            KeyCode::Char('t') => self.fmt.trace = self.fmt.trace.next(),
            KeyCode::Up | KeyCode::Char('k') => match self.focus {
                Focus::Sidebar if self.selected > 0 => self.select(self.selected - 1),
                Focus::Sidebar => {}
                Focus::Viewer => self.with_view(|v| v.up(1)),
            },
            KeyCode::Down | KeyCode::Char('j') => match self.focus {
                Focus::Sidebar if self.selected + 1 < self.sources.len() => {
                    self.select(self.selected + 1)
                }
                Focus::Sidebar => {}
                Focus::Viewer => self.with_view(|v| v.down(1)),
            },
            KeyCode::PageUp => self.with_view(|v| v.up(page)),
            KeyCode::PageDown => self.with_view(|v| v.down(page)),
            KeyCode::Home | KeyCode::Char('g') => self.with_view(ViewState::home),
            KeyCode::End | KeyCode::Char('G') => self.with_view(ViewState::end),
            KeyCode::Enter => match self.focus {
                Focus::Sidebar => self.focus = Focus::Viewer,
                Focus::Viewer => {
                    if self
                        .current()
                        .is_some_and(|s| s.view.selected_seq().is_some())
                    {
                        self.mode = Mode::Detail { scroll: 0 };
                    }
                }
            },
            _ => {}
        }
    }

    fn with_view(&mut self, f: impl FnOnce(&mut ViewState)) {
        self.sync_current();
        if let Some(v) = self.view() {
            f(v);
        }
    }

    /// `l`: todos → debug → … → emergency → todos. `L` no sentido inverso.
    fn cycle_level(&mut self, up: bool) {
        let pos = self
            .filter
            .min_level
            .and_then(|l| LEVELS.iter().position(|&x| x == l));
        self.filter.min_level = match (pos, up) {
            (None, true) => Some(LEVELS[0]),
            (None, false) => Some(LEVELS[LEVELS.len() - 1]),
            (Some(i), true) => LEVELS.get(i + 1).copied(),
            (Some(0), false) => None,
            (Some(i), false) => Some(LEVELS[i - 1]),
        };
        self.filter_changed();
    }

    /// Busca interativa: vazio limpa; "smart case" (sem maiúsculas = ignora caixa).
    fn apply_search(&mut self, text: String) {
        let jobs = self.screen == Screen::Jobs;
        if text.is_empty() {
            if jobs {
                self.jobs.filter = None;
            } else {
                self.filter.grep = None;
            }
        } else {
            match build_search_regex(&text) {
                Ok(re) if jobs => self.jobs.filter = Some(re),
                Ok(re) => self.filter.grep = Some(re),
                Err(e) => {
                    let msg = e
                        .to_string()
                        .lines()
                        .last()
                        .unwrap_or("regex inválida")
                        .trim()
                        .to_string();
                    self.mode = Mode::Search {
                        text,
                        error: Some(msg),
                    };
                    return;
                }
            }
        }
        self.mode = Mode::Normal;
        if !jobs {
            self.filter_changed();
        }
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        let pos = Position::new(m.column, m.row);
        if self.mode == Mode::Normal && m.kind == MouseEventKind::Down(MouseButton::Left) {
            let clicked = self.menu_areas.iter().find(|(_, r)| r.contains(pos));
            if let Some(&(screen, _)) = clicked {
                self.set_screen(screen);
                return;
            }
        }
        if self.screen == Screen::Jobs {
            self.on_jobs_mouse(m, pos);
            return;
        }
        match (&mut self.mode, m.kind) {
            (Mode::Detail { scroll }, MouseEventKind::ScrollUp) => {
                *scroll = scroll.saturating_sub(WHEEL_STEP)
            }
            (Mode::Detail { scroll }, MouseEventKind::ScrollDown) => *scroll += WHEEL_STEP,
            (Mode::Normal, MouseEventKind::ScrollUp) => self.with_view(|v| v.up(WHEEL_STEP)),
            (Mode::Normal, MouseEventKind::ScrollDown) => self.with_view(|v| v.down(WHEEL_STEP)),
            (Mode::Normal, MouseEventKind::Down(MouseButton::Left)) => {
                if self.sidebar_area.contains(pos) {
                    self.focus = Focus::Sidebar;
                    let i = self.sidebar_offset + (m.row - self.sidebar_area.y) as usize;
                    if i < self.sources.len() && i != self.selected {
                        self.select(i);
                    }
                } else if self.viewer_area.contains(pos) {
                    self.focus = Focus::Viewer;
                    let row = (m.row - self.viewer_area.y) as usize;
                    if let Some(v) = self.view()
                        && let Some(Some(entry)) = v.row_map.get(row).copied()
                    {
                        v.select(entry);
                    }
                }
            }
            _ => {}
        }
    }
}

impl App {
    fn on_jobs_mouse(&mut self, m: MouseEvent, pos: Position) {
        let jobs = &mut self.jobs;
        match (&mut self.mode, m.kind) {
            (Mode::Detail { scroll }, MouseEventKind::ScrollUp) => {
                *scroll = scroll.saturating_sub(WHEEL_STEP)
            }
            (Mode::Detail { scroll }, MouseEventKind::ScrollDown) => *scroll += WHEEL_STEP,
            (Mode::Normal, MouseEventKind::ScrollUp) => jobs.move_by(-(WHEEL_STEP as isize)),
            (Mode::Normal, MouseEventKind::ScrollDown) => jobs.move_by(WHEEL_STEP as isize),
            (Mode::Normal, MouseEventKind::Down(MouseButton::Left)) => {
                if jobs.categories_area.contains(pos) {
                    jobs.focus = JobsFocus::Categories;
                    let i = (m.row - jobs.categories_area.y) as usize;
                    if let Some(&c) = Category::ALL.get(i) {
                        jobs.set_category(c);
                    }
                } else if jobs.list_area.contains(pos) {
                    jobs.focus = JobsFocus::List;
                    let row = (m.row - jobs.list_area.y) as usize;
                    jobs.select(jobs.list_offset + row);
                }
            }
            _ => {}
        }
    }
}

fn build_search_regex(text: &str) -> Result<Regex, regex::Error> {
    let smart_case = !text.chars().any(char::is_uppercase);
    RegexBuilder::new(text).case_insensitive(smart_case).build()
}
