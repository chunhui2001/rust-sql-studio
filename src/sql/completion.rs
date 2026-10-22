//! Cursor-context analysis for the SQL editor's completion: which word
//! is being typed, which tables (and aliases) the statement references,
//! and whether the cursor wants table names, the columns of one table,
//! or a bit of everything. Deliberately a lightweight scanner, not a
//! parser: string literals and comments are skipped, table references
//! come from the top-level FROM / JOIN / INTO / UPDATE clauses (no
//! subquery scoping).

/// One table referenced by the statement, with its alias if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRef {
    pub table: String,
    pub alias: Option<String>,
}

/// What the cursor position calls for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionScene {
    /// Right after `qualifier.` — only that table's columns.
    Qualified { qualifier: String },
    /// After FROM / JOIN / INTO / UPDATE (or a comma in a FROM list) —
    /// table names.
    Table,
    /// Anywhere else — columns of referenced tables, tables, keywords.
    General,
}

/// The identifier fragment being typed at `offset`, plus the qualifier
/// when it directly follows a dot (`t.col` → qualifier `t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentWord {
    /// Byte offset where the fragment starts.
    pub start: usize,
    pub prefix: String,
    pub qualifier: Option<String>,
}

fn is_ident_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// The word fragment ending at `offset` (which must be a char boundary).
pub fn current_word(text: &str, offset: usize) -> CurrentWord {
    let before = &text[..offset.min(text.len())];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, ch)| is_ident_char(*ch))
        .last()
        .map_or(offset, |(ix, _)| ix);
    let prefix = before[start..].to_string();
    // A dot directly before the fragment makes the word before it a qualifier.
    let qualifier = if start > 0 && before.as_bytes()[start - 1] == b'.' {
        let dot = start - 1;
        let qstart = before[..dot]
            .char_indices()
            .rev()
            .take_while(|(_, ch)| is_ident_char(*ch))
            .last()
            .map_or(dot, |(ix, _)| ix);
        let qualifier = &before[qstart..dot];
        (!qualifier.is_empty()).then(|| qualifier.to_string())
    } else {
        None
    };
    CurrentWord {
        start,
        prefix,
        qualifier,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Comma,
    Semicolon,
    OpenParen,
    CloseParen,
    Dot,
    Other,
}

/// Splits SQL into word/punctuation tokens, skipping whitespace, string
/// literals, quoted identifiers (kept as words without the quotes) and
/// comments.
fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        match ch {
            _ if ch.is_whitespace() => {}
            '-' if chars.peek().is_some_and(|(_, next)| *next == '-') => {
                for (_, next) in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek().is_some_and(|(_, next)| *next == '*') => {
                let mut prev = '\0';
                for (_, next) in chars.by_ref() {
                    if prev == '*' && next == '/' {
                        break;
                    }
                    prev = next;
                }
            }
            '\'' | '"' | '`' => {
                let quote = ch;
                let mut word = String::new();
                let mut closed = false;
                while let Some((_, next)) = chars.next() {
                    if next == quote {
                        // Doubled quote inside a string stays content.
                        if quote == '\'' && chars.peek().is_some_and(|(_, n)| *n == '\'') {
                            chars.next();
                            word.push(next);
                            continue;
                        }
                        closed = true;
                        break;
                    }
                    word.push(next);
                }
                // Only quoted identifiers count as words, not string literals.
                if quote != '\'' && closed && !word.is_empty() {
                    tokens.push(Token::Word(word));
                }
            }
            ',' => tokens.push(Token::Comma),
            ';' => tokens.push(Token::Semicolon),
            '(' => tokens.push(Token::OpenParen),
            ')' => tokens.push(Token::CloseParen),
            '.' => tokens.push(Token::Dot),
            _ if is_ident_char(ch) => {
                let mut word = String::from(ch);
                while let Some((_, next)) = chars.peek() {
                    if is_ident_char(*next) {
                        word.push(chars.next().unwrap().1);
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Word(word));
            }
            _ => tokens.push(Token::Other),
        }
    }
    tokens
}

fn word_is(token: &Token, keyword: &str) -> bool {
    matches!(token, Token::Word(word) if word.eq_ignore_ascii_case(keyword))
}

