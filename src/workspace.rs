//! Descobre a pasta de logs a partir do argumento e lista os arquivos `.log`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Result, bail};
use notify::{RecursiveMode, Watcher};

#[derive(Debug, PartialEq)]
pub struct Target {
    /// Pasta cujos `.log` aparecem na sidebar.
    pub dir: PathBuf,
    /// Arquivo pedido explicitamente (pré-selecionado).
    pub file: Option<PathBuf>,
}

/// `None` → diretório atual. Raiz do Laravel (ou qualquer pasta com `storage/logs`)
/// → `storage/logs`. Outra pasta → ela mesma. Arquivo → pasta dele, já selecionado.
pub fn resolve(path: Option<&Path>) -> Result<Target> {
    let path = match path {
        Some(p) => p.to_path_buf(),
        None => PathBuf::from("."),
    };
    if path.is_dir() {
        let logs = path.join("storage").join("logs");
        let dir = if logs.is_dir() { logs } else { path };
        return Ok(Target { dir, file: None });
    }
    if path.is_file() || path.extension().is_some_and(|e| e == "log") {
        // Um .log que ainda não existe também vale: o monitor espera ele ser criado.
        return Ok(Target {
            dir: parent_dir(&path),
            file: Some(path),
        });
    }
    bail!("{} não existe", path.display())
}

/// Raiz do projeto Laravel: a pasta mais próxima, subindo a partir de `dir`, que tem `artisan`.
pub fn project_root(dir: &Path) -> Option<PathBuf> {
    let start = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    start
        .ancestors()
        .find(|p| p.join("artisan").is_file())
        .map(Path::to_path_buf)
}

impl Target {
    /// Arquivo usado no modo plain: o pedido, o `laravel.log` ou o único `.log` da pasta.
    pub fn plain_file(&self) -> Result<PathBuf> {
        if let Some(f) = &self.file {
            return Ok(f.clone());
        }
        let files = scan(&self.dir).unwrap_or_default();
        match files.as_slice() {
            [only] => Ok(only.clone()),
            [first, ..] if first.file_name().is_some_and(|n| n == "laravel.log") => {
                Ok(first.clone())
            }
            [] => bail!("nenhum arquivo .log em {}", self.dir.display()),
            many => {
                let names: Vec<_> = many.iter().map(|p| file_name(p)).collect();
                bail!("informe qual arquivo acompanhar: {}", names.join(", "))
            }
        }
    }
}

/// Lista os `*.log` da pasta: `laravel.log` primeiro, depois por nome decrescente
/// (nos logs diários, `laravel-2026-12-12.log` fica antes de `laravel-2026-12-11.log`).
pub fn scan(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "log"))
        .collect();
    files.sort_by(|a, b| {
        let a_main = file_name(a) == "laravel.log";
        let b_main = file_name(b) == "laravel.log";
        b_main
            .cmp(&a_main)
            .then_with(|| file_name(b).cmp(&file_name(a)))
    });
    Ok(files)
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

pub fn parent_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Observa a pasta (não o arquivo, para perceber remoção/recriação) e avisa pelo canal.
/// Se o notify falhar, devolve None e o chamador segue só com polling.
pub fn watch_dir(dir: &Path, tx: mpsc::Sender<()>) -> Option<notify::RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |_res: notify::Result<notify::Event>| {
        let _ = tx.send(());
    })
    .ok()?;
    watcher.watch(dir, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn resolves_laravel_root_dir_and_file() {
        let root = tempfile::tempdir().unwrap();
        let logs = root.path().join("storage/logs");
        touch(&root.path().join("artisan"));
        touch(&logs.join("laravel.log"));

        assert_eq!(resolve(Some(root.path())).unwrap().dir, logs);
        assert_eq!(resolve(Some(&logs)).unwrap().dir, logs);

        let file = logs.join("laravel.log");
        let t = resolve(Some(&file)).unwrap();
        assert_eq!((t.dir, t.file), (logs.clone(), Some(file)));

        let canon = root.path().canonicalize().unwrap();
        assert_eq!(project_root(&logs), Some(canon.clone()));
        assert_eq!(project_root(root.path()), Some(canon));
        assert_eq!(project_root(&std::env::temp_dir().join("nada-aqui")), None);

        let future = logs.join("ainda-nao.log");
        assert_eq!(resolve(Some(&future)).unwrap().file, Some(future));
        assert!(resolve(Some(&root.path().join("nada"))).is_err());
    }

    #[test]
    fn scan_orders_laravel_first_then_newest_name() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "worker.log",
            "laravel-2026-12-11.log",
            "laravel.log",
            "laravel-2026-12-12.log",
            "notas.txt",
        ] {
            touch(&dir.path().join(name));
        }
        let names: Vec<_> = scan(dir.path())
            .unwrap()
            .iter()
            .map(|p| file_name(p))
            .collect();
        assert_eq!(
            names,
            [
                "laravel.log",
                "worker.log",
                "laravel-2026-12-12.log",
                "laravel-2026-12-11.log"
            ]
        );
    }

    #[test]
    fn plain_file_choice() {
        let dir = tempfile::tempdir().unwrap();
        let target = Target {
            dir: dir.path().to_path_buf(),
            file: None,
        };
        assert!(target.plain_file().is_err());
        touch(&dir.path().join("worker.log"));
        assert!(target.plain_file().unwrap().ends_with("worker.log"));
        touch(&dir.path().join("queue.log"));
        assert!(target.plain_file().is_err());
        touch(&dir.path().join("laravel.log"));
        assert!(target.plain_file().unwrap().ends_with("laravel.log"));
    }
}
