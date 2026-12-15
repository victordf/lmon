//! Testes da TUI: teclas simuladas + desenho em `TestBackend`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::sleep;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tempfile::TempDir;

use super::app::{App, Focus, Mode, Screen};
use super::ui;
use crate::filter::Filter;
use crate::formatter::{Formatter, TraceMode};
use crate::parser::Level;
use crate::plain::FLUSH_AFTER;
use crate::workspace;

const EXCEPTION: &str = r#"[2026-12-11 08:01:12] production.ERROR: Undefined variable $total {"userId":7,"exception":"[object] (ErrorException(code: 0): Undefined variable $total at /var/www/app/Http/Controllers/OrderController.php:58)
[stacktrace]
#0 /var/www/vendor/laravel/framework/src/Illuminate/Foundation/Bootstrap/HandleExceptions.php(255): handleError()
#1 /var/www/app/Http/Controllers/OrderController.php(58): store()
#2 {main}
"}
"#;

fn append(path: &Path, text: &str) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

fn line(level: &str, msg: &str) -> String {
    format!("[2026-12-11 09:00:00] production.{level}: {msg}\n")
}

struct Fixture {
    _root: TempDir,
    logs: PathBuf,
    app: App,
}

fn setup() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let logs = root.path().join("storage/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(root.path().join("artisan"), "").unwrap();
    append(
        &logs.join("laravel.log"),
        &line("INFO", "Pedido criado {\"order_id\":43}"),
    );
    append(&logs.join("laravel.log"), EXCEPTION);
    append(&logs.join("laravel.log"), &line("INFO", "Fila processada"));
    append(&logs.join("worker.log"), &line("INFO", "worker iniciado"));

    let target = workspace::resolve(Some(root.path())).unwrap();
    let app = App::new(
        target,
        Filter::default(),
        Formatter::new(None, TraceMode::All),
        100,
    );
    Fixture {
        _root: root,
        logs,
        app,
    }
}