/// Words that end a table list or cannot be a table alias.
fn is_reserved(word: &str) -> bool {
    const RESERVED: &[&str] = &[
        "WHERE", "GROUP", "ORDER", "LIMIT", "OFFSET", "ON", "USING", "SET", "VALUES", "VALUE",
        "LEFT", "RIGHT", "INNER", "OUTER", "FULL", "CROSS", "NATURAL", "JOIN", "UNION",
        "INTERSECT", "EXCEPT", "HAVING", "WINDOW", "RETURNING", "AS", "SELECT", "INSERT",
        "UPDATE", "DELETE", "FROM", "INTO", "CREATE", "TABLE", "INDEX", "VIEW", "AND", "OR",
        "NOT", "NULL", "CASE", "WHEN", "THEN", "ELSE", "END", "DISTINCT", "ALL", "EXISTS",
        "BETWEEN", "LIKE", "IN", "IS", "ASC", "DESC",
    ];
    RESERVED.iter().any(|kw| word.eq_ignore_ascii_case(kw))
}

/// Parses a table list starting at token `ix` (the token right after
/// FROM): `name[.name] [[AS] alias]` entries separated by commas.
/// Returns the references found and where parsing stopped.
fn parse_table_list(tokens: &[Token], mut ix: usize) -> (Vec<TableRef>, usize) {
    let mut refs = Vec::new();
    'entries: loop {
        // Table name, possibly schema-qualified.
        let Some(Token::Word(name)) = tokens.get(ix) else {
            break;
        };
        if is_reserved(name) {
            break;
        }
        let mut table = name.clone();
        ix += 1;
        if tokens.get(ix) == Some(&Token::Dot) {
            if let Some(Token::Word(part)) = tokens.get(ix + 1) {
                table = part.clone();
                ix += 2;
            }
        }
        // Optional alias: AS name, or a bare non-reserved word.
        let mut alias = None;
        match tokens.get(ix) {
            Some(token) if word_is(token, "AS") => {
                if let Some(Token::Word(name)) = tokens.get(ix + 1) {
                    alias = Some(name.clone());
                    ix += 2;
                }
            }
            Some(Token::Word(name)) if !is_reserved(name) => {
                alias = Some(name.clone());
                ix += 1;
            }
            _ => {}
        }
        refs.push(TableRef { table, alias });
        if tokens.get(ix) == Some(&Token::Comma) {
            ix += 1;
            continue 'entries;
        }
        break;
    }
    (refs, ix)
}

/// Single-table expectation after JOIN / INTO / UPDATE.
fn parse_single_table(tokens: &[Token], ix: usize) -> (Vec<TableRef>, usize) {
    let (mut refs, next) = parse_table_list(tokens, ix);
    refs.truncate(1);
    (refs, next)
}

/// All tables referenced by FROM / JOIN / INTO / UPDATE clauses, with
/// aliases. Subqueries are not scoped: references inside parentheses are
/// collected too, which is harmless for column suggestions.
pub fn table_refs(text: &str) -> Vec<TableRef> {
    let tokens = tokenize(text);
    let mut refs: Vec<TableRef> = Vec::new();
    let mut ix = 0;
    while ix < tokens.len() {
        let token = &tokens[ix];
        let (found, next) = if word_is(token, "FROM") {
            parse_table_list(&tokens, ix + 1)
        } else if word_is(token, "JOIN") || word_is(token, "INTO") || word_is(token, "UPDATE") {
            parse_single_table(&tokens, ix + 1)
        } else {
            (Vec::new(), ix + 1)
        };
        for found_ref in found {
            if !refs.contains(&found_ref) {
                refs.push(found_ref);
            }
        }
        ix = next.max(ix + 1);
    }
    refs
}

