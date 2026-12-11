//! Acompanha o arquivo a partir de um offset, detectando truncamento,
//! rotação (identidade nova: inode no Unix, índice NTFS no Windows) e
//! remoção/recriação do arquivo.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum Notice {
    Truncated,
    Rotated,
    Missing,
    Created,
}

impl Notice {
    pub fn message(&self) -> &'static str {
        match self {
            Notice::Truncated => "arquivo truncado, lendo do início",
            Notice::Rotated => "arquivo rotacionado, reabrindo",
            Notice::Missing => "arquivo removido, aguardando ele voltar",
            Notice::Created => "arquivo criado",
        }
    }
}

/// Não mantém o arquivo aberto entre as leituras: abre, lê o que cresceu e fecha.
/// Assim o Windows consegue apagar/rotacionar os logs enquanto o lmon roda
/// (um handle aberto deixaria o arquivo em "exclusão pendente").
pub struct Follower {
    path: PathBuf,
    exists: bool,
    /// Identidade do arquivo acompanhado (detecta rotação).
    id: Option<u64>,
    offset: u64,
    /// Bytes de uma linha ainda sem `\n`.
    partial: Vec<u8>,
}

impl Follower {
    /// `file` = arquivo já aberto (None se ainda não existe), usado só para a identidade;
    /// `offset` = onde a leitura inicial parou.
    pub fn new(path: PathBuf, file: Option<File>, offset: u64) -> io::Result<Self> {
        Ok(Self {
            path,
            exists: file.is_some(),
            id: file.as_ref().and_then(id_of_file),
            offset,
            partial: Vec::new(),
        })
    }

    /// Bytes já lidos (≈ tamanho do arquivo).
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Verifica o arquivo e devolve as linhas completas novas e, se houver, um aviso.
    pub fn poll(&mut self) -> io::Result<(Vec<String>, Option<Notice>)> {
        let meta = match fs::metadata(&self.path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let notice = self.exists.then_some(Notice::Missing);
                self.exists = false;
                self.reset();
                return Ok((Vec::new(), notice));
            }
            Err(e) => return Err(e),
        };

        let mut notice = None;
        let id = id_of_path(&self.path, &meta);
        if !self.exists {
            self.exists = true;
            self.id = id;
            self.reset();
            notice = Some(Notice::Created);
        } else if id.is_some() && id != self.id {
            // Sem identidade legível (ex.: arquivo sendo apagado no Windows), não decide nada.
            self.id = id;
            self.reset();
            notice = Some(Notice::Rotated);
        } else if meta.len() < self.offset {
            self.reset();
            notice = Some(Notice::Truncated);
        }

        let mut lines = Vec::new();
        if meta.len() > self.offset {
            let mut file = match File::open(&self.path) {
                Ok(f) => f,
                // Removido entre o stat e o open: o próximo poll avisa.
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((lines, notice)),
                Err(e) => return Err(e),
            };
            file.seek(SeekFrom::Start(self.offset))?;
            let mut buf = Vec::new();
            let read = file.read_to_end(&mut buf)?;
            self.offset += read as u64;
            self.partial.extend_from_slice(&buf);

            if let Some(last_nl) = self.partial.iter().rposition(|&b| b == b'\n') {
                let rest = self.partial.split_off(last_nl + 1);
                let complete = std::mem::replace(&mut self.partial, rest);
                lines = String::from_utf8_lossy(&complete)
                    .lines()
                    .map(|l| l.trim_end_matches('\r').to_string())
                    .collect();
            }
        }
        Ok((lines, notice))
    }

    fn reset(&mut self) {
        self.offset = 0;
        self.partial.clear();
    }
}

#[cfg(unix)]
fn id_of_file(file: &File) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    file.metadata().ok().map(|m| m.ino())
}

#[cfg(unix)]
fn id_of_path(_path: &Path, meta: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.ino())
}

/// Índice do arquivo no volume (o "inode" do NTFS). A data de criação não serve:
/// o NTFS a reaproveita (file tunneling) quando um arquivo é recriado com o mesmo nome.
#[cfg(windows)]
fn id_of_file(file: &File) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // SAFETY: o handle é válido enquanto `file` existir; a struct é só de saída.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0 {
            return None;
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Some(index ^ (u64::from(info.dwVolumeSerialNumber) << 32))
    }
}

#[cfg(windows)]
fn id_of_path(path: &Path, _meta: &fs::Metadata) -> Option<u64> {
    File::open(path).ok().as_ref().and_then(id_of_file)
}

#[cfg(not(any(unix, windows)))]
fn id_of_file(_file: &File) -> Option<u64> {
    None
}

#[cfg(not(any(unix, windows)))]
fn id_of_path(_path: &Path, _meta: &fs::Metadata) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;

    fn append(path: &PathBuf, text: &str) {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    #[test]
    fn follows_appends_truncation_and_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        append(&path, "velha\n");
        let file = File::open(&path).unwrap();
        let mut f = Follower::new(path.clone(), Some(file), 6).unwrap();

        assert_eq!(f.poll().unwrap(), (vec![], None));

        append(&path, "nova 1\nparci");
        assert_eq!(f.poll().unwrap(), (vec!["nova 1".to_string()], None));
        append(&path, "al\n");
        assert_eq!(f.poll().unwrap(), (vec!["parcial".to_string()], None));

        fs::write(&path, "x\n").unwrap();
        assert_eq!(
            f.poll().unwrap(),
            (vec!["x".to_string()], Some(Notice::Truncated))
        );

        fs::rename(&path, dir.path().join("app.log.1")).unwrap();
        assert_eq!(f.poll().unwrap(), (vec![], Some(Notice::Missing)));
        append(&path, "recriado\n");
        assert_eq!(
            f.poll().unwrap(),
            (vec!["recriado".to_string()], Some(Notice::Created))
        );

        // Rotação sem intervalo: arquivo novo (inode diferente) já no lugar.
        fs::rename(&path, dir.path().join("app.log.2")).unwrap();
        append(&path, "rotacionado bem grande\n");
        assert_eq!(
            f.poll().unwrap(),
            (
                vec!["rotacionado bem grande".to_string()],
                Some(Notice::Rotated)
            )
        );
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;

    #[test]
    fn identity_changes_when_file_is_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        fs::write(&path, "x").unwrap();
        let first = File::open(&path).unwrap();
        let id = id_of_file(&first);
        assert!(id.is_some());
        assert_eq!(id_of_path(&path, &fs::metadata(&path).unwrap()), id);

        // Rotação: o arquivo antigo é renomeado e outro é criado com o mesmo nome.
        fs::rename(&path, dir.path().join("a.log.1")).unwrap();
        fs::write(&path, "y").unwrap();
        let new_id = id_of_path(&path, &fs::metadata(&path).unwrap());
        assert!(new_id.is_some());
        assert_ne!(new_id, id);
    }
}