fn render(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    let buf = terminal.backend().buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn key(app: &mut App, code: KeyCode) {
    app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

/// Poll até a entrada pendente ser emitida (ela espera FLUSH_AFTER sem linhas novas).
fn poll_settled(app: &mut App) {
    app.poll_sources();
    sleep(FLUSH_AFTER + std::time::Duration::from_millis(30));
    app.poll_sources();
}

#[test]
fn opens_laravel_log_following_the_end() {
    let mut fx = setup();
    let screen = render(&mut fx.app);
    assert!(screen.contains("▶ laravel.log"), "{screen}");
    assert!(screen.contains("worker.log"));
    assert!(screen.contains("2 arquivo(s)"));
    assert!(screen.contains("Fila processada"));
    assert!(screen.contains("↳ ErrorException(code: 0)"));
    assert!(screen.contains("── 2026-12-11"));
    assert!(screen.contains("● SEGUINDO"));
    assert!(screen.contains("todos os níveis"));
}

#[test]
fn pauses_counts_new_entries_and_resumes() {
    let mut fx = setup();
    render(&mut fx.app);
    key(&mut fx.app, KeyCode::Up);
    assert!(render(&mut fx.app).contains("‖ PAUSADO"));

    append(
        &fx.logs.join("laravel.log"),
        &line("WARNING", "chegou enquanto pausado"),
    );
    poll_settled(&mut fx.app);
    let screen = render(&mut fx.app);
    assert!(screen.contains("▼ 1 novas (End)"), "{screen}");

    key(&mut fx.app, KeyCode::End);
    let screen = render(&mut fx.app);
    assert!(screen.contains("● SEGUINDO"));
    assert!(screen.contains("chegou enquanto pausado"));
}

#[test]
fn sidebar_badges_and_switching_files() {
    let mut fx = setup();
    append(&fx.logs.join("worker.log"), &line("INFO", "job ok"));
    append(&fx.logs.join("worker.log"), &line("ERROR", "job falhou"));
    poll_settled(&mut fx.app);
    assert!(render(&mut fx.app).contains("[2 ⚠1]"));

    key(&mut fx.app, KeyCode::Tab);
    assert_eq!(fx.app.focus, Focus::Sidebar);
    key(&mut fx.app, KeyCode::Down);
    let screen = render(&mut fx.app);
    assert_eq!(fx.app.current().unwrap().name, "worker.log");
    assert!(!screen.contains("[2 ⚠1]"), "badge zera ao abrir");
    assert!(screen.contains("job falhou"));
    assert!(screen.contains("worker iniciado"));
}

#[test]
fn interactive_filters_and_trace_toggle() {
    let mut fx = setup();
    key(&mut fx.app, KeyCode::Char('/'));
    type_text(&mut fx.app, "pedido|fila");
    key(&mut fx.app, KeyCode::Enter);
    let screen = render(&mut fx.app);
    assert!(screen.contains("/pedido|fila/"));
    assert!(screen.contains("Pedido criado"), "minúsculas ignoram caixa");
    assert!(screen.contains("Fila processada"));
    assert!(!screen.contains("Undefined variable"));

    key(&mut fx.app, KeyCode::Char('/'));
    for _ in 0.."pedido|fila".len() {
        key(&mut fx.app, KeyCode::Backspace);
    }
    type_text(&mut fx.app, "(");
    key(&mut fx.app, KeyCode::Enter);
    assert!(matches!(&fx.app.mode, Mode::Search { error: Some(_), .. }));
    assert!(render(&mut fx.app).contains("✗"));
    key(&mut fx.app, KeyCode::Backspace);
    key(&mut fx.app, KeyCode::Enter);
    assert_eq!(fx.app.mode, Mode::Normal);
    assert!(fx.app.filter.grep.is_none(), "busca vazia limpa o filtro");

    for _ in 0..5 {
        key(&mut fx.app, KeyCode::Char('l'));
    }
    assert_eq!(fx.app.filter.min_level, Some(Level::Error));
    let screen = render(&mut fx.app);
    assert!(screen.contains("Undefined variable"));
    assert!(!screen.contains("Fila processada"));
    key(&mut fx.app, KeyCode::Char('L'));
    assert_eq!(fx.app.filter.min_level, Some(Level::Warning));

    key(&mut fx.app, KeyCode::Char('t'));
    key(&mut fx.app, KeyCode::Char('t'));
    let screen = render(&mut fx.app);
    assert!(screen.contains("trace: oculto"));
    assert!(screen.contains("… +3 linhas de stack trace"));
}

#[test]
fn detail_popup_and_help() {
    let mut fx = setup();
    fx.app.filter.min_level = Some(Level::Error);
    key(&mut fx.app, KeyCode::Char('t')); // trace resumido no visualizador
    render(&mut fx.app);
    key(&mut fx.app, KeyCode::Enter);
    assert_eq!(fx.app.mode, Mode::Detail { scroll: 0 });
    let screen = render(&mut fx.app);
    assert!(screen.contains(" Detalhes "));
    assert!(screen.contains("Stack trace (3 linhas)"));
    assert!(screen.contains("\"userId\": 7"));
    key(&mut fx.app, KeyCode::End);
    render(&mut fx.app);
    assert_eq!(
        fx.app.mode,
        Mode::Detail { scroll: 0 },
        "conteúdo cabe: scroll limitado a 0"
    );
    key(&mut fx.app, KeyCode::Esc);
    assert_eq!(fx.app.mode, Mode::Normal);

    key(&mut fx.app, KeyCode::Char('?'));
    assert!(render(&mut fx.app).contains(" Atalhos "));
    key(&mut fx.app, KeyCode::Char('x'));
    assert_eq!(fx.app.mode, Mode::Normal);

    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    fx.app.on_key(ctrl('l'));
    assert_eq!(
        fx.app.filter.min_level,
        Some(Level::Error),
        "Ctrl+L não muda o nível"
    );
    key(&mut fx.app, KeyCode::Char('/'));
    type_text(&mut fx.app, "abc");
    fx.app.on_key(ctrl('u'));
    assert_eq!(
        fx.app.mode,
        Mode::Search {
            text: String::new(),
            error: None
        },
        "Ctrl+U limpa a busca"
    );
    key(&mut fx.app, KeyCode::Esc);

    fx.app.on_key(ctrl('c'));
    assert!(fx.app.quit);
}

#[test]
fn rescan_adds_and_removes_files() {
    let mut fx = setup();
    let daily = fx.logs.join("laravel-2026-12-12.log");
    append(&daily, &line("INFO", "dia novo"));
    assert!(fx.app.rescan());
    assert!(render(&mut fx.app).contains("laravel-2026-12-12.log"));

    fs::remove_file(&daily).unwrap();
    assert!(fx.app.rescan());
    assert!(!render(&mut fx.app).contains("laravel-2026-12-12.log"));
    assert_eq!(fx.app.current().unwrap().name, "laravel.log");
}

#[test]
fn empty_dir_waits_for_files() {
    let dir = tempfile::tempdir().unwrap();
    let target = workspace::resolve(Some(dir.path())).unwrap();
    let mut app = App::new(
        target,
        Filter::default(),
        Formatter::new(None, TraceMode::All),
        100,
    );
    assert!(render(&mut app).contains("Nenhum arquivo .log"));
    append(&dir.path().join("app.log"), "linha qualquer\n");
    assert!(app.rescan());
    assert_eq!(app.current().unwrap().name, "app.log");
    assert!(render(&mut app).contains("linha qualquer"));
}

#[test]
fn mouse_click_and_wheel() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mouse = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let mut fx = setup();
    render(&mut fx.app);

    fx.app.on_mouse(mouse(MouseEventKind::ScrollUp, 60, 10));
    assert!(render(&mut fx.app).contains("‖ PAUSADO"));
    fx.app.on_mouse(mouse(MouseEventKind::ScrollDown, 60, 10));
    assert!(render(&mut fx.app).contains("● SEGUINDO"));

    // Clique na primeira linha desenhada do visualizador (data) → primeira entrada.
    let v = fx.app.viewer_area;
    fx.app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        v.x + 5,
        v.y + 1,
    ));
    let src = fx.app.current().unwrap();
    assert_eq!(
        src.entry(src.view.selected_seq().unwrap()).unwrap().message,
        "Pedido criado"
    );
    assert!(!src.view.following);

    // Clique no segundo arquivo da sidebar.
    let s = fx.app.sidebar_area;
    fx.app.on_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        s.x + 3,
        s.y + 1,
    ));
    assert_eq!(fx.app.current().unwrap().name, "worker.log");
    assert_eq!(fx.app.focus, Focus::Sidebar);
}

