//! Estado do visualizador de um arquivo: quais entradas passam no filtro, qual está
//! selecionada e se a visão está seguindo o fim ou pausada.

use std::collections::VecDeque;

use crate::filter::Filter;
use crate::parser::LogEntry;

#[derive(Debug)]
pub struct ViewState {
    /// Números de sequência (ver `LogSource::entry`) das entradas que passam no filtro.
    pub visible: Vec<u64>,
    /// Posição em `visible` da entrada selecionada.
    pub selected: usize,
    /// Posição em `visible` da primeira entrada desenhada.
    pub anchor_top: usize,
    pub following: bool,
    /// Entradas que chegaram enquanto a visão estava pausada.
    pub new_while_paused: usize,
    /// Entradas mostradas no último desenho (tamanho do PgUp/PgDn).
    pub page_entries: usize,
    /// Para cada linha desenhada, a posição da entrada (clique do mouse).
    pub row_map: Vec<Option<usize>>,
    synced_upto: u64,
    filter_gen: Option<u64>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            visible: Vec::new(),
            selected: 0,
            anchor_top: 0,
            following: true,
            new_while_paused: 0,
            page_entries: 10,
            row_map: Vec::new(),
            synced_upto: 0,
            filter_gen: None,
        }
    }
}

impl ViewState {
    pub fn sync(
        &mut self,
        entries: &VecDeque<LogEntry>,
        dropped: u64,
        filter: &Filter,
        filter_gen: u64,
    ) {
        let end = dropped + entries.len() as u64;
        let entry = |seq: u64| &entries[(seq - dropped) as usize];

        if self.filter_gen != Some(filter_gen) {
            // Filtro mudou: recalcula tudo, tentando manter a mesma entrada selecionada.
            let old_seq = self.selected_seq();
            self.visible = (dropped..end)
                .filter(|&s| filter.matches(entry(s)))
                .collect();
            self.filter_gen = Some(filter_gen);
            self.synced_upto = end;
            self.new_while_paused = 0;
            if let Some(old) = old_seq.filter(|_| !self.following) {
                self.selected = self.visible.partition_point(|&s| s < old);
                self.anchor_top = self.selected;
            }
        } else {
            // Entradas descartadas pelo início (limite de memória).
            let removed = self.visible.partition_point(|&s| s < dropped);
            if removed > 0 {
                self.visible.drain(..removed);
                self.selected = self.selected.saturating_sub(removed);
                self.anchor_top = self.anchor_top.saturating_sub(removed);
            }
            // Entradas novas.
            for seq in self.synced_upto.max(dropped)..end {
                if filter.matches(entry(seq)) {
                    self.visible.push(seq);
                    if !self.following {
                        self.new_while_paused += 1;
                    }
                }
            }
            self.synced_upto = end;
        }
        self.clamp();
    }

    fn clamp(&mut self) {
        let last = self.visible.len().saturating_sub(1);
        if self.following {
            self.selected = last;
        }
        self.selected = self.selected.min(last);
        self.anchor_top = self.anchor_top.min(last);
    }

    pub fn selected_seq(&self) -> Option<u64> {
        self.visible.get(self.selected).copied()
    }

    pub fn up(&mut self, n: usize) {
        if self.visible.is_empty() {
            return;
        }
        let target = self.selected.saturating_sub(n);
        if target < self.selected || self.following {
            self.following = false;
        }
        self.selected = target;
    }

    pub fn down(&mut self, n: usize) {
        if self.visible.is_empty() {
            return;
        }
        self.selected = (self.selected + n).min(self.visible.len() - 1);
        if self.selected == self.visible.len() - 1 {
            self.end();
        }
    }

    pub fn home(&mut self) {
        self.following = false;
        self.selected = 0;
        self.anchor_top = 0;
    }

    /// Volta a seguir o fim do arquivo.
    pub fn end(&mut self) {
        self.following = true;
        self.new_while_paused = 0;
        self.clamp();
    }

    pub fn select(&mut self, pos: usize) {
        if pos + 1 >= self.visible.len() {
            self.end();
        } else {
            self.following = false;
            self.selected = pos;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{Level, parse_generic};
    use regex::Regex;

    fn entries(msgs: &[&str]) -> VecDeque<LogEntry> {
        msgs.iter().map(|m| parse_generic(m)).collect()
    }

    #[test]
    fn follows_pauses_and_counts_new() {
        let mut es = entries(&["a", "b", "c"]);
        let f = Filter::default();
        let mut v = ViewState::default();
        v.sync(&es, 0, &f, 0);
        assert_eq!((v.selected, v.following), (2, true));

        v.up(1);
        assert_eq!((v.selected, v.following), (1, false));

        es.push_back(parse_generic("d"));
        es.push_back(parse_generic("e"));
        v.sync(&es, 0, &f, 0);
        assert_eq!(
            (v.selected, v.new_while_paused),
            (1, 2),
            "pausado não se mexe"
        );

        v.end();
        assert_eq!((v.selected, v.following, v.new_while_paused), (4, true, 0));

        es.push_back(parse_generic("f"));
        v.sync(&es, 0, &f, 0);
        assert_eq!(v.selected, 5, "seguindo acompanha o fim");

        v.up(2);
        v.down(5);
        assert!(v.following, "descer até o fim volta a seguir");
    }

    #[test]
    fn filter_change_rebuilds_and_keeps_selection() {
        let es = entries(&["ERROR a", "INFO b", "ERROR c", "INFO d", "ERROR e"]);
        let mut v = ViewState::default();
        v.sync(&es, 0, &Filter::default(), 0);
        v.select(2); // "ERROR c"
        let errors = Filter {
            min_level: Some(Level::Error),
            grep: None,
        };
        v.sync(&es, 0, &errors, 1);
        assert_eq!(v.visible, [0, 2, 4]);
        assert_eq!(v.selected_seq(), Some(2));

        let grep = Filter {
            min_level: None,
            grep: Some(Regex::new("zzz").unwrap()),
        };
        v.sync(&es, 0, &grep, 2);
        assert!(v.visible.is_empty());
        v.up(1);
        v.down(1);
        assert_eq!(v.selected, 0);
    }

    #[test]
    fn dropped_entries_shift_positions() {
        let mut es = entries(&["a", "b", "c", "d"]);
        let f = Filter::default();
        let mut v = ViewState::default();
        v.sync(&es, 0, &f, 0);
        v.select(2); // "c"
        es.pop_front();
        es.pop_front();
        es.push_back(parse_generic("e"));
        v.sync(&es, 2, &f, 0);
        assert_eq!(v.visible, [2, 3, 4]);
        assert_eq!(v.selected_seq(), Some(2));
        assert_eq!(v.new_while_paused, 1);
    }
}
