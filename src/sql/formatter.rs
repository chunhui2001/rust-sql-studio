use sqlformat::{FormatOptions, Indent, QueryParams};

use crate::sql::Dialect;

/// Pretty-prints SQL. Works on fragments and unparsable SQL as well, since it
/// only re-flows tokens; leading and trailing whitespace is kept so a
/// formatted selection still joins the surrounding text the same way.
pub fn format_sql(sql: &str, dialect: Dialect) -> String {
    let body = sql.trim();
    if body.is_empty() {
        return sql.to_string();
    }

    let options = FormatOptions {
        indent: Indent::Spaces(2),
        uppercase: Some(true),
        lines_between_queries: 2,
        dialect: match dialect {
            Dialect::PostgreSql => sqlformat::Dialect::PostgreSql,
            Dialect::MySql | Dialect::Sqlite => sqlformat::Dialect::Generic,
        },
        ..FormatOptions::default()
    };
    let formatted = sqlformat::format(body, &QueryParams::None, &options);

    let leading = &sql[..sql.len() - sql.trim_start().len()];
    let trailing = &sql[sql.trim_end().len()..];
    format!("{leading}{formatted}{trailing}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_uppercases_keywords() {
        let out = format_sql("select id, name from users where age > 18", Dialect::MySql);
        assert_eq!(out, "SELECT\n  id,\n  name\nFROM\n  users\nWHERE\n  age > 18");
    }

    #[test]
    fn keeps_surrounding_whitespace() {
        let out = format_sql("\n  select 1\n", Dialect::Sqlite);
        assert_eq!(out, "\n  SELECT\n  1\n");
    }

    #[test]
    fn blank_input_is_unchanged() {
        assert_eq!(format_sql("   ", Dialect::MySql), "   ");
    }
}
