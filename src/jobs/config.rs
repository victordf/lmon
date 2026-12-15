//! Escolhas salvas por projeto (hoje: o container Docker), em
//! `~/.config/lmon/projects.json` (`%APPDATA%\lmon\projects.json` no Windows).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedContainer {
    /// Nome do container (o ID muda quando o container é recriado).
    pub container: String,
    pub workdir: String,
}

#[derive(Debug, Default)]
pub struct Config {
    path: Option<PathBuf>,
    projects: BTreeMap<String, SavedContainer>,
}

impl Config {
    /// Lê o arquivo padrão; arquivo ausente ou inválido = configuração vazia.
    pub fn load_default() -> Self {
        Self::load(default_path())
    }

    pub fn load(path: Option<PathBuf>) -> Self {
        let projects = path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self { path, projects }
    }

    pub fn container_for(&self, root: &Path) -> Option<&SavedContainer> {
        self.projects.get(&key(root))
    }

    pub fn set_container(&mut self, root: &Path, saved: SavedContainer) -> io::Result<()> {
        self.projects.insert(key(root), saved);
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(&self.projects).map_err(io::Error::other)?;
        fs::write(path, text + "\n")
    }
}

fn key(root: &Path) -> String {
    root.display().to_string()
}

fn default_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("lmon").join("projects.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_by_project() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/projects.json");
        let root = Path::new("/home/ana/loja");

        let mut cfg = Config::load(Some(path.clone()));
        assert_eq!(cfg.container_for(root), None);
        let saved = SavedContainer {
            container: "loja-app-1".into(),
            workdir: "/var/www/html".into(),
        };
        cfg.set_container(root, saved.clone()).unwrap();

        let cfg = Config::load(Some(path.clone()));
        assert_eq!(cfg.container_for(root), Some(&saved));
        assert_eq!(cfg.container_for(Path::new("/outro")), None);

        fs::write(&path, "lixo").unwrap();
        assert_eq!(Config::load(Some(path)).container_for(root), None);
    }
}
