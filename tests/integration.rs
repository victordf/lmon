use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/laravel.log");

fn lmon(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lmon"))
        .args(args)
        .output()
        .expect("falha ao executar lmon")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn no_follow_shows_last_entries() {
    let out = lmon(&[FIXTURE, "--no-follow", "-n", "2"]);
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(text.contains("CRITICAL   [production]  Banco de dados indisponível"));
    assert!(text.contains("Fila processada {\"jobs\":12}"));
    assert!(!text.contains("Pedido criado"));
    assert!(
        !text.contains('\x1b'),
        "sem cor quando stdout não é terminal"
    );
}

#[test]
fn level_filter_and_trace() {
    let out = lmon(&[FIXTURE, "--no-follow", "--level", "error"]);
    let text = stdout(&out);
    assert!(text.contains("Undefined variable $total"));
    assert!(text.contains("↳ ErrorException(code: 0)"));
    assert!(text.contains(r"#2 /var/www/vendor/laravel/framework/src/Illuminate/Routing/Controller.php(54): App\Http\Controllers"));
    assert!(text.contains("Banco de dados indisponível"));
    assert!(!text.contains("WARNING"));
    assert!(!text.contains("INFO"));

    let text = stdout(&lmon(&[
        FIXTURE,
        "--no-follow",
        "-l",
        "ERROR",
        "--no-trace",
    ]));
    assert!(!text.contains("#0"));
    assert!(text.contains("… +6 linhas de stack trace"));
}

#[test]
fn grep_filter() {
    let text = stdout(&lmon(&[FIXTURE, "--no-follow", "--grep", "order_id"]));
    assert!(text.contains("Pagamento lento"));
    assert!(text.contains("Pedido criado"));
    assert_eq!(text.lines().filter(|l| l.contains("production")).count(), 2);
}

#[test]
fn invalid_args_fail() {
    let out = lmon(&[FIXTURE, "--no-follow", "--grep", "("]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("regex inválida"));

    let out = lmon(&["/nao/existe.log", "--no-follow"]);
    assert!(!out.status.success());
}

fn append(path: &Path, text: &str) {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

#[test]
fn follows_new_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("laravel.log");
    append(&path, "[2026-12-11 10:00:00] local.INFO: inicial\n");

    let mut child = Command::new(env!("CARGO_BIN_EXE_lmon"))
        .arg(&path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = BufReader::new(child.stdout.take().unwrap());
    thread::spawn(move || {
        for line in reader.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });

    let wait_for = |needle: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(line) if line.contains(needle) => return true,
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        false
    };

    assert!(wait_for("inicial"));
    append(
        &path,
        "[2026-12-11 10:00:01] local.ERROR: chegou depois {\"id\":1}\n",
    );
    let ok = wait_for("chegou depois");
    std::fs::write(&path, "").unwrap();
    let truncated = wait_for("arquivo truncado");
    let _ = child.kill();
    let _ = child.wait();
    assert!(ok, "linha nova não apareceu");
    assert!(truncated, "truncamento não foi avisado");
}
