//! Quebra uma `Line` em várias linhas de no máximo `width` colunas, mantendo os estilos.

use std::mem::take;

use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

/// As linhas de continuação herdam a indentação da original + 2 espaços
/// (limitado a metade da largura), para o stack trace continuar legível.
pub fn wrap_line(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    if width == 0 || line.width() <= width {
        return vec![line.clone()];
    }
    let leading = line
        .spans
        .iter()
        .flat_map(|s| s.content.chars())
        .take_while(|c| *c == ' ')
        .count();
    let hang = (leading + 2).min(width / 2);

    let mut rows = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut row_width = 0;

    for span in &line.spans {
        let mut buf = String::new();
        for ch in span.content.chars() {
            let ch = if ch == '\t' { ' ' } else { ch };
            let w = ch.width().unwrap_or(0);
            if row_width + w > width && row_width > hang {
                if !buf.is_empty() {
                    row.push(Span::styled(take(&mut buf), span.style));
                }
                rows.push(Line::from(take(&mut row)).style(line.style));
                row.push(Span::raw(" ".repeat(hang)));
                row_width = hang;
            }
            buf.push(ch);
            row_width += w;
        }
        if !buf.is_empty() {
            row.push(Span::styled(buf, span.style));
        }
    }
    if !row.is_empty() {
        rows.push(Line::from(row).style(line.style));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::{Color, Style};

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn keeps_short_lines() {
        let l = Line::from("curta");
        assert_eq!(wrap_line(&l, 10), vec![l]);
    }

    #[test]
    fn wraps_with_hanging_indent_and_keeps_styles() {
        let red = Style::new().fg(Color::Red);
        let l = Line::from(vec![Span::raw("abc"), Span::styled("defgh", red)]);
        let rows = wrap_line(&l, 4);
        assert_eq!(
            rows.iter().map(text).collect::<Vec<_>>(),
            ["abcd", "  ef", "  gh"]
        );
        assert_eq!(rows[0].spans[1].style, red);
        assert_eq!(rows[1].spans[1].style, red);
    }

    #[test]
    fn continuation_follows_original_indent() {
        let rows = wrap_line(&Line::from("    #0 /var/www/vendor/x.php"), 16);
        assert_eq!(
            rows.iter().map(text).collect::<Vec<_>>(),
            ["    #0 /var/www/", "      vendor/x.p", "      hp"]
        );
    }

    #[test]
    fn wide_chars_count_two_columns() {
        let rows = wrap_line(&Line::from("日本語テ"), 4);
        assert_eq!(
            rows.iter().map(text).collect::<Vec<_>>(),
            ["日本", "  語", "  テ"]
        );
    }
}
