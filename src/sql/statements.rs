use std::ops::Range;

/// Splits SQL text into statements on `;`, ignoring semicolons inside string
/// literals, quoted identifiers and comments.
///
/// Each range is a byte range starting at the statement's first
/// non-whitespace character and ending after its `;` (or at the last
/// non-whitespace character for an unterminated final statement).
pub fn split_statements(sql: &str) -> Vec<Range<usize>> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut start: Option<usize> = None;
    let mut last_non_ws = 0;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        start.get_or_insert(i);

        let next = bytes.get(i + 1).copied();
        i = match (b, next) {
            (b'-', Some(b'-')) | (b'#', _) => skip_until(bytes, i + 1, b"\n"),
            (b'/', Some(b'*')) => skip_until(bytes, i + 2, b"*/"),
            (b'\'' | b'"' | b'`', _) => skip_quoted(bytes, i + 1, b),
            (b';', _) => {
                statements.push(start.take().unwrap()..i + 1);
                i + 1
            }
            _ => i + 1,
        };
        last_non_ws = trim_end(bytes, i);
    }

    if let Some(start) = start {
        if last_non_ws > start {
            statements.push(start..last_non_ws);
        }
    }
    statements
}

/// Statements of `sql` worth sending to a database: those containing more than
/// comments and semicolons.
pub fn executable_statements(sql: &str) -> Vec<String> {
    executable_statement_ranges(sql)
        .into_iter()
        .map(|range| &sql[range])
        .map(str::to_string)
        .collect()
}

/// Byte ranges of statements worth sending to a database: those containing
/// more than comments and semicolons.
pub fn executable_statement_ranges(sql: &str) -> Vec<Range<usize>> {
    split_statements(sql)
        .into_iter()
        .filter(|range| has_code(sql[range.clone()].as_bytes()))
        .collect()
}

fn has_code(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        i = match (bytes[i], bytes.get(i + 1).copied()) {
            (b'-', Some(b'-')) | (b'#', _) => skip_until(bytes, i + 1, b"\n"),
            (b'/', Some(b'*')) => skip_until(bytes, i + 2, b"*/"),
            (b';', _) => i + 1,
            (b, _) if b.is_ascii_whitespace() => i + 1,
            _ => return true,
        };
    }
    false
}

/// Index of the statement containing `offset`, treating both ends as inside
/// so a caret right after the `;` still belongs to that statement.
pub fn statement_at(statements: &[Range<usize>], offset: usize) -> Option<usize> {
    statements
        .iter()
        .position(|range| range.start <= offset && offset <= range.end)
}

fn skip_until(bytes: &[u8], from: usize, end: &[u8]) -> usize {
    bytes[from.min(bytes.len())..]
        .windows(end.len())
        .position(|w| w == end)
        .map_or(bytes.len(), |p| from + p + end.len())
}

fn skip_quoted(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quote != b'`' => i += 2,
            b if b == quote => {
                // A doubled quote is an escaped quote, not the end.
                if bytes.get(i + 1) == Some(&quote) {
                    i += 2;
                } else {
                    return i + 1;
                }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

fn trim_end(bytes: &[u8], end: usize) -> usize {
    let end = end.min(bytes.len());
    bytes[..end]
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(0, |p| p + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str) -> Vec<&str> {
        split_statements(sql).into_iter().map(|r| &sql[r]).collect()
    }

    #[test]
    fn splits_on_semicolons() {
        let sql = "SELECT 1;\n\nSELECT 2\nFROM t;\n";
        assert_eq!(texts(sql), ["SELECT 1;", "SELECT 2\nFROM t;"]);
    }

    #[test]
    fn keeps_unterminated_last_statement() {
        assert_eq!(texts("SELECT 1;\nSELECT 2  \n"), ["SELECT 1;", "SELECT 2"]);
    }

    #[test]
    fn ignores_semicolons_in_strings_and_comments() {
        let sql = "SELECT ';', \"a;b\", `c;d` -- x;y\nFROM t /* ; */;\nSELECT 'it''s;';";
        assert_eq!(
            texts(sql),
            [
                "SELECT ';', \"a;b\", `c;d` -- x;y\nFROM t /* ; */;",
                "SELECT 'it''s;';"
            ]
        );
    }

    #[test]
    fn lone_semicolons_are_statements() {
        assert_eq!(texts(" ; ;SELECT 1"), [";", ";", "SELECT 1"]);
    }

    #[test]
    fn finds_statement_at_offset() {
        let sql = "SELECT 1;\n\nSELECT 2;";
        let stmts = split_statements(sql);
        assert_eq!(statement_at(&stmts, 0), Some(0));
        assert_eq!(statement_at(&stmts, 9), Some(0));
        assert_eq!(statement_at(&stmts, 10), None);
        assert_eq!(statement_at(&stmts, 14), Some(1));
    }

    #[test]
    fn executable_statements_skip_comment_only_ones() {
        let sql = "-- note\n;\n/* x */ ;\nSELECT 1; # tail\nSELECT '--';";
        assert_eq!(executable_statements(sql), ["SELECT 1;", "# tail\nSELECT '--';"]);
    }
}