#[test]
fn menu_switches_screens() {
    let mut fx = setup();
    let screen = render(&mut fx.app);
    assert!(screen.contains(" 1 Logs "), "{screen}");
    assert!(screen.contains(" 2 Jobs "));
    assert!(screen.contains("▶ laravel.log"));

    key(&mut fx.app, KeyCode::Char('2'));
    let screen = render(&mut fx.app);
    assert_eq!(fx.app.screen, Screen::Jobs);
    // Sem `configure_jobs` (testes) o serviço não roda: nada de PHP/Docker aqui.
    assert!(screen.contains("Iniciando…"), "{screen}");
    assert!(!screen.contains("▶ laravel.log"));
    assert!(!screen.contains("SEGUINDO"));

    key(&mut fx.app, KeyCode::Char('1'));
    let screen = render(&mut fx.app);
    assert_eq!(fx.app.screen, Screen::Logs);
    assert!(screen.contains("▶ laravel.log"));

    key(&mut fx.app, KeyCode::F(2));
    assert_eq!(fx.app.screen, Screen::Jobs);
    key(&mut fx.app, KeyCode::F(1));
    assert_eq!(fx.app.screen, Screen::Logs);
    // Tecla sem tela correspondente não faz nada.
    key(&mut fx.app, KeyCode::Char('3'));
    assert_eq!(fx.app.screen, Screen::Logs);
}

#[test]
fn logs_keys_ignored_on_jobs() {
    let mut fx = setup();
    key(&mut fx.app, KeyCode::Char('2'));
    key(&mut fx.app, KeyCode::Char('l'));
    assert_eq!(fx.app.filter.min_level, None);
    key(&mut fx.app, KeyCode::Char('/'));
    assert_eq!(fx.app.mode, Mode::Normal);
    key(&mut fx.app, KeyCode::Tab);
    assert_eq!(fx.app.focus, Focus::Viewer);

    key(&mut fx.app, KeyCode::Char('?'));
    assert!(render(&mut fx.app).contains(" Atalhos "));
    key(&mut fx.app, KeyCode::Esc);
    key(&mut fx.app, KeyCode::Char('q'));
    assert!(fx.app.quit);
}