/// Classifies what the cursor at `offset` should complete.
pub fn scene(text: &str, offset: usize) -> CompletionScene {
    let offset = offset.min(text.len());
    let word = current_word(text, offset);
    if let Some(qualifier) = word.qualifier {
        return CompletionScene::Qualified { qualifier };
    }
    // The significant token right before the fragment decides: a clause
    // keyword (or a comma inside a FROM list) means table names follow.
    let tokens = tokenize(&text[..word.start]);
    match tokens.last() {
        Some(token)
            if word_is(token, "FROM")
                || word_is(token, "JOIN")
                || word_is(token, "INTO")
                || word_is(token, "UPDATE") =>
        {
            CompletionScene::Table
        }
        Some(Token::Comma) => {
            // A comma is a table-list comma only when the nearest clause
            // keyword before it is FROM and no clause keyword followed.
            let clause = tokens.iter().rev().find_map(|token| match token {
                Token::Word(word) => {
                    let upper = word.to_uppercase();
                    matches!(
                        upper.as_str(),
                        "FROM" | "WHERE" | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "SET"
                            | "VALUES" | "SELECT" | "ON"
                    )
                    .then_some(upper)
                }
                _ => None,
            });
            if clause.as_deref() == Some("FROM") {
                CompletionScene::Table
            } else {
                CompletionScene::General
            }
        }
        _ => CompletionScene::General,
    }
}

/// Resolves a qualifier (alias or table name) to the table it stands
/// for; an unknown qualifier is treated as a table name itself.
pub fn resolve_table<'a>(refs: &'a [TableRef], qualifier: &'a str) -> &'a str {
    refs.iter()
        .find(|r| {
            r.alias
                .as_deref()
                .is_some_and(|alias| alias.eq_ignore_ascii_case(qualifier))
                || r.table.eq_ignore_ascii_case(qualifier)
        })
        .map(|r| r.table.as_str())
        .unwrap_or(qualifier)
}

/// Common SQL keywords offered alongside schema candidates.
pub const KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OFFSET", "JOIN",
    "LEFT JOIN", "INNER JOIN", "RIGHT JOIN", "ON", "AS", "AND", "OR", "NOT", "NULL", "IN", "IS",
    "LIKE", "BETWEEN", "EXISTS", "CASE", "WHEN", "THEN", "ELSE", "END", "DISTINCT", "COUNT",
    "SUM", "AVG", "MIN", "MAX", "INSERT INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE TABLE",
    "DROP TABLE", "ALTER TABLE", "PRIMARY KEY", "NOT NULL", "DEFAULT", "UNION", "ALL", "ASC",
    "DESC",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_word_finds_prefix_and_qualifier() {
        let word = current_word("SELECT u.na FROM users u", 11);
        assert_eq!(word.prefix, "na");
        assert_eq!(word.qualifier.as_deref(), Some("u"));
        assert_eq!(word.start, 9);

        let word = current_word("SELECT na", 9);
        assert_eq!(word.prefix, "na");
        assert_eq!(word.qualifier, None);
    }

    #[test]
    fn refs_cover_aliases_lists_and_joins() {
        let refs = table_refs(
            "SELECT * FROM shop.users u, orders AS o LEFT JOIN items i ON i.oid = o.id \
             WHERE u.id IN (SELECT id FROM vip)",
        );
        let pairs: Vec<(&str, Option<&str>)> = refs
            .iter()
            .map(|r| (r.table.as_str(), r.alias.as_deref()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("users", Some("u")),
                ("orders", Some("o")),
                ("items", Some("i")),
                ("vip", None),
            ]
        );
    }

    #[test]
    fn refs_skip_strings_and_comments() {
        let refs = table_refs("SELECT 'from fake' FROM real -- from nope\nWHERE x = 1");
        assert_eq!(refs.iter().map(|r| r.table.as_str()).collect::<Vec<_>>(), ["real"]);
    }

    #[test]
    fn scene_classifies_positions() {
        assert_eq!(scene("SELECT * FROM u", 15), CompletionScene::Table);
        assert_eq!(
            scene("SELECT * FROM users u WHERE u.", 30),
            CompletionScene::Qualified {
                qualifier: "u".to_string()
            }
        );
        assert_eq!(scene("SELECT * FROM a, b", 18), CompletionScene::Table);
        assert_eq!(scene("SELECT na FROM users", 8), CompletionScene::General);
        assert_eq!(scene("SELECT a, b FROM t", 9), CompletionScene::General);
    }

    #[test]
    fn resolve_prefers_alias_then_table() {
        let refs = table_refs("SELECT * FROM users u JOIN orders o ON o.uid = u.id");
        assert_eq!(resolve_table(&refs, "u"), "users");
        assert_eq!(resolve_table(&refs, "orders"), "orders");
        assert_eq!(resolve_table(&refs, "ghost"), "ghost");
    }
}
