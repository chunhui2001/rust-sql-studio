//! Append column-filter conditions to the query that produced a result set.

use super::Dialect;
use super::row_update::literal;
use super::templates::quote_ident;

/// Direction for a rebuilt `ORDER BY` clause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderDir {
    Asc,
    Desc,
}

/// Comparison operator chosen next to a column filter box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterOperator {
    Eq,
    Gt,
    Lt,
    Le,
    Ge,
    In,
    #[default]
    Like,
    Between,
}

impl FilterOperator {
    /// Dropdown labels, in display order.
    pub const LABELS: [&'static str; 8] = ["=", ">", "<", "<=", ">=", "in", "like", "between"];

    pub fn from_label(label: &str) -> Self {
        match label {
            "=" => Self::Eq,
            ">" => Self::Gt,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">=" => Self::Ge,
            "in" => Self::In,
            "between" => Self::Between,
            _ => Self::Like,
        }
    }

    /// Comma-separated parts of `raw`, trimmed with empties dropped.
    pub fn parts(raw: &str) -> Vec<&str> {
        raw.split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect()
    }
}

/// Escape `\`, `%`, and `_` so they are literal in a `LIKE` pattern.
fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// One column's WHERE condition for `operator`, or `None` when the value
/// cannot form one (e.g. `between` without exactly two comma parts).
fn condition(kind: Dialect, column: &str, operator: FilterOperator, value: &str) -> Option<String> {
    let column = quote_ident(kind, column);
    let lit = |v: &str| literal(kind, Some(v));
    Some(match operator {
        FilterOperator::Eq => format!("{column} = {}", lit(value)),
        FilterOperator::Gt => format!("{column} > {}", lit(value)),
        FilterOperator::Lt => format!("{column} < {}", lit(value)),
        FilterOperator::Le => format!("{column} <= {}", lit(value)),
        FilterOperator::Ge => format!("{column} >= {}", lit(value)),
        FilterOperator::Like => {
            let pattern = format!("%{}%", escape_like(value));
            format!("{column} LIKE {}", lit(&pattern))
        }
        FilterOperator::In => {
            let parts = FilterOperator::parts(value);
            if parts.is_empty() {
                return None;
            }
            let items: Vec<String> = parts.iter().map(|part| lit(part)).collect();
            format!("{column} IN ({})", items.join(", "))
        }
        FilterOperator::Between => {
            let parts = FilterOperator::parts(value);
            if parts.len() != 2 {
                return None;
            }
            format!("{column} BETWEEN {} AND {}", lit(parts[0]), lit(parts[1]))
        }
    })
}

/// Words at paren depth zero as `(start, end, lowercased)`, skipping string
/// literals, quoted identifiers, and comments.
fn top_level_words(sql: &str) -> Vec<(usize, usize, String)> {
    let chars: Vec<(usize, char)> = sql.char_indices().collect();
    let mut words = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < chars.len() {
        let (byte, c) = chars[i];
        let next = chars.get(i + 1).map(|(_, c)| *c);
        if c == '\'' || c == '"' || c == '`' {
            i += 1;
            while i < chars.len() {
                let ch = chars[i].1;
                if ch == '\\' && c == '\'' {
                    i += 2;
                } else if ch == c && chars.get(i + 1).map(|(_, n)| *n) == Some(c) {
                    i += 2;
                } else if ch == c {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
        } else if (c == '-' && next == Some('-')) || c == '#' {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len()
                && !(chars[i].1 == '*' && chars.get(i + 1).map(|(_, n)| *n) == Some('/'))
            {
                i += 1;
            }
            i += 2;
        } else if c == '(' {
            depth += 1;
            i += 1;
        } else if c == ')' {
            depth -= 1;
            i += 1;
        } else if c.is_alphanumeric() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len()
                && (chars[i].1.is_alphanumeric() || chars[i].1 == '_' || chars[i].1 == '$')
            {
                i += 1;
            }
            if depth == 0 {
                let end = chars[i - 1].0 + chars[i - 1].1.len_utf8();
                let word: String = chars[start..i].iter().map(|(_, ch)| *ch).collect();
                words.push((byte, end, word.to_lowercase()));
            }
        } else {
            i += 1;
        }
    }
    words
}

/// The base query with the header filter conditions appended: an existing
/// top-level WHERE gains `AND (…)`, otherwise a WHERE is inserted before
/// ORDER BY / LIMIT. A header sort replaces the base ORDER BY; a missing
/// LIMIT gains `LIMIT 200`. Starting from the base query every time keeps
/// repeated filtering from stacking conditions.
pub fn filtered_query_sql(
    kind: Dialect,
    base_query: &str,
    filters: &[(String, FilterOperator, String)],
    order: Option<(&str, OrderDir)>,
) -> String {
    let parts: Vec<String> = filters
        .iter()
        .filter_map(|(column, operator, value)| condition(kind, column, *operator, value))
        .collect();
    let conds = (!parts.is_empty()).then(|| parts.join(" AND "));

    let mut core = base_query.trim();
    while let Some(stripped) = core.strip_suffix(';') {
        core = stripped.trim_end();
    }
    let words = top_level_words(core);
    let find = |keyword: &str| {
        words
            .iter()
            .find(|(_, _, word)| word == keyword)
            .map(|(start, end, _)| (*start, *end))
    };
    let boundary_after = |pos: usize| {
        words
            .iter()
            .filter(|(start, _, word)| {
                *start > pos && ["where", "order", "limit", "offset", "for"].contains(&word.as_str())
            })
            .map(|(start, _, _)| *start)
            .min()
            .unwrap_or(core.len())
    };

    let where_kw = find("where");
    let order_kw = find("order");
    let tail_start = ["limit", "offset", "for"]
        .iter()
        .filter_map(|keyword| find(keyword))
        .map(|(start, _)| start)
        .min();

    let head_end = [where_kw, order_kw]
        .iter()
        .flatten()
        .map(|(start, _)| *start)
        .chain(tail_start)
        .min()
        .unwrap_or(core.len());
    let head = core[..head_end].trim_end();

    let base_where = where_kw.map(|(_, end)| core[end..boundary_after(end)].trim());
    let base_order = order_kw.map(|(start, _)| core[start..boundary_after(start)].trim());
    let tail = tail_start.map(|start| core[start..].trim());

    let mut out = head.to_string();
    match (base_where, &conds) {
        (Some(existing), Some(conds)) if !existing.is_empty() => {
            out.push_str(&format!(" WHERE {existing} AND ({conds})"));
        }
        (Some(existing), _) if !existing.is_empty() => {
            out.push_str(&format!(" WHERE {existing}"));
        }
        (_, Some(conds)) => out.push_str(&format!(" WHERE {conds}")),
        _ => {}
    }
    match order {
        Some((column, dir)) => {
            let dir = match dir {
                OrderDir::Asc => "ASC",
                OrderDir::Desc => "DESC",
            };
            out.push_str(&format!(" ORDER BY {} {dir}", quote_ident(kind, column)));
        }
        None => {
            if let Some(base_order) = base_order {
                out.push_str(&format!(" {base_order}"));
            }
        }
    }
    match tail {
        Some(tail) if find("limit").is_some() => out.push_str(&format!(" {tail}")),
        Some(tail) => out.push_str(&format!(" LIMIT 200 {tail}")),
        None => out.push_str(" LIMIT 200"),
    }
    out.push(';');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_like_where_for_mysql() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM `kun_arko`.`up_fiat_deposit_order` LIMIT 200;",
            &[
                ("kun_event_id".into(), FilterOperator::Like, "13".into()),
                ("kun_order_id".into(), FilterOperator::Like, "77".into()),
            ],
            None,
        );
        assert_eq!(
            sql,
            "SELECT * FROM `kun_arko`.`up_fiat_deposit_order` WHERE `kun_event_id` LIKE '%13%' AND `kun_order_id` LIKE '%77%' LIMIT 200;"
        );
    }