#[test]
fn digits_in_search_are_text() {
    let mut fx = setup();
    key(&mut fx.app, KeyCode::Char('/'));
    type_text(&mut fx.app, "2");
    assert_eq!(fx.app.screen, Screen::Logs);
    assert!(matches!(&fx.app.mode, Mode::Search { text, .. } if text == "2"));
}

#[test]
fn menu_click_switches_screen() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let click = |column, row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let mut fx = setup();
    render(&mut fx.app);
    let viewer = fx.app.viewer_area;
    let (_, jobs) = fx.app.menu_areas[1];

    fx.app.on_mouse(click(jobs.x + 1, jobs.y));
    assert_eq!(fx.app.screen, Screen::Jobs);
    render(&mut fx.app);
    assert_eq!(fx.app.viewer_area, ratatui::layout::Rect::default());

    // Na tela Jobs, clicar onde ficava o visualizador não mexe na seleção dos logs.
    fx.app.on_mouse(click(viewer.x + 5, viewer.y + 1));
    assert!(fx.app.current().unwrap().view.following);

    let (_, logs) = fx.app.menu_areas[0];
    fx.app.on_mouse(click(logs.x, logs.y));
    assert_eq!(fx.app.screen, Screen::Logs);
}

#[test]
fn sources_keep_updating_on_jobs() {
    let mut fx = setup();
    key(&mut fx.app, KeyCode::Char('2'));
    append(&fx.logs.join("worker.log"), &line("ERROR", "job falhou"));
    poll_settled(&mut fx.app);
    render(&mut fx.app);

    key(&mut fx.app, KeyCode::Char('1'));
    assert!(render(&mut fx.app).contains("[1 ⚠1]"));
}

// ── tela de Jobs ─────────────────────────────────────────────────────────

fn jobs_snapshot() -> crate::jobs::bridge::Snapshot {
    serde_json::from_str(
        r#"{"connection":"database","driver":"database","now":1765800000,
        "jobs":[
          {"id":"1","queue":"default","state":"running","name":"App\\Jobs\\EnviarEmail","attempts":1,
           "max_tries":3,"since":1765799990,"payload":{"uuid":"u1"}},
          {"id":"2","queue":"emails","state":"pending","name":"App\\Jobs\\Lembrete","since":1765799700,"payload":{}},
          {"id":"3","queue":"emails","state":"delayed","name":"App\\Jobs\\Cobranca","available_at":1765800600,"payload":{}}
        ],
        "sizes":{"default":1,"emails":2},
        "failed":[{"id":"f-1","queue":"default","name":"App\\Jobs\\Cobrar","failed_at":"2026-12-15 10:00:00",
          "exception":"RuntimeException: cartão recusado in /var/www/app/Jobs/Cobrar.php:20\nStack trace:\n#0 /var/www/vendor/laravel/x.php(1): handle()\n#1 {main}","payload":{}}],
        "failed_total":1}"#,
    )
    .unwrap()
}

fn jobs_ready() -> Fixture {
    let mut fx = setup();
    fx.app.jobs.set_ready_for_test(jobs_snapshot());
    key(&mut fx.app, KeyCode::Char('2'));
    fx
}

#[test]
fn jobs_lists_categories_and_items() {
    let mut fx = jobs_ready();
    let screen = render(&mut fx.app);
    assert!(screen.contains("Em execução"), "{screen}");
    assert!(screen.contains("RUNNING"));
    assert!(screen.contains("EnviarEmail"));
    assert!(screen.contains("1/3"));
    assert!(screen.contains("docker: loja-app-1"));

    key(&mut fx.app, KeyCode::Left);
    key(&mut fx.app, KeyCode::Down);
    let screen = render(&mut fx.app);
    assert!(
        screen.contains("Lembrete") && screen.contains("há 5m"),
        "{screen}"
    );
    assert!(screen.contains("ATRASADO") && screen.contains("em 10m"));

    // Filtro por classe.
    key(&mut fx.app, KeyCode::Char('/'));
    type_text(&mut fx.app, "cobr");
    key(&mut fx.app, KeyCode::Enter);
    let screen = render(&mut fx.app);
    assert!(
        screen.contains("Cobranca") && !screen.contains("Lembrete"),
        "{screen}"
    );
    // O filtro dos logs não muda.
    assert!(fx.app.filter.grep.is_none());
}

