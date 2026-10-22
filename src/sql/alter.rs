//! Generates the SQL for pending table-structure edits (the "待执行 SQL"
//! panel). Pure functions over plain snapshots of the panel's rows, so the
//! three dialects can be unit-tested without any UI state.
//!
//! Changes are merged into as few statements as each dialect allows:
//! MySQL gets a single multi-action `ALTER TABLE`; PostgreSQL merges all
//! column actions into one `ALTER TABLE` (renames, comments and index
//! statements cannot be merged and stay separate); SQLite allows only one
//! action per `ALTER TABLE`, so its statements stay one per line.
//!
//! Scope (deliberately conservative): SQLite only gets the statements it
//! natively supports (rename / add / drop column, index create / drop);
//! anything else becomes an explanatory comment. Only plain and unique
//! indexes are generated; primary-key, foreign-key and check changes are
//! always commented as "请手动处理".

use super::templates::{qualified_table, quote_ident, split_pg_table};
use super::Dialect;

/// One column's full definition as the panel currently wants it (or as it
/// was loaded, for the original side). `default_value` is raw SQL text;
/// empty means "no default".
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnSpec {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default_value: String,
    pub comment: String,
    pub auto_increment: bool,
}

pub enum ColumnChange {
    /// New column. `after` is the current name of the column it follows in
    /// panel order (`None` = it is the first column).
    Added {
        spec: ColumnSpec,
        after: Option<String>,
    },
    /// Loaded column marked for deletion (by its original name).
    Dropped { name: String },
    /// Loaded column, possibly renamed / modified / moved. `moved_after`
    /// is `Some` when the row order changed: the current name of the
    /// preceding loaded column, or `None` inside when it moved to first.
    Existing {
        orig: ColumnSpec,
        current: ColumnSpec,
        moved_after: Option<Option<String>>,
    },
}

pub enum KeyChange {
    /// Create a plain or unique index (panel guarantees a non-empty name).
    Create {
        name: String,
        unique: bool,
        algorithm: String,
        columns: Vec<String>,
    },
    /// Drop a plain or unique index by its original name.
    Drop { name: String },
    /// Anything not generated (primary key / foreign key / check, or an
    /// index without columns): becomes a "请手动处理" comment.
    Manual { description: String },
}

pub(crate) fn escape_literal(text: &str) -> String {
    text.replace('\'', "''")
}

/// Full MySQL column definition. MODIFY/CHANGE redefine the whole column,
/// so every attribute must be present or it would be silently dropped.
pub(crate) fn mysql_column_def(kind: Dialect, spec: &ColumnSpec) -> String {
    let mut def = quote_ident(kind, &spec.name);
    if !spec.data_type.trim().is_empty() {
        def.push(' ');
        def.push_str(spec.data_type.trim());
    }
    def.push_str(if spec.nullable { " NULL" } else { " NOT NULL" });
    if !spec.default_value.trim().is_empty() {
        def.push_str(&format!(" DEFAULT {}", spec.default_value.trim()));
    }
    if spec.auto_increment {
        def.push_str(" AUTO_INCREMENT");
    }
    if !spec.comment.is_empty() {
        def.push_str(&format!(" COMMENT '{}'", escape_literal(&spec.comment)));
    }
    def
}

/// Column definition for ADD COLUMN on PostgreSQL / SQLite (no inline
/// comment, no auto-increment keyword).
fn add_column_def(kind: Dialect, spec: &ColumnSpec) -> String {
    let mut def = quote_ident(kind, &spec.name);
    if !spec.data_type.trim().is_empty() {
        def.push(' ');
        def.push_str(spec.data_type.trim());
    }
    if !spec.nullable {
        def.push_str(" NOT NULL");
    }
    if !spec.default_value.trim().is_empty() {
        def.push_str(&format!(" DEFAULT {}", spec.default_value.trim()));
    }
    def
}