    #[test]
    fn builds_operator_conditions() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM `db`.`t` LIMIT 200;",
            &[
                ("a".into(), FilterOperator::Eq, "x".into()),
                ("b".into(), FilterOperator::Gt, "3".into()),
                ("c".into(), FilterOperator::Le, "9".into()),
                ("d".into(), FilterOperator::In, "1, 2,3".into()),
                ("e".into(), FilterOperator::Between, "1, 10".into()),
            ],
            None,
        );
        assert_eq!(
            sql,
            "SELECT * FROM `db`.`t` WHERE `a` = 'x' AND `b` > '3' AND `c` <= '9' AND `d` IN ('1', '2', '3') AND `e` BETWEEN '1' AND '10' LIMIT 200;"
        );
    }

    #[test]
    fn invalid_between_and_empty_in_omit_condition() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM `db`.`t` LIMIT 200;",
            &[
                ("a".into(), FilterOperator::Between, "1".into()),
                ("b".into(), FilterOperator::In, " , ".into()),
            ],
            None,
        );
        assert_eq!(sql, "SELECT * FROM `db`.`t` LIMIT 200;");
    }

    #[test]
    fn no_filters_keeps_base_query() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM `db`.`t` WHERE id > 3 LIMIT 100;",
            &[],
            None,
        );
        assert_eq!(sql, "SELECT * FROM `db`.`t` WHERE id > 3 LIMIT 100;");
    }

    #[test]
    fn appends_to_existing_where_before_order_and_limit() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM t WHERE status = 'x' ORDER BY id LIMIT 50;",
            &[("name".into(), FilterOperator::Like, "a".into())],
            None,
        );
        assert_eq!(
            sql,
            "SELECT * FROM t WHERE status = 'x' AND (`name` LIKE '%a%') ORDER BY id LIMIT 50;"
        );
    }

    #[test]
    fn ignores_keywords_inside_string_literals() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM t WHERE note = 'where limit 5' LIMIT 20;",
            &[("a".into(), FilterOperator::Eq, "1".into())],
            None,
        );
        assert_eq!(
            sql,
            "SELECT * FROM t WHERE note = 'where limit 5' AND (`a` = '1') LIMIT 20;"
        );
    }

    #[test]
    fn header_sort_replaces_base_order() {
        let sql = filtered_query_sql(
            Dialect::MySql,
            "SELECT * FROM `db`.`t` ORDER BY `name` LIMIT 50;",
            &[],
            Some(("id", OrderDir::Desc)),
        );
        assert_eq!(sql, "SELECT * FROM `db`.`t` ORDER BY `id` DESC LIMIT 50;");
    }

    #[test]
    fn adds_limit_when_base_has_none() {
        let sql = filtered_query_sql(
            Dialect::PostgreSql,
            "SELECT * FROM \"public\".\"t\"",
            &[],
            Some(("name", OrderDir::Asc)),
        );
        assert_eq!(
            sql,
            "SELECT * FROM \"public\".\"t\" ORDER BY \"name\" ASC LIMIT 200;"
        );
    }

    #[test]
    fn escapes_like_metacharacters() {
        let sql = filtered_query_sql(
            Dialect::PostgreSql,
            "SELECT * FROM \"public\".\"t\" LIMIT 10;",
            &[("name".into(), FilterOperator::Like, r"a%b_c\d".into())],
            None,
        );
        assert_eq!(
            sql,
            r#"SELECT * FROM "public"."t" WHERE "name" LIKE '%a\%b\_c\\d%' LIMIT 10;"#
        );
    }
}
