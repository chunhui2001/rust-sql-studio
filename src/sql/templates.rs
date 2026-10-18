//! Statement templates generated for a table, as offered when a table is dropped
//! on the editor. Values and conditions are left as `?` / `<条件>` placeholders,
//! so an UPDATE or DELETE can't run against every row before it is edited.

use super::Dialect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Select,
    Insert,
    Update,
    Delete,
    /// Just the qualified table name.
    Name,
}

impl Template {
    pub const ALL: [Template; 5] = [
        Template::Select,
        Template::Insert,
        Template::Update,
        Template::Delete,
        Template::Name,
    ];

    pub fn needs_columns(self) -> bool {
        matches!(self, Template::Insert | Template::Update)
    }
}

pub const SELECT_LIMIT: usize = 100;

pub fn quote_ident(kind: Dialect, ident: &str) -> String {
    let q = match kind {
        Dialect::MySql => '`',
        Dialect::PostgreSql | Dialect::Sqlite => '"',
    };
    format!("{q}{}{q}", ident.replace(q, &format!("{q}{q}")))
}

/// PostgreSQL table names come from the tree as `table` (schema `public`) or `schema.table`.
pub fn split_pg_table(table: &str) -> (&str, &str) {
    table.split_once('.').unwrap_or(("public", table))
}

/// The table name as written in SQL: `db`.`t` (MySQL), "schema"."t" (PostgreSQL), "t" (SQLite).
pub fn qualified_table(kind: Dialect, database: &str, table: &str) -> String {
    match kind {
        Dialect::MySql => format!("{}.{}", quote_ident(kind, database), quote_ident(kind, table)),
        Dialect::PostgreSql => {
            let (schema, table) = split_pg_table(table);
            format!("{}.{}", quote_ident(kind, schema), quote_ident(kind, table))
        }
        Dialect::Sqlite => quote_ident(kind, table),
    }
}

/// `columns` is only used by INSERT and UPDATE; when empty they fall back to placeholders.
pub fn table_statement(
    template: Template,
    kind: Dialect,
    database: &str,
    table: &str,
    columns: &[String],
) -> String {
    let target = qualified_table(kind, database, table);
    let columns: Vec<String> = columns.iter().map(|c| quote_ident(kind, c)).collect();
    match template {
        Template::Select => format!("SELECT *\nFROM {target}\nLIMIT {SELECT_LIMIT};"),
        Template::Insert if columns.is_empty() => format!("INSERT INTO {target}\nVALUES (?);"),
        Template::Insert => format!(
            "INSERT INTO {target} ({})\nVALUES ({});",
            columns.join(", "),
            vec!["?"; columns.len()].join(", ")
        ),
        Template::Update => {
            let assignments: Vec<String> = if columns.is_empty() {
                vec!["<列> = ?".into()]
            } else {
                columns.iter().map(|c| format!("{c} = ?")).collect()
            };
            format!("UPDATE {target}\nSET {}\nWHERE <条件>;", assignments.join(",\n    "))
        }
        Template::Delete => format!("DELETE FROM {target}\nWHERE <条件>;"),
        Template::Name => target,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn qualifies_and_escapes_per_dialect() {
        assert_eq!(qualified_table(Dialect::MySql, "shop", "or`ders"), "`shop`.`or``ders`");
        assert_eq!(qualified_table(Dialect::PostgreSql, "db", "users"), "\"public\".\"users\"");
        assert_eq!(qualified_table(Dialect::PostgreSql, "db", "auth.us\"er"), "\"auth\".\"us\"\"er\"");
        assert_eq!(qualified_table(Dialect::Sqlite, "main", "users"), "\"users\"");
    }

    #[test]
    fn builds_each_template() {
        let columns = cols(&["id", "name"]);
        let sql = |t| table_statement(t, Dialect::MySql, "shop", "users", &columns);
        assert_eq!(sql(Template::Select), "SELECT *\nFROM `shop`.`users`\nLIMIT 100;");
        assert_eq!(
            sql(Template::Insert),
            "INSERT INTO `shop`.`users` (`id`, `name`)\nVALUES (?, ?);"
        );
        assert_eq!(
            sql(Template::Update),
            "UPDATE `shop`.`users`\nSET `id` = ?,\n    `name` = ?\nWHERE <条件>;"
        );
        assert_eq!(sql(Template::Delete), "DELETE FROM `shop`.`users`\nWHERE <条件>;");
        assert_eq!(sql(Template::Name), "`shop`.`users`");
    }

    #[test]
    fn falls_back_without_columns() {
        let sql = |t| table_statement(t, Dialect::Sqlite, "main", "t", &[]);
        assert_eq!(sql(Template::Insert), "INSERT INTO \"t\"\nVALUES (?);");
        assert_eq!(sql(Template::Update), "UPDATE \"t\"\nSET <列> = ?\nWHERE <条件>;");
    }
}