fn position_clause(kind: Dialect, after: &Option<String>) -> String {
    match after {
        Some(prev) => format!(" AFTER {}", quote_ident(kind, prev)),
        None => " FIRST".to_string(),
    }
}

fn spec_body_changed(orig: &ColumnSpec, current: &ColumnSpec) -> bool {
    orig.data_type.trim() != current.data_type.trim()
        || orig.nullable != current.nullable
        || orig.default_value.trim() != current.default_value.trim()
        || orig.comment != current.comment
        || orig.auto_increment != current.auto_increment
}

/// One `ALTER TABLE` statement from collected actions: a single action
/// stays on one line, several are listed indented under the header.
fn format_alter(table_sql: &str, actions: &[String]) -> Option<String> {
    match actions {
        [] => None,
        [only] => Some(format!("ALTER TABLE {table_sql} {only};")),
        _ => Some(format!(
            "ALTER TABLE {table_sql}\n  {};",
            actions.join(",\n  ")
        )),
    }
}

/// The CHANGE/MODIFY action for one loaded column, if it needs one.
fn mysql_existing_action(
    kind: Dialect,
    orig: &ColumnSpec,
    current: &ColumnSpec,
    moved_after: &Option<Option<String>>,
) -> Option<String> {
    let renamed = orig.name != current.name;
    if !renamed && !spec_body_changed(orig, current) && moved_after.is_none() {
        return None;
    }
    let position = match moved_after {
        Some(after) => position_clause(kind, after),
        None => String::new(),
    };
    if renamed {
        Some(format!(
            "CHANGE {} {}{position}",
            quote_ident(kind, &orig.name),
            mysql_column_def(kind, current),
        ))
    } else {
        Some(format!(
            "MODIFY {}{position}",
            mysql_column_def(kind, current),
        ))
    }
}

fn drop_index_sql(kind: Dialect, table: &str, table_sql: &str, name: &str) -> String {
    match kind {
        Dialect::MySql => format!(
            "ALTER TABLE {table_sql} DROP INDEX {};",
            quote_ident(kind, name)
        ),
        Dialect::PostgreSql => {
            let (schema, _) = split_pg_table(table);
            format!(
                "DROP INDEX {}.{};",
                quote_ident(kind, schema),
                quote_ident(kind, name)
            )
        }
        Dialect::Sqlite => format!("DROP INDEX {};", quote_ident(kind, name)),
    }
}

pub(crate) fn index_using(algorithm: &str) -> String {
    let algo = algorithm.trim();
    if algo.is_empty() || algo.eq_ignore_ascii_case("BTREE") {
        String::new()
    } else {
        format!(" USING {algo}")
    }
}

