//! Filtros de nível mínimo e regex.

use regex::Regex;

use crate::parser::{Level, LogEntry};

#[derive(Default)]
pub struct Filter {
    pub min_level: Option<Level>,
    pub grep: Option<Regex>,
}

impl Filter {
    pub fn matches(&self, entry: &LogEntry) -> bool {
        if let Some(min) = self.min_level
            && (entry.level == Level::Unknown || entry.level < min)
        {
            return false;
        }
        match &self.grep {
            Some(re) => re.is_match(&entry.raw),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_generic;

    #[test]
    fn filters_by_level_and_regex() {
        let f = Filter {
            min_level: Some(Level::Warning),
            grep: Some(Regex::new("(?i)pagamento").unwrap()),
        };
        assert!(f.matches(&parse_generic("ERROR Pagamento recusado")));
        assert!(!f.matches(&parse_generic("ERROR login falhou")));
        assert!(!f.matches(&parse_generic("INFO pagamento ok")));
        assert!(!f.matches(&parse_generic("pagamento sem nivel")));
        assert!(Filter::default().matches(&parse_generic("pagamento sem nivel")));
    }
}