#[test]
fn jobs_failed_detail_and_confirm() {
    use crate::jobs::{Category, JobAction};
    let mut fx = jobs_ready();
    fx.app.jobs.set_category(Category::Failed);
    let screen = render(&mut fx.app);
    assert!(screen.contains("cartão recusado"), "{screen}");

    key(&mut fx.app, KeyCode::Enter);
    let screen = render(&mut fx.app);
    assert!(screen.contains(" Detalhes "));
    assert!(
        screen.contains("#0 /var/www/vendor/laravel/x.php"),
        "{screen}"
    );
    key(&mut fx.app, KeyCode::Esc);

    key(&mut fx.app, KeyCode::Char('x'));
    assert!(matches!(
        &fx.app.mode,
        Mode::Confirm { action: JobAction::Forget(id), .. } if id == "f-1"
    ));
    assert!(render(&mut fx.app).contains("Apagar a falha de"));
    key(&mut fx.app, KeyCode::Char('n'));
    assert_eq!(fx.app.mode, Mode::Normal);
    assert_eq!(fx.app.jobs.last_action, None, "n cancela");
    key(&mut fx.app, KeyCode::Char('r'));
    key(&mut fx.app, KeyCode::Char('s'));
    assert_eq!(
        fx.app.jobs.last_action,
        Some(JobAction::Retry("f-1".into())),
        "s confirma"
    );
}

#[test]
fn jobs_executions_with_logs() {
    use crate::jobs::{Category, JobsEvent};
    let mut fx = jobs_ready();
    let line = |l: &str| JobsEvent::Line {
        origin: "worker do lmon".into(),
        line: l.into(),
    };
    fx.app.jobs.handle_event(line(
        r"  2026-12-15 10:00:00 App\Jobs\EnviarEmail ...... RUNNING",
    ));
    fx.app
        .jobs
        .handle_event(line("[2026-12-15 10:00:00] local.INFO: conectando ao SMTP"));
    fx.app.jobs.handle_event(line(
        r"  2026-12-15 10:00:01 App\Jobs\EnviarEmail ...... 812.5ms DONE",
    ));
    fx.app.jobs.set_category(Category::Executions);
    let screen = render(&mut fx.app);
    assert!(
        screen.contains("DONE") && screen.contains("812.5ms"),
        "{screen}"
    );
    assert!(screen.contains("1 log(s)"));

    key(&mut fx.app, KeyCode::Enter);
    let screen = render(&mut fx.app);
    assert!(screen.contains("Logs (1)"), "{screen}");
    assert!(screen.contains("conectando ao SMTP"));
}

#[test]
fn jobs_phases_without_php() {
    use crate::jobs::Phase;
    use crate::jobs::runtime::Candidate;
    let mut fx = setup();
    key(&mut fx.app, KeyCode::Char('2'));
    fx.app.jobs.phase = Phase::Unavailable {
        notes: vec![
            "PHP não encontrado no PATH".into(),
            "Docker não encontrado no PATH".into(),
        ],
    };
    let screen = render(&mut fx.app);
    assert!(screen.contains("A tela de Jobs depende do PHP"), "{screen}");
    assert!(screen.contains("Docker não encontrado no PATH"));

    let c = |name: &str| Candidate {
        name: name.into(),
        workdir: "/var/www".into(),
        matched: true,
        worker: name.contains("queue"),
        command: String::new(),
    };
    fx.app.jobs.phase = Phase::Choose {
        candidates: vec![c("loja-app"), c("loja-queue")],
        notes: vec![],
        selected: 0,
    };
    key(&mut fx.app, KeyCode::Down);
    let screen = render(&mut fx.app);
    assert!(screen.contains("▶ loja-queue"), "{screen}");
    assert!(screen.contains("(worker)"));
    key(&mut fx.app, KeyCode::Enter);
    assert_eq!(fx.app.jobs.phase, Phase::Detecting);
}
