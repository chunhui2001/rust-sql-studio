//! INSERT, UPDATE, and DELETE statements for result rows.

use crate::models::CellValue;

use super::Dialect;
use super::templates::{qualified_table, quote_ident};

/// A string literal, or `NULL`. MySQL also treats backslashes as escapes by default.
pub fn literal(kind: Dialect, value: Option<&str>) -> String {
    let Some(value) = value else {
        return "NULL".into();
    };
    let mut escaped = value.replace('\'', "''");
    if kind == Dialect::MySql {
        escaped = escaped.replace('\\', "\\\\");
    }
    format!("'{escaped}'")
}

/// SQL literal for one result cell: `NULL`, bare numbers, or a dialect string literal.
pub fn cell_sql_literal(kind: Dialect, value: &CellValue) -> String {
    match value {
        CellValue::Null => "NULL".into(),
        CellValue::Int(v) => v.to_string(),
        CellValue::Float(v) => v.to_string(),
        CellValue::Text(v) => literal(kind, Some(v)),
    }
}

/// `values` are `(column name, new value)`; `None` means SQL NULL.
pub fn insert_row_sql(
    kind: Dialect,
    database: &str,
    table: &str,
    values: &[(String, Option<String>)],
) -> String {
    let target = qualified_table(kind, database, table);
    if values.is_empty() {
        return match kind {
            Dialect::MySql => format!("INSERT INTO {target} () VALUES ();"),
            Dialect::PostgreSql | Dialect::Sqlite => {
                format!("INSERT INTO {target} DEFAULT VALUES;")
            }
        };
    }
    let columns = values
        .iter()
        .map(|(column, _)| quote_ident(kind, column))
        .collect::<Vec<_>>()
        .join(", ");
    let literals = values
        .iter()
        .map(|(_, value)| literal(kind, value.as_deref()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("INSERT INTO {target} ({columns}) VALUES ({literals});")
}

/// `changes` are `(column, new value)`; `key` is `(primary key column, current value)`.
/// Values are written as string literals, which every dialect converts to the column type.
pub fn update_row_sql(
    kind: Dialect,
    database: &str,
    table: &str,
    changes: &[(String, Option<String>)],
    key: &[(String, String)],
) -> String {
    let set: Vec<String> = changes
        .iter()
        .map(|(column, value)| format!("{} = {}", quote_ident(kind, column), literal(kind, value.as_deref())))
        .collect();
    format!(
        "UPDATE {}\nSET {}\nWHERE {};",
        qualified_table(kind, database, table),
        set.join(",\n    "),
        key_condition(kind, key)
    )
}

/// `key` is `(primary key column, current value)`.
pub fn delete_row_sql(kind: Dialect, database: &str, table: &str, key: &[(String, String)]) -> String {
    format!(
        "DELETE FROM {}\nWHERE {};",
        qualified_table(kind, database, table),
        key_condition(kind, key)
    )
}

fn key_condition(kind: Dialect, key: &[(String, String)]) -> String {
    let condition: Vec<String> = key
        .iter()
        .map(|(column, value)| format!("{} = {}", quote_ident(kind, column), literal(kind, Some(value))))
        .collect();
    condition.join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_literals_per_dialect() {
        assert_eq!(literal(Dialect::MySql, Some(r"it's a\b")), r"'it''s a\\b'");
        assert_eq!(literal(Dialect::PostgreSql, Some(r"it's a\b")), r"'it''s a\b'");
        assert_eq!(literal(Dialect::Sqlite, None), "NULL");
    }

    #[test]
    fn cell_sql_literal_formats_types() {
        use crate::models::CellValue::*;
        assert_eq!(cell_sql_literal(Dialect::MySql, &Null), "NULL");
        assert_eq!(cell_sql_literal(Dialect::MySql, &Int(42)), "42");
        assert_eq!(cell_sql_literal(Dialect::MySql, &Float(2.5)), "2.5");
        assert_eq!(
            cell_sql_literal(Dialect::MySql, &Text("it's".into())),
            "'it''s'"
        );
    }

    #[test]
    fn builds_delete_keyed_by_primary_key() {
        let sql = delete_row_sql(
            Dialect::MySql,
            "kun_arko",
            "app_user",
            &[("id".into(), "2110250980858621953".into())],
        );
        assert_eq!(sql, "DELETE FROM `kun_arko`.`app_user`\nWHERE `id` = '2110250980858621953';");
    }

    #[test]
    fn builds_update_keyed_by_primary_key() {
        let sql = update_row_sql(
            Dialect::PostgreSql,
            "app",
            "users",
            &[("name".into(), Some("Bob".into())), ("note".into(), None)],
            &[("org".into(), "1".into()), ("id".into(), "7".into())],
        );
        assert_eq!(
            sql,
            "UPDATE \"public\".\"users\"\nSET \"name\" = 'Bob',\n    \"note\" = NULL\nWHERE \"org\" = '1' AND \"id\" = '7';"
        );
    }

    #[test]
    fn builds_insert_with_values_and_defaults() {
        let values = vec![
            ("name".into(), Some("O'Brien".into())),
            ("note".into(), None),
        ];
        assert_eq!(
            insert_row_sql(Dialect::PostgreSql, "app", "users", &values),
            "INSERT INTO \"public\".\"users\" (\"name\", \"note\") VALUES ('O''Brien', NULL);"
        );
        assert_eq!(
            insert_row_sql(Dialect::MySql, "app", "users", &[]),
            "INSERT INTO `app`.`users` () VALUES ();"
        );
        assert_eq!(
            insert_row_sql(Dialect::Sqlite, "main", "users", &[]),
            "INSERT INTO \"users\" DEFAULT VALUES;"
        );
    }
}
