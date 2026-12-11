//! Junta linhas físicas em entradas lógicas: uma linha `[YYYY-MM-DD ...` abre
//! uma entrada; as linhas seguintes (stack trace) são anexadas a ela.

use crate::parser::{LogEntry, is_entry_start, parse_entry, parse_generic};

#[derive(Default)]
pub struct Grouper {
    pending: Option<Vec<String>>,
}

impl Grouper {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recebe uma linha e devolve as entradas que ficaram completas.
    pub fn push(&mut self, line: &str) -> Vec<LogEntry> {
        let line = line.trim_end_matches('\r');
        let mut done = Vec::new();

        if is_entry_start(line) {
            done.extend(self.flush());
            self.pending = Some(vec![line.to_string()]);
        } else if let Some(pending) = self.pending.as_mut() {
            if !line.trim().is_empty() {
                pending.push(line.to_string());
            }
        } else if !line.trim().is_empty() {
            done.push(parse_generic(line));
        }
        done
    }

    /// Emite a entrada em aberto (fim do arquivo ou tempo sem novas linhas).
    pub fn flush(&mut self) -> Option<LogEntry> {
        self.pending.take().map(|lines| parse_entry(&lines))
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// Agrupa um bloco de texto completo (usado na leitura inicial).
pub fn group_all(text: &str) -> Vec<LogEntry> {
    let mut grouper = Grouper::new();
    let mut entries: Vec<LogEntry> = text.lines().flat_map(|l| grouper.push(l)).collect();
    entries.extend(grouper.flush());
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Level;

    #[test]
    fn groups_stack_trace_into_previous_entry() {
        let text = "[2026-12-11 10:00:00] local.ERROR: boom {\"exception\":\"[object] (Exception(code: 0): boom at /a.php:1)\n\
                    [stacktrace]\n#0 /a.php(1): x()\n#1 {main}\n\"} \n\
                    [2026-12-11 10:00:01] local.INFO: depois";
        let entries = group_all(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].level, Level::Error);
        assert_eq!(entries[0].trace.len(), 2);
        assert_eq!(entries[1].message, "depois");
    }

    #[test]
    fn generic_lines_are_separate_entries() {
        let entries = group_all("linha 1 error\n\nlinha 2 info\r\n");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].level, Level::Error);
        assert_eq!(entries[1].message, "linha 2 info");
    }

    #[test]
    fn pending_entry_waits_for_flush() {
        let mut g = Grouper::new();
        assert!(g.push("[2026-12-11 10:00:00] local.INFO: a").is_empty());
        assert!(g.has_pending());
        assert_eq!(g.push("[2026-12-11 10:00:01] local.INFO: b").len(), 1);
        assert_eq!(g.flush().unwrap().message, "b");
        assert!(!g.has_pending());
    }
}
