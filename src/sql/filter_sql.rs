//! Rebuild a simple `SELECT * … LIMIT` with column filters as `LIKE '%…%'`.

use super::Dialect;
use super::row_update::literal;
use super::templates::{qualified_table, quote_ident};

/// Direction for a rebuilt `ORDER BY` clause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderDir {
    Asc,
    Desc,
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

/// `SELECT * FROM … [WHERE …] [ORDER BY …] LIMIT n;` matching in-memory contains filters.
pub fn filtered_select_sql(
    kind: Dialect,
    database: &str,
    table: &str,
    filters: &[(String, String)],
    order: Option<(&str, OrderDir)>,
    limit: usize,
) -> String {
    let target = qualified_table(kind, database, table);
    let where_clause = if filters.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = filters
            .iter()
            .map(|(column, value)| {
                let pattern = format!("%{}%", escape_like(value));
                format!(
                    "{} LIKE {}",
                    quote_ident(kind, column),
                    literal(kind, Some(&pattern))
                )
            })
            .collect();
        format!(" WHERE {}", parts.join(" AND "))
    };
    let order_clause = match order {
        Some((column, OrderDir::Asc)) => {
            format!(" ORDER BY {} ASC", quote_ident(kind, column))
        }
        Some((column, OrderDir::Desc)) => {
            format!(" ORDER BY {} DESC", quote_ident(kind, column))
        }
        None => String::new(),
    };
    format!("SELECT * FROM {target}{where_clause}{order_clause} LIMIT {limit};")
}

/// Pulls `LIMIT n` from a simple statement; otherwise `None`.
pub fn limit_from_sql(sql: &str) -> Option<usize> {
    let lower = sql.to_lowercase();
    let ix = lower.rfind("limit")?;
    let after = sql[ix + 5..].trim_start();
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_like_where_for_mysql() {
        let sql = filtered_select_sql(
            Dialect::MySql,
            "kun_arko",
            "up_fiat_deposit_order",
            &[
                ("kun_event_id".into(), "13".into()),
                ("kun_order_id".into(), "77".into()),
            ],
            None,
            200,
        );
        assert_eq!(
            sql,
            "SELECT * FROM `kun_arko`.`up_fiat_deposit_order` WHERE `kun_event_id` LIKE '%13%' AND `kun_order_id` LIKE '%77%' LIMIT 200;"
        );
    }

    #[test]
    fn no_filters_omits_where() {
        let sql = filtered_select_sql(Dialect::MySql, "db", "t", &[], None, 100);
        assert_eq!(sql, "SELECT * FROM `db`.`t` LIMIT 100;");
    }

    #[test]
    fn order_by_before_limit() {
        let sql = filtered_select_sql(
            Dialect::MySql,
            "db",
            "t",
            &[("name".into(), "a".into())],
            Some(("id", OrderDir::Desc)),
            50,
        );
        assert_eq!(
            sql,
            "SELECT * FROM `db`.`t` WHERE `name` LIKE '%a%' ORDER BY `id` DESC LIMIT 50;"
        );
    }

    #[test]
    fn order_asc_without_where() {
        let sql = filtered_select_sql(
            Dialect::PostgreSql,
            "db",
            "t",
            &[],
            Some(("name", OrderDir::Asc)),
            10,
        );
        assert_eq!(
            sql,
            r#"SELECT * FROM "public"."t" ORDER BY "name" ASC LIMIT 10;"#
        );
    }

    #[test]
    fn escapes_like_metacharacters() {
        let sql = filtered_select_sql(
            Dialect::PostgreSql,
            "db",
            "t",
            &[("name".into(), r"a%b_c\d".into())],
            None,
            10,
        );
        assert_eq!(
            sql,
            r#"SELECT * FROM "public"."t" WHERE "name" LIKE '%a\%b\_c\\d%' LIMIT 10;"#
        );
    }

    #[test]
    fn parses_limit_from_sql() {
        assert_eq!(limit_from_sql("SELECT * FROM t LIMIT 200;"), Some(200));
        assert_eq!(limit_from_sql("select * from t limit 50"), Some(50));
        assert_eq!(limit_from_sql("SELECT * FROM t"), None);
    }
}
