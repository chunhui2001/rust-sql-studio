//! Finds the table a simple query reads from, so its result rows can be edited.

#[derive(Debug, PartialEq, Eq)]
pub struct TableSource {
    /// `db` in `db.table` (MySQL) or the schema (PostgreSQL); unquoted.
    pub qualifier: Option<String>,
    pub table: String,
}

#[derive(Debug, PartialEq)]
enum Token {
    /// Unquoted identifiers and keywords, as written.
    Word(String),
    /// A `"quoted"` or `` `quoted` `` identifier, unescaped.
    Quoted(String),
    Punct(char),
}

fn tokenize(sql: &str) -> Vec<Token> {
    let chars: Vec<char> = sql.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
        } else if (c == '-' && next == Some('-')) || c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else if c == '\'' {
            i += 1;
            while i < chars.len() {
                match chars[i] {
                    '\\' => i += 2,
                    '\'' if chars.get(i + 1) == Some(&'\'') => i += 2,
                    '\'' => break,
                    _ => i += 1,
                }
            }
            i += 1;
            tokens.push(Token::Punct('\''));
        } else if c == '"' || c == '`' {
            let mut ident = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        ident.push(c);
                        i += 2;
                        continue;
                    }
                    break;
                }
                ident.push(chars[i]);
                i += 1;
            }
            i += 1;
            tokens.push(Token::Quoted(ident));
        } else if c.is_alphanumeric() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$') {
                i += 1;
            }
            tokens.push(Token::Word(chars[start..i].iter().collect()));
        } else {
            tokens.push(Token::Punct(c));
            i += 1;
        }
    }
    tokens
}

fn is_keyword(token: &Token, keyword: &str) -> bool {
    matches!(token, Token::Word(w) if w.eq_ignore_ascii_case(keyword))
}

fn ident(token: Option<&Token>) -> Option<String> {
    match token? {
        Token::Word(w) => Some(w.clone()),
        Token::Quoted(q) => Some(q.clone()),
        Token::Punct(_) => None,
    }
}

/// Words that may follow the table in a query we can still map rows back from.
const TAIL: [&str; 5] = ["where", "order", "limit", "offset", "for"];

/// `SELECT … FROM [qualifier.]table [[AS] alias] [WHERE|ORDER BY|LIMIT …]` with no
/// joins, unions, grouping or DISTINCT; anything else returns `None`.
pub fn single_table_source(sql: &str) -> Option<TableSource> {
    let tokens = tokenize(sql);
    let mut tokens = tokens.as_slice();
    while let [Token::Punct(';'), rest @ ..] = tokens {
        tokens = rest;
    }
    if !is_keyword(tokens.first()?, "select") {
        return None;
    }
    const REJECT: [&str; 8] = [
        "join", "union", "intersect", "except", "group", "distinct", "having", "with",
    ];
    if tokens
        .iter()
        .any(|t| REJECT.iter().any(|k| is_keyword(t, k)))
    {
        return None;
    }

    let mut depth = 0i32;
    let mut from = None;
    for (ix, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('(') => depth += 1,
            Token::Punct(')') => depth -= 1,
            _ if depth == 0 && is_keyword(token, "from") => {
                from = Some(ix);
                break;
            }
            _ => {}
        }
    }
    let rest = &tokens[from? + 1..];

    let first = ident(rest.first())?;
    let (qualifier, table, mut rest) = match rest.get(1) {
        Some(Token::Punct('.')) => (Some(first), ident(rest.get(2))?, &rest[3..]),
        _ => (None, first, &rest[1..]),
    };
    if rest.first().is_some_and(|t| is_keyword(t, "as")) {
        rest = &rest[1..];
        ident(rest.first())?;
        rest = &rest[1..];
    } else if let Some(Token::Word(w)) = rest.first()
        && !TAIL.iter().any(|k| w.eq_ignore_ascii_case(k))
    {
        rest = &rest[1..];
    } else if let Some(Token::Quoted(_)) = rest.first() {
        rest = &rest[1..];
    }
    let ends_cleanly = match rest.first() {
        None | Some(Token::Punct(';')) => true,
        Some(Token::Word(w)) => TAIL.iter().any(|k| w.eq_ignore_ascii_case(k)),
        _ => false,
    };
    // A trailing `;` must end the query; a second statement makes the source ambiguous.
    let single = !rest
        .iter()
        .skip_while(|t| **t != Token::Punct(';'))
        .any(|t| *t != Token::Punct(';'));
    (ends_cleanly && single).then_some(TableSource { qualifier, table })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(sql: &str) -> Option<(Option<String>, String)> {
        single_table_source(sql).map(|s| (s.qualifier, s.table))
    }

    #[test]
    fn finds_simple_sources() {
        assert_eq!(source("select * from users"), Some((None, "users".into())));
        assert_eq!(
            source("SELECT * FROM `shop`.`or``ders` LIMIT 200;"),
            Some((Some("shop".into()), "or`ders".into()))
        );
        assert_eq!(
            source("SELECT id, (SELECT 1 FROM x) AS y FROM \"auth\".\"user\" u WHERE id > 1 ORDER BY id"),
            Some((Some("auth".into()), "user".into()))
        );
        assert_eq!(
            source("-- note\nSELECT * FROM t AS a WHERE name = 'from x join y'"),
            Some((None, "t".into()))
        );
    }

    #[test]
    fn rejects_queries_rows_cannot_map_back_from() {
        for sql in [
            "SELECT * FROM a JOIN b ON a.id = b.id",
            "SELECT * FROM a, b",
            "SELECT DISTINCT name FROM t",
            "SELECT name, count(*) FROM t GROUP BY name",
            "SELECT * FROM a UNION SELECT * FROM b",
            "SELECT * FROM (SELECT * FROM t) s",
            "SELECT 1",
            "UPDATE t SET a = 1",
            "SELECT * FROM t; SELECT * FROM u",
        ] {
            assert_eq!(single_table_source(sql), None, "{sql}");
        }
    }
}