pub(crate) fn quoted_columns(kind: Dialect, columns: &[String]) -> String {
    columns
        .iter()
        .map(|c| quote_ident(kind, c))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Builds the full SQL text for a set of pending structure edits.
pub fn alter_table_sql(
    kind: Dialect,
    database: &str,
    table: &str,
    columns: &[ColumnChange],
    keys: &[KeyChange],
) -> String {
    let table_sql = qualified_table(kind, database, table);
    let mut lines: Vec<String> = Vec::new();
    // Comment lines that follow the statements (manual handling, skips).
    let mut notes: Vec<String> = Vec::new();

    match kind {
        Dialect::MySql => {
            let mut actions: Vec<String> = Vec::new();
            for key in keys {
                if let KeyChange::Drop { name } = key {
                    actions.push(format!("DROP INDEX {}", quote_ident(kind, name)));
                }
            }
            for column in columns {
                match column {
                    ColumnChange::Existing {
                        orig,
                        current,
                        moved_after,
                    } => {
                        if let Some(action) =
                            mysql_existing_action(kind, orig, current, moved_after)
                        {
                            actions.push(action);
                        }
                    }
                    ColumnChange::Dropped { name } => {
                        actions.push(format!("DROP COLUMN {}", quote_ident(kind, name)));
                    }
                    ColumnChange::Added { spec, after } => {
                        actions.push(format!(
                            "ADD COLUMN {}{}",
                            mysql_column_def(kind, spec),
                            position_clause(kind, after),
                        ));
                    }
                }
            }
            for key in keys {
                if let KeyChange::Create {
                    name,
                    unique,
                    algorithm,
                    columns,
                } = key
                {
                    if columns.is_empty() {
                        notes.push(format!("-- 索引「{name}」未选择字段，已跳过"));
                    } else {
                        actions.push(format!(
                            "ADD{} INDEX {} ({}){}",
                            if *unique { " UNIQUE" } else { "" },
                            quote_ident(kind, name),
                            quoted_columns(kind, columns),
                            index_using(algorithm),
                        ));
                    }
                }
            }
            lines.extend(format_alter(&table_sql, &actions));
        }
        Dialect::PostgreSql => {
            for key in keys {
                if let KeyChange::Drop { name } = key {
                    lines.push(drop_index_sql(kind, table, &table_sql, name));
                }
            }
            let mut renames: Vec<String> = Vec::new();
            let mut actions: Vec<String> = Vec::new();
            let mut comments: Vec<String> = Vec::new();
            for column in columns {
                match column {
                    ColumnChange::Existing {
                        orig,
                        current,
                        moved_after,
                    } => {
                        if orig.name != current.name {
                            renames.push(format!(
                                "ALTER TABLE {table_sql} RENAME COLUMN {} TO {};",
                                quote_ident(kind, &orig.name),
                                quote_ident(kind, &current.name),
                            ));
                        }
                        let column = quote_ident(kind, &current.name);
                        if orig.data_type.trim() != current.data_type.trim() {
                            actions.push(format!(
                                "ALTER COLUMN {column} TYPE {}",
                                current.data_type.trim()
                            ));
                        }
                        if orig.nullable != current.nullable {
                            actions.push(format!(
                                "ALTER COLUMN {column} {} NOT NULL",
                                if current.nullable { "DROP" } else { "SET" }
                            ));
                        }
                        if orig.default_value.trim() != current.default_value.trim() {
                            if current.default_value.trim().is_empty() {
                                actions.push(format!("ALTER COLUMN {column} DROP DEFAULT"));
                            } else {
                                actions.push(format!(
                                    "ALTER COLUMN {column} SET DEFAULT {}",
                                    current.default_value.trim()
                                ));
                            }
                        }
                        if orig.comment != current.comment {
                            if current.comment.is_empty() {
                                comments.push(format!(
                                    "COMMENT ON COLUMN {table_sql}.{column} IS NULL;"
                                ));
                            } else {
                                comments.push(format!(
                                    "COMMENT ON COLUMN {table_sql}.{column} IS '{}';",
                                    escape_literal(&current.comment)
                                ));
                            }
                        }
                        if moved_after.is_some() {
                            notes.push(format!(
                                "-- PostgreSQL 不支持调整列顺序（列 {}），本次未生成",
                                current.name
                            ));
                        }
                    }
                    ColumnChange::Dropped { name } => {
                        actions.push(format!("DROP COLUMN {}", quote_ident(kind, name)));
                    }
                    ColumnChange::Added { spec, .. } => {
                        actions.push(format!(
                            "ADD COLUMN {}",
                            add_column_def(kind, spec)
                        ));
                        if !spec.comment.is_empty() {
                            comments.push(format!(
                                "COMMENT ON COLUMN {table_sql}.{} IS '{}';",
                                quote_ident(kind, &spec.name),
                                escape_literal(&spec.comment)
                            ));
                        }
                    }
                }
            }
            lines.extend(renames);
            lines.extend(format_alter(&table_sql, &actions));
            lines.extend(comments);
            for key in keys {
                if let KeyChange::Create {
                    name,
                    unique,
                    algorithm,
                    columns,
                } = key
                {
                    if columns.is_empty() {
                        notes.push(format!("-- 索引「{name}」未选择字段，已跳过"));
                    } else {
                        lines.push(format!(
                            "CREATE{} INDEX {} ON {table_sql}{} ({});",
                            if *unique { " UNIQUE" } else { "" },
                            quote_ident(kind, name),
                            index_using(algorithm),
                            quoted_columns(kind, columns),
                        ));
                    }
                }
            }
        }
        Dialect::Sqlite => {
            for key in keys {
                if let KeyChange::Drop { name } = key {
                    lines.push(drop_index_sql(kind, table, &table_sql, name));
                }
            }
            for column in columns {
                match column {
                    ColumnChange::Existing {
                        orig,
                        current,
                        moved_after,
                    } => {
                        if orig.name != current.name {
                            lines.push(format!(
                                "ALTER TABLE {table_sql} RENAME COLUMN {} TO {};",
                                quote_ident(kind, &orig.name),
                                quote_ident(kind, &current.name),
                            ));
                        }
                        if spec_body_changed(orig, current) {
                            lines.push(format!(
                                "-- SQLite 不支持变更列的类型/非空/默认值/注释（列 {}），需重建表，本次未生成",
                                current.name
                            ));
                        }
                        if moved_after.is_some() {
                            lines.push(format!(
                                "-- SQLite 不支持调整列顺序（列 {}），本次未生成",
                                current.name
                            ));
                        }
                    }
                    ColumnChange::Dropped { name } => {
                        lines.push(format!(
                            "ALTER TABLE {table_sql} DROP COLUMN {};",
                            quote_ident(kind, name)
                        ));
                    }
                    ColumnChange::Added { spec, .. } => {
                        lines.push(format!(
                            "ALTER TABLE {table_sql} ADD COLUMN {};",
                            add_column_def(kind, spec)
                        ));
                        if !spec.nullable && spec.default_value.trim().is_empty() {
                            lines.push(format!(
                                "-- 注意：SQLite 要求新增非空列必须带非空默认值，上句可能被拒绝（列 {}）",
                                spec.name
                            ));
                        }
                        if !spec.comment.is_empty() {
                            lines.push(format!(
                                "-- SQLite 无列注释，已忽略列 {} 的注释",
                                spec.name
                            ));
                        }
                    }
                }
            }
            for key in keys {
                if let KeyChange::Create {
                    name,
                    unique,
                    columns,
                    ..
                } = key
                {
                    if columns.is_empty() {
                        notes.push(format!("-- 索引「{name}」未选择字段，已跳过"));
                    } else {
                        lines.push(format!(
                            "CREATE{} INDEX {} ON {table_sql} ({});",
                            if *unique { " UNIQUE" } else { "" },
                            quote_ident(kind, name),
                            quoted_columns(kind, columns),
                        ));
                    }
                }
            }
        }
    }

    for key in keys {
        if let KeyChange::Manual { description } = key {
            notes.push(format!("-- 请手动处理：{description}（本次未生成）"));
        }
    }
    lines.extend(notes);

    if lines.is_empty() {
        return "-- 没有需要生成的 SQL".to_string();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, data_type: &str) -> ColumnSpec {
        ColumnSpec {
            name: name.to_string(),
            data_type: data_type.to_string(),
            nullable: true,
            default_value: String::new(),
            comment: String::new(),
            auto_increment: false,
        }
    }

    fn existing(orig: ColumnSpec, current: ColumnSpec) -> ColumnChange {
        ColumnChange::Existing {
            orig,
            current,
            moved_after: None,
        }
    }

    #[test]
    fn mysql_rename_and_modify_combine_into_change() {
        let mut current = spec("title", "VARCHAR(100)");
        current.nullable = false;
        current.default_value = "'untitled'".to_string();
        current.comment = "标题".to_string();
        let sql = alter_table_sql(
            Dialect::MySql,
            "shop",
            "posts",
            &[existing(spec("name", "VARCHAR(50)"), current)],
            &[],
        );
        assert_eq!(
            sql,
            "ALTER TABLE `shop`.`posts` CHANGE `name` `title` VARCHAR(100) NOT NULL DEFAULT 'untitled' COMMENT '标题';"
        );
    }

    #[test]
    fn mysql_modify_preserves_auto_increment_and_move_position() {
        let mut orig = spec("id", "INT");
        orig.nullable = false;
        orig.auto_increment = true;
        let mut current = orig.clone();
        current.data_type = "BIGINT".to_string();
        let sql = alter_table_sql(
            Dialect::MySql,
            "shop",
            "posts",
            &[ColumnChange::Existing {
                orig,
                current,
                moved_after: Some(Some("created_at".to_string())),
            }],
            &[],
        );
        assert_eq!(
            sql,
            "ALTER TABLE `shop`.`posts` MODIFY `id` BIGINT NOT NULL AUTO_INCREMENT AFTER `created_at`;"
        );
    }

    #[test]
    fn mysql_everything_merges_into_one_alter() {
        let sql = alter_table_sql(
            Dialect::MySql,
            "shop",
            "posts",
            &[
                existing(spec("name", "VARCHAR(50)"), spec("title", "VARCHAR(100)")),
                ColumnChange::Dropped {
                    name: "junk".to_string(),
                },
                ColumnChange::Added {
                    spec: spec("age", "INT"),
                    after: Some("title".to_string()),
                },
            ],
            &[
                KeyChange::Drop {
                    name: "idx_old".to_string(),
                },
                KeyChange::Create {
                    name: "idx_age".to_string(),
                    unique: false,
                    algorithm: "BTREE".to_string(),
                    columns: vec!["age".to_string()],
                },
            ],
        );
        assert_eq!(
            sql,
            "ALTER TABLE `shop`.`posts`\n  \
             DROP INDEX `idx_old`,\n  \
             CHANGE `name` `title` VARCHAR(100) NULL,\n  \
             DROP COLUMN `junk`,\n  \
             ADD COLUMN `age` INT NULL AFTER `title`,\n  \
             ADD INDEX `idx_age` (`age`);"
        );
    }

    #[test]
    fn mysql_add_columns_merge_with_positions() {
        let sql = alter_table_sql(
            Dialect::MySql,
            "shop",
            "posts",
            &[
                ColumnChange::Added {
                    spec: spec("a", "INT"),
                    after: None,
                },
                ColumnChange::Added {
                    spec: spec("b", "TEXT"),
                    after: Some("a".to_string()),
                },
            ],
            &[],
        );
        assert_eq!(
            sql,
            "ALTER TABLE `shop`.`posts`\n  \
             ADD COLUMN `a` INT NULL FIRST,\n  \
             ADD COLUMN `b` TEXT NULL AFTER `a`;"
        );
    }

    #[test]
    fn postgres_merges_actions_but_keeps_rename_and_comment_separate() {
        let mut current = spec("title", "text");
        current.nullable = false;
        current.comment = "it's".to_string();
        let sql = alter_table_sql(
            Dialect::PostgreSql,
            "db",
            "posts",
            &[ColumnChange::Existing {
                orig: spec("name", "character varying(50)"),
                current,
                moved_after: Some(None),
            }],
            &[],
        );
        assert_eq!(
            sql,
            "ALTER TABLE \"public\".\"posts\" RENAME COLUMN \"name\" TO \"title\";\n\
             ALTER TABLE \"public\".\"posts\"\n  \
             ALTER COLUMN \"title\" TYPE text,\n  \
             ALTER COLUMN \"title\" SET NOT NULL;\n\
             COMMENT ON COLUMN \"public\".\"posts\".\"title\" IS 'it''s';\n\
             -- PostgreSQL 不支持调整列顺序（列 title），本次未生成"
        );
    }

    #[test]
    fn postgres_drop_default_and_clear_comment() {
        let mut orig = spec("a", "integer");
        orig.default_value = "0".to_string();
        orig.comment = "x".to_string();
        let sql = alter_table_sql(
            Dialect::PostgreSql,
            "db",
            "t",
            &[existing(orig, spec("a", "integer"))],
            &[],
        );
        assert_eq!(
            sql,
            "ALTER TABLE \"public\".\"t\" ALTER COLUMN \"a\" DROP DEFAULT;\n\
             COMMENT ON COLUMN \"public\".\"t\".\"a\" IS NULL;"
        );
    }

    #[test]
    fn sqlite_rename_works_but_type_change_becomes_comment() {
        let sql = alter_table_sql(
            Dialect::Sqlite,
            "main",
            "t",
            &[
                existing(spec("a", "TEXT"), spec("b", "INTEGER")),
                ColumnChange::Dropped {
                    name: "old".to_string(),
                },
            ],
            &[],
        );
        assert_eq!(
            sql,
            "ALTER TABLE \"t\" RENAME COLUMN \"a\" TO \"b\";\n\
             -- SQLite 不支持变更列的类型/非空/默认值/注释（列 b），需重建表，本次未生成\n\
             ALTER TABLE \"t\" DROP COLUMN \"old\";"
        );
    }

    #[test]
    fn sqlite_add_not_null_without_default_warns() {
        let mut col = spec("n", "INTEGER");
        col.nullable = false;
        let sql = alter_table_sql(
            Dialect::Sqlite,
            "main",
            "t",
            &[ColumnChange::Added {
                spec: col,
                after: None,
            }],
            &[],
        );
        assert!(sql.contains("ADD COLUMN \"n\" INTEGER NOT NULL;"));
        assert!(sql.contains("-- 注意：SQLite 要求新增非空列必须带非空默认值"));
    }

    #[test]
    fn index_modify_is_drop_then_create_and_pk_is_manual() {
        let sql = alter_table_sql(
            Dialect::MySql,
            "shop",
            "posts",
            &[],
            &[
                KeyChange::Drop {
                    name: "idx_a".to_string(),
                },
                KeyChange::Create {
                    name: "idx_b".to_string(),
                    unique: true,
                    algorithm: "HASH".to_string(),
                    columns: vec!["a".to_string(), "b".to_string()],
                },
                KeyChange::Manual {
                    description: "删除主键「PRIMARY」".to_string(),
                },
            ],
        );
        assert_eq!(
            sql,
            "ALTER TABLE `shop`.`posts`\n  \
             DROP INDEX `idx_a`,\n  \
             ADD UNIQUE INDEX `idx_b` (`a`, `b`) USING HASH;\n\
             -- 请手动处理：删除主键「PRIMARY」（本次未生成）"
        );
    }

    #[test]
    fn postgres_drop_index_uses_schema_and_empty_index_is_skipped() {
        let sql = alter_table_sql(
            Dialect::PostgreSql,
            "db",
            "auth.posts",
            &[],
            &[
                KeyChange::Drop {
                    name: "idx_a".to_string(),
                },
                KeyChange::Create {
                    name: "idx_none".to_string(),
                    unique: false,
                    algorithm: "btree".to_string(),
                    columns: vec![],
                },
            ],
        );
        assert_eq!(
            sql,
            "DROP INDEX \"auth\".\"idx_a\";\n\
             -- 索引「idx_none」未选择字段，已跳过"
        );
    }

    #[test]
    fn no_changes_yields_placeholder_comment() {
        let sql = alter_table_sql(
            Dialect::MySql,
            "shop",
            "posts",
            &[existing(spec("a", "INT"), spec("a", "INT"))],
            &[],
        );
        assert_eq!(sql, "-- 没有需要生成的 SQL");
    }
}
