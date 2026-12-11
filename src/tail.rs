//! Leitura inicial: as últimas N entradas, lendo o arquivo de trás para frente
//! em blocos, sem carregar o arquivo inteiro na memória.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use crate::filter::Filter;
use crate::grouper::group_all;
use crate::parser::{LogEntry, is_entry_start};

const CHUNK: u64 = 8 * 1024;
/// Se tantas linhas forem lidas sem achar um cabeçalho Laravel, o arquivo é tratado
/// como log genérico (1 linha = 1 entrada).
const GENERIC_SCAN_LINES: usize = 5000;

/// Devolve as últimas `n` entradas que passam no filtro e o offset do fim do arquivo,
/// de onde o follower deve continuar.
pub fn read_initial(
    file: &mut File,
    n: usize,
    filter: &Filter,
) -> io::Result<(Vec<LogEntry>, u64)> {
    let len = file.metadata()?.len();
    if n == 0 {
        return Ok((Vec::new(), len));
    }

    // Com filtro, N entradas do fim podem não bastar: amplia a janela até achar N
    // entradas que passem no filtro ou chegar ao início do arquivo.
    let mut want = n;
    loop {
        let start = find_start(file, len, want)?;
        let text = read_range(file, start, len)?;
        let entries: Vec<LogEntry> = group_all(&text)
            .into_iter()
            .filter(|e| filter.matches(e))
            .collect();
        if entries.len() >= n || start == 0 {
            let skip = entries.len().saturating_sub(n);
            return Ok((entries.into_iter().skip(skip).collect(), len));
        }
        want = want.saturating_mul(4);
    }
}

/// Offset onde começam as últimas `entries` entradas.
fn find_start(file: &mut File, len: u64, entries: usize) -> io::Result<u64> {
    let mut pos = len;
    let mut carry: Vec<u8> = Vec::new();
    let mut headers = 0;
    let mut nonblank = 0;
    let mut nth_line_offset = 0;

    // Avalia uma linha completa (do fim para o início). Some(offset) = encontrou o início.
    let mut visit = |line: &[u8], offset: u64| -> Option<u64> {
        if line.iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        nonblank += 1;
        if nonblank == entries {
            nth_line_offset = offset;
        }
        let prefix = String::from_utf8_lossy(&line[..line.len().min(32)]);
        if is_entry_start(&prefix) {
            headers += 1;
            if headers == entries {
                return Some(offset);
            }
        }
        if headers == 0 && nonblank >= entries.max(GENERIC_SCAN_LINES) {
            return Some(nth_line_offset);
        }
        None
    };

    while pos > 0 {
        let size = CHUNK.min(pos);
        pos -= size;
        let mut buf = vec![0u8; size as usize];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut buf)?;
        buf.extend_from_slice(&carry);

        let mut end = buf.len();
        while let Some(nl) = buf[..end].iter().rposition(|&b| b == b'\n') {
            if let Some(found) = visit(&buf[nl + 1..end], pos + nl as u64 + 1) {
                return Ok(found);
            }
            end = nl;
        }
        buf.truncate(end);
        carry = buf;
    }
    // O que sobrou é a primeira linha do arquivo.
    Ok(visit(&carry, 0).unwrap_or(0))
}

fn read_range(file: &mut File, start: u64, end: u64) -> io::Result<String> {
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((end - start) as usize);
    file.take(end - start).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Level;
    use std::io::Write;

    fn file_with(content: &str) -> File {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f
    }

    fn laravel_log(count: usize) -> String {
        let mut s = String::new();
        for i in 0..count {
            let level = if i % 10 == 0 { "ERROR" } else { "INFO" };
            s += &format!(
                "[2026-12-11 10:00:00] local.{level}: msg {i} {{\"exception\":\"[object] (E(code: 0): x at /a.php:1)\n[stacktrace]\n"
            );
            for f in 0..50 {
                s += &format!("#{f} /var/www/vendor/x.php({f}): y()\n");
            }
            s += "\"} \n";
        }
        s
    }

    #[test]
    fn last_n_entries_with_stack_traces() {
        let mut f = file_with(&laravel_log(100));
        let (entries, end) = read_initial(&mut f, 3, &Filter::default()).unwrap();
        let msgs: Vec<_> = entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(msgs, ["msg 97", "msg 98", "msg 99"]);
        assert_eq!(entries[0].trace.len(), 50);
        assert_eq!(end, f.metadata().unwrap().len());
    }

    #[test]
    fn widens_window_when_filtering() {
        let mut f = file_with(&laravel_log(100));
        let filter = Filter {
            min_level: Some(Level::Error),
            grep: None,
        };
        let (entries, _) = read_initial(&mut f, 3, &filter).unwrap();
        let msgs: Vec<_> = entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(msgs, ["msg 70", "msg 80", "msg 90"]);
    }

    #[test]
    fn generic_and_small_files() {
        let mut f = file_with("a\nb\nc\nd");
        let (entries, _) = read_initial(&mut f, 2, &Filter::default()).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|e| e.message.as_str())
                .collect::<Vec<_>>(),
            ["c", "d"]
        );

        let mut f = file_with("[2026-12-11 10:00:00] local.INFO: único\n");
        let (entries, _) = read_initial(&mut f, 20, &Filter::default()).unwrap();
        assert_eq!(entries.len(), 1);

        let mut f = file_with("");
        assert!(
            read_initial(&mut f, 20, &Filter::default())
                .unwrap()
                .0
                .is_empty()
        );
    }
}
