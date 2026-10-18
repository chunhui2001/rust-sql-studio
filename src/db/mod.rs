//! Database access through sqlx (smol runtime, so futures can run on GPUI executors).

use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant};

use sqlx::mysql::{MySqlConnectOptions, MySqlConnection};
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{
    AssertSqlSafe, Column, ColumnIndex, Connection, Decode, Executor, Row, SqlSafeStr, Statement,
    TypeInfo, ValueRef,
};

use crate::models::{CellValue, ConnectionConfig, ConnectionTarget, QueryResult};
use crate::sql::{Dialect, templates};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Outcome of a successful connection test.
pub struct ConnectionInfo {
    pub server_version: String,
    /// Databases the user can access; empty for SQLite.
    pub databases: Vec<String>,
    pub elapsed: Duration,
}

/// A database and its tables, as shown in the data source tree.
#[derive(Clone, Debug, PartialEq)]
pub struct DatabaseSchema {
    pub name: String,
    pub tables: Vec<String>,
}

/// Opens a connection, reads the server version and database list, then closes it.
pub async fn test_connection(config: ConnectionConfig) -> Result<ConnectionInfo, String> {
    let started = Instant::now();
    let (server_version, databases) = with_timeout(async {
        let first = config.selected_databases().first().map(String::as_str);
        let mut conn = Conn::open(&config, first).await?;
        let version = conn.server_version().await?;
        let databases = conn.databases().await?;
        conn.close().await?;
        Ok((version, databases))
    })
    .await?;
    Ok(ConnectionInfo {
        server_version,
        databases,
        elapsed: started.elapsed(),
    })
}

/// Connects and loads databases with their tables.
///
/// Without a selection MySQL lists every accessible database and PostgreSQL the
/// server default. PostgreSQL only sees the database it is connected to, so each
/// selected database gets its own connection. SQLite has a single `main`.
pub async fn load_schema(config: ConnectionConfig) -> Result<Vec<DatabaseSchema>, String> {
    with_timeout(async {
        let selected = config.selected_databases();
        if config.kind == Dialect::PostgreSql && !selected.is_empty() {
            let mut schema = Vec::with_capacity(selected.len());
            for db in selected {
                let mut conn = Conn::open(&config, Some(db)).await?;
                schema.extend(conn.schema(&[]).await?);
                conn.close().await?;
            }
            return Ok(schema);
        }
        let mut conn = Conn::open(&config, None).await?;
        let schema = conn.schema(selected).await?;
        conn.close().await?;
        Ok(schema)
    })
    .await
}

/// Reloads the table names of one database (a PostgreSQL database, a MySQL schema, or
/// SQLite's `main`).
pub async fn load_tables(config: ConnectionConfig, database: String) -> Result<Vec<String>, String> {
    with_timeout(async {
        let (connect_to, selected) = match config.kind {
            Dialect::MySql => (None, vec![database.clone()]),
            Dialect::PostgreSql => (Some(database.as_str()), Vec::new()),
            Dialect::Sqlite => (None, Vec::new()),
        };
        let mut conn = Conn::open(&config, connect_to).await?;
        let schema = conn.schema(&selected).await?;
        conn.close().await?;
        Ok(schema.into_iter().next().map(|db| db.tables).unwrap_or_default())
    })
    .await
}

/// `SELECT *` for previewing a table, with identifiers quoted for the dialect.
pub fn preview_sql(kind: Dialect, database: &str, table: &str, limit: usize) -> String {
    let target = templates::qualified_table(kind, database, table);
    format!("SELECT * FROM {target} LIMIT {limit};")
}

/// Columns, primary key, and unique-constraint columns of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableMeta {
    pub columns: Vec<String>,
    pub primary_key: Vec<String>,
    /// Columns that appear in at least one UNIQUE constraint / unique index (may overlap PK).
    pub unique_columns: Vec<String>,
}

/// A table column and its declared SQL type (lowercased).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableColumn {
    pub name: String,
    pub data_type: String,
    pub primary_key: bool,
    /// In a UNIQUE constraint/index and not also a primary key.
    pub unique: bool,
}

pub async fn table_meta(
    config: ConnectionConfig,
    database: String,
    table: String,
) -> Result<TableMeta, String> {
    let connect_to = Some(database.as_str()).filter(|_| config.kind != Dialect::Sqlite);
    with_timeout(async {
        let mut conn = Conn::open(&config, connect_to).await?;
        let columns = conn
            .columns(&database, &table)
            .await?
            .into_iter()
            .map(|c| c.name)
            .collect();
        let primary_key = conn.primary_key(&database, &table).await?;
        // Unique is best-effort: never block primary-key / column metadata.
        let unique_columns = conn.unique_columns(&database, &table).await.unwrap_or_default();
        conn.close().await?;
        Ok(TableMeta {
            columns,
            primary_key,
            unique_columns,
        })
    })
    .await
}

/// The statement(s) creating `table`: the table or view, plus its indexes where the
/// database keeps them separately.
pub async fn table_ddl(config: ConnectionConfig, database: String, table: String) -> Result<String, String> {
    let connect_to = Some(database.as_str()).filter(|_| config.kind != Dialect::Sqlite);
    with_timeout(async {
        let mut conn = Conn::open(&config, connect_to).await?;
        let ddl = conn.ddl(&database, &table).await?;
        conn.close().await?;
        Ok(ddl)
    })
    .await
}

/// Columns of `table` in `database`, in definition order (name + declared type + key flags).
pub async fn table_columns(
    config: ConnectionConfig,
    database: String,
    table: String,
) -> Result<Vec<TableColumn>, String> {
    let connect_to = Some(database.as_str()).filter(|_| config.kind != Dialect::Sqlite);
    with_timeout(async {
        let mut conn = Conn::open(&config, connect_to).await?;
        let mut columns = conn.columns(&database, &table).await?;
        let primary_key = conn.primary_key(&database, &table).await?;
        let unique_columns = conn.unique_columns(&database, &table).await.unwrap_or_default();
        for col in &mut columns {
            col.primary_key = primary_key.iter().any(|pk| pk == &col.name);
            col.unique = !col.primary_key && unique_columns.iter().any(|u| u == &col.name);
        }
        conn.close().await?;
        Ok(columns)
    })
    .await
}

/// Runs `sql` on a fresh connection to `database` and collects every row.
pub async fn run_query(
    config: ConnectionConfig,
    database: Option<String>,
    sql: String,
) -> Result<QueryResult, String> {
    run_statements(config, database, vec![sql])
        .await
        .map(|run| run.result)
}

/// Result of [`run_statements`]: the last statement's output.
pub struct StatementsRun {
    pub result: QueryResult,
    /// Rows affected by the last statement; meaningful when it returned no columns.
    pub rows_affected: u64,
    pub executed: usize,
}

/// Runs statements in order on one connection to `database`, stopping at the first error.
///
/// Only connecting is subject to the timeout; statements may run as long as they need.
pub async fn run_statements(
    config: ConnectionConfig,
    database: Option<String>,
    statements: Vec<String>,
) -> Result<StatementsRun, String> {
    let database = database.filter(|_| config.kind != Dialect::Sqlite);
    let mut conn = with_timeout(Conn::open(&config, database.as_deref())).await?;
    let total = statements.len();
    let mut last = (Vec::new(), Vec::new(), Vec::new(), 0, Duration::ZERO);
    for (ix, sql) in statements.into_iter().enumerate() {
        let started = Instant::now();
        let (columns, column_types, rows, affected) = conn.query(sql).await.map_err(|e| {
            if total > 1 {
                format!("第 {} 条语句失败：{e}", ix + 1)
            } else {
                e.to_string()
            }
        })?;
        last = (columns, column_types, rows, affected, started.elapsed());
    }
    _ = conn.close().await;
    let (columns, column_types, rows, rows_affected, elapsed) = last;
    Ok(StatementsRun {
        result: QueryResult {
            columns,
            column_types,
            rows,
            elapsed,
        },
        rows_affected,
        executed: total,
    })
}

async fn with_timeout<T>(work: impl Future<Output = Result<T, sqlx::Error>>) -> Result<T, String> {
    let work = async { work.await.map_err(|e| e.to_string()) };
    let timeout = async {
        async_io::Timer::after(TIMEOUT).await;
        Err(format!("连接超时（{} 秒）", TIMEOUT.as_secs()))
    };
    futures_lite::future::or(work, timeout).await
}

enum Conn {
    MySql(MySqlConnection),
    Postgres(PgConnection),
    Sqlite(SqliteConnection),
}

impl Conn {
    async fn open(config: &ConnectionConfig, database: Option<&str>) -> Result<Self, sqlx::Error> {
        match (&config.target, config.kind) {
            (
                ConnectionTarget::Server {
                    host,
                    port,
                    user,
                    password,
                    ..
                },
                Dialect::MySql,
            ) => {
                let mut options = MySqlConnectOptions::new()
                    .host(host)
                    .port(*port)
                    .username(user)
                    .password(password);
                if let Some(db) = database {
                    options = options.database(db);
                }
                Ok(Self::MySql(MySqlConnection::connect_with(&options).await?))
            }
            (
                ConnectionTarget::Server {
                    host,
                    port,
                    user,
                    password,
                    ..
                },
                Dialect::PostgreSql,
            ) => {
                let mut options = PgConnectOptions::new()
                    .host(host)
                    .port(*port)
                    .username(user)
                    .password(password);
                if let Some(db) = database {
                    options = options.database(db);
                }
                Ok(Self::Postgres(PgConnection::connect_with(&options).await?))
            }
            (ConnectionTarget::File { path }, Dialect::Sqlite) => {
                let path = expand_home(path);
                if !path.is_file() {
                    return Err(sqlx::Error::Configuration(
                        format!("文件不存在：{}", path.display()).into(),
                    ));
                }
                let options = SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(false);
                let mut conn = SqliteConnection::connect_with(&options).await?;
                // SQLite opens files lazily; reading the schema rejects non-database files.
                conn.execute("PRAGMA schema_version").await?;
                Ok(Self::Sqlite(conn))
            }
            _ => Err(sqlx::Error::Configuration(
                "连接类型与连接目标不匹配".into(),
            )),
        }
    }

    async fn close(self) -> Result<(), sqlx::Error> {
        match self {
            Self::MySql(conn) => conn.close().await,
            Self::Postgres(conn) => conn.close().await,
            Self::Sqlite(conn) => conn.close().await,
        }
    }

    /// Runs one statement through the text protocol, so every value can be read as a
    /// string whatever its type. Returns columns, rows and the affected row count.
    async fn query(&mut self, sql: String) -> Result<Outcome, sqlx::Error> {
        let sql = AssertSqlSafe(sql).into_sql_str();
        match self {
            Self::MySql(conn) => {
                let stream = sqlx::raw_sql(sql.clone()).fetch_many(&mut *conn);
                let (rows, affected) = drain(stream, |r| r.rows_affected()).await?;
                let (columns, mut column_types, data, affected, origins) =
                    finish(rows, affected, || async { conn.prepare(sql).await }).await;
                enrich_mysql_types(conn, &origins, &mut column_types).await;
                Ok((columns, column_types, data, affected))
            }
            Self::Postgres(conn) => {
                let stream = sqlx::raw_sql(sql.clone()).fetch_many(&mut *conn);
                let (rows, affected) = drain(stream, |r| r.rows_affected()).await?;
                let (columns, mut column_types, data, affected, origins) =
                    finish(rows, affected, || async { conn.prepare(sql).await }).await;
                enrich_postgres_types(conn, &origins, &mut column_types).await;
                Ok((columns, column_types, data, affected))
            }
            Self::Sqlite(conn) => {
                let stream = sqlx::raw_sql(sql.clone()).fetch_many(&mut *conn);
                let (rows, affected) = drain(stream, |r| r.rows_affected()).await?;
                let (columns, mut column_types, data, affected, origins) =
                    finish(rows, affected, || async { conn.prepare(sql).await }).await;
                enrich_sqlite_types(conn, &origins, &mut column_types).await;
                Ok((columns, column_types, data, affected))
            }
        }
    }

    async fn server_version(&mut self) -> Result<String, sqlx::Error> {
        Ok(match self {
            Self::MySql(conn) => {
                let v: String = sqlx::query_scalar("SELECT VERSION()").fetch_one(conn).await?;
                format!("MySQL {v}")
            }
            Self::Postgres(conn) => {
                let v: String = sqlx::query_scalar("SHOW server_version").fetch_one(conn).await?;
                format!("PostgreSQL {v}")
            }
            Self::Sqlite(conn) => {
                let v: String = sqlx::query_scalar("SELECT sqlite_version()")
                    .fetch_one(conn)
                    .await?;
                format!("SQLite {v}")
            }
        })
    }

    async fn databases(&mut self) -> Result<Vec<String>, sqlx::Error> {
        match self {
            Self::MySql(conn) => {
                sqlx::query_scalar(
                    "SELECT CAST(schema_name AS CHAR) FROM information_schema.schemata \
                     ORDER BY schema_name",
                )
                .fetch_all(conn)
                .await
            }
            Self::Postgres(conn) => {
                sqlx::query_scalar(
                    "SELECT datname::text FROM pg_database \
                     WHERE datallowconn AND NOT datistemplate \
                       AND has_database_privilege(datname, 'CONNECT') \
                     ORDER BY datname",
                )
                .fetch_all(conn)
                .await
            }
            Self::Sqlite(_) => Ok(Vec::new()),
        }
    }

    async fn columns(
        &mut self,
        database: &str,
        table: &str,
    ) -> Result<Vec<TableColumn>, sqlx::Error> {
        let rows: Vec<(String, String)> = match self {
            Self::MySql(conn) => {
                sqlx::query_as(
                    "SELECT CAST(column_name AS CHAR), CAST(column_type AS CHAR) \
                     FROM information_schema.columns \
                     WHERE table_schema = ? AND table_name = ? ORDER BY ordinal_position",
                )
                .bind(database)
                .bind(table)
                .fetch_all(conn)
                .await?
            }
            Self::Postgres(conn) => {
                let (schema, table) = templates::split_pg_table(table);
                sqlx::query_as(
                    "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod) \
                     FROM pg_attribute a \
                     JOIN pg_class c ON c.oid = a.attrelid \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = $1 AND c.relname = $2 \
                       AND a.attnum > 0 AND NOT a.attisdropped \
                     ORDER BY a.attnum",
                )
                .bind(schema)
                .bind(table)
                .fetch_all(conn)
                .await?
            }
            Self::Sqlite(conn) => {
                sqlx::query_as("SELECT name, type FROM pragma_table_info(?) ORDER BY cid")
                    .bind(table)
                    .fetch_all(conn)
                    .await?
            }
        };
        Ok(rows
            .into_iter()
            .map(|(name, data_type)| TableColumn {
                name,
                data_type: data_type.to_ascii_lowercase(),
                primary_key: false,
                unique: false,
            })
            .collect())
    }

    async fn ddl(&mut self, database: &str, table: &str) -> Result<String, sqlx::Error> {
        let not_found = || sqlx::Error::Protocol(format!("找不到表 {table}"));
        match self {
            Self::MySql(conn) => {
                let target = templates::qualified_table(Dialect::MySql, database, table);
                let sql = AssertSqlSafe(format!("SHOW CREATE TABLE {target}"));
                let row = sqlx::raw_sql(sql).fetch_optional(conn).await?.ok_or_else(not_found)?;
                // Tables answer (Table, Create Table); views (View, Create View, …).
                let ddl: String = row.try_get_unchecked(1)?;
                Ok(format!("{ddl};"))
            }
            Self::Postgres(conn) => postgres_ddl(conn, table).await?.ok_or_else(not_found),
            Self::Sqlite(conn) => {
                let statements: Vec<String> = sqlx::query_scalar(
                    "SELECT sql FROM sqlite_schema WHERE tbl_name = ? AND sql IS NOT NULL \
                     ORDER BY type NOT IN ('table', 'view'), name",
                )
                .bind(table)
                .fetch_all(conn)
                .await?;
                if statements.is_empty() {
                    return Err(not_found());
                }
                Ok(statements.iter().map(|s| format!("{s};")).collect::<Vec<_>>().join("\n\n"))
            }
        }
    }

    async fn primary_key(&mut self, database: &str, table: &str) -> Result<Vec<String>, sqlx::Error> {
        match self {
            Self::MySql(conn) => {
                sqlx::query_scalar(
                    "SELECT CAST(column_name AS CHAR) FROM information_schema.key_column_usage \
                     WHERE constraint_name = 'PRIMARY' AND table_schema = ? AND table_name = ? \
                     ORDER BY ordinal_position",
                )
                .bind(database)
                .bind(table)
                .fetch_all(conn)
                .await
            }
            Self::Postgres(conn) => {
                let (schema, table) = templates::split_pg_table(table);
                sqlx::query_scalar(
                    "SELECT kcu.column_name::text \
                     FROM information_schema.table_constraints tc \
                     JOIN information_schema.key_column_usage kcu \
                       ON kcu.constraint_schema = tc.constraint_schema \
                      AND kcu.constraint_name = tc.constraint_name \
                     WHERE tc.constraint_type = 'PRIMARY KEY' \
                       AND tc.table_schema = $1 AND tc.table_name = $2 \
                     ORDER BY kcu.ordinal_position",
                )
                .bind(schema)
                .bind(table)
                .fetch_all(conn)
                .await
            }
            Self::Sqlite(conn) => {
                sqlx::query_scalar("SELECT name FROM pragma_table_info(?) WHERE pk > 0 ORDER BY pk")
                    .bind(table)
                    .fetch_all(conn)
                    .await
            }
        }
    }

    /// Column names that participate in a UNIQUE constraint or unique index (deduped).
    async fn unique_columns(
        &mut self,
        database: &str,
        table: &str,
    ) -> Result<Vec<String>, sqlx::Error> {
        match self {
            Self::MySql(conn) => {
                // No ORDER BY: DISTINCT CAST(...) + ORDER BY column_name fails under ONLY_FULL_GROUP_BY.
                let mut cols: Vec<String> = sqlx::query_scalar(
                    "SELECT DISTINCT CAST(column_name AS CHAR) \
                     FROM information_schema.statistics \
                     WHERE non_unique = 0 AND index_name <> 'PRIMARY' \
                       AND table_schema = ? AND table_name = ?",
                )
                .bind(database)
                .bind(table)
                .fetch_all(conn)
                .await?;
                cols.sort();
                Ok(cols)
            }
            Self::Postgres(conn) => {
                let (schema, table) = templates::split_pg_table(table);
                sqlx::query_scalar(
                    "SELECT DISTINCT kcu.column_name::text \
                     FROM information_schema.table_constraints tc \
                     JOIN information_schema.key_column_usage kcu \
                       ON kcu.constraint_schema = tc.constraint_schema \
                      AND kcu.constraint_name = tc.constraint_name \
                     WHERE tc.constraint_type = 'UNIQUE' \
                       AND tc.table_schema = $1 AND tc.table_name = $2 \
                     ORDER BY kcu.column_name",
                )
                .bind(schema)
                .bind(table)
                .fetch_all(conn)
                .await
            }
            Self::Sqlite(conn) => {
                let indexes: Vec<(String, i64, String)> = sqlx::query_as(
                    "SELECT name, \"unique\", origin FROM pragma_index_list(?)",
                )
                .bind(table)
                .fetch_all(&mut *conn)
                .await?;
                let mut columns = Vec::new();
                for (name, unique, origin) in indexes {
                    if unique != 1 || origin == "pk" {
                        continue;
                    }
                    let cols: Vec<String> = sqlx::query_scalar(
                        "SELECT name FROM pragma_index_info(?) ORDER BY seqno",
                    )
                    .bind(&name)
                    .fetch_all(&mut *conn)
                    .await?;
                    for col in cols {
                        if !columns.contains(&col) {
                            columns.push(col);
                        }
                    }
                }
                Ok(columns)
            }
        }
    }

    /// Loads tables of `selected` databases (MySQL), or of the connected database otherwise.
    async fn schema(&mut self, selected: &[String]) -> Result<Vec<DatabaseSchema>, sqlx::Error> {
        match self {
            Self::MySql(conn) => {
                if selected.is_empty() {
                    let names = sqlx::query_scalar(
                        "SELECT CAST(schema_name AS CHAR) FROM information_schema.schemata \
                         ORDER BY schema_name",
                    )
                    .fetch_all(&mut *conn)
                    .await?;
                    let rows = sqlx::query_as(
                        "SELECT CAST(table_schema AS CHAR), CAST(table_name AS CHAR) \
                         FROM information_schema.tables ORDER BY table_schema, table_name",
                    )
                    .fetch_all(&mut *conn)
                    .await?;
                    return Ok(group_tables(names, rows));
                }

                let mut query = sqlx::QueryBuilder::<sqlx::MySql>::new(
                    "SELECT CAST(table_schema AS CHAR), CAST(table_name AS CHAR) \
                     FROM information_schema.tables WHERE table_schema IN (",
                );
                let mut binds = query.separated(", ");
                for db in selected {
                    binds.push_bind(db);
                }
                query.push(") ORDER BY table_schema, table_name");
                let rows = query
                    .build_query_as::<(String, String)>()
                    .fetch_all(&mut *conn)
                    .await?;
                Ok(group_tables(selected.to_vec(), rows))
            }
            Self::Postgres(conn) => {
                let database: String = sqlx::query_scalar("SELECT current_database()::text")
                    .fetch_one(&mut *conn)
                    .await?;
                let rows: Vec<(String, String)> = sqlx::query_as(
                    "SELECT schemaname::text, tablename::text FROM pg_catalog.pg_tables \
                     WHERE schemaname NOT IN ('pg_catalog', 'information_schema') \
                     ORDER BY schemaname, tablename",
                )
                .fetch_all(&mut *conn)
                .await?;
                let tables = rows
                    .into_iter()
                    .map(|(schema, table)| {
                        if schema == "public" {
                            table
                        } else {
                            format!("{schema}.{table}")
                        }
                    })
                    .collect();
                Ok(vec![DatabaseSchema {
                    name: database,
                    tables,
                }])
            }
            Self::Sqlite(conn) => {
                let tables: Vec<String> = sqlx::query_scalar(
                    "SELECT name FROM sqlite_schema \
                     WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
                     ORDER BY name",
                )
                .fetch_all(&mut *conn)
                .await?;
                Ok(vec![DatabaseSchema {
                    name: "main".into(),
                    tables,
                }])
            }
        }
    }
}

type Outcome = (Vec<String>, Vec<String>, Vec<Vec<CellValue>>, u64);

/// Per-column table origin: `(schema.table or table, original column name)`.
type ColumnOriginKey = Option<(String, String)>;

async fn drain<S, Q, R>(mut stream: S, affected: impl Fn(&Q) -> u64) -> Result<(Vec<R>, u64), sqlx::Error>
where
    S: futures_lite::Stream<Item = Result<sqlx::Either<Q, R>, sqlx::Error>> + Unpin,
{
    use futures_lite::StreamExt as _;
    let (mut rows, mut total) = (Vec::new(), 0);
    while let Some(item) = stream.next().await {
        match item? {
            sqlx::Either::Left(result) => total += affected(&result),
            sqlx::Either::Right(row) => rows.push(row),
        }
    }
    Ok((rows, total))
}

/// Without rows, column names/types come from preparing the statement. That can fail
/// for statements that run fine but cannot be prepared, so it is best effort.
///
/// Also returns each column's table origin for catalog type enrichment.
async fn finish<R, S, F, Fut>(
    rows: Vec<R>,
    affected: u64,
    prepare: F,
) -> (Vec<String>, Vec<String>, Vec<Vec<CellValue>>, u64, Vec<ColumnOriginKey>)
where
    R: Row,
    usize: ColumnIndex<R>,
    for<'r> String: Decode<'r, R::Database>,
    for<'r> Vec<u8>: Decode<'r, R::Database>,
    S: Statement,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<S, sqlx::Error>>,
{
    if rows.is_empty() {
        return match prepare().await {
            Ok(statement) => {
                let meta = statement.columns();
                (
                    column_names(meta),
                    driver_column_types(meta),
                    Vec::new(),
                    affected,
                    column_origins(meta),
                )
            }
            Err(_) => (Vec::new(), Vec::new(), Vec::new(), affected, Vec::new()),
        };
    }
    let origins = rows
        .first()
        .map(|row| column_origins(row.columns()))
        .unwrap_or_default();
    let (columns, column_types, rows) = collect_rows(&rows);
    (columns, column_types, rows, affected, origins)
}

fn column_names<C: Column>(columns: &[C]) -> Vec<String> {
    columns.iter().map(|c| c.name().to_string()).collect()
}

fn driver_column_types<C: Column>(columns: &[C]) -> Vec<String> {
    columns
        .iter()
        .map(|c| c.type_info().name().to_ascii_lowercase())
        .collect()
}

fn column_origins<C: Column>(columns: &[C]) -> Vec<ColumnOriginKey> {
    columns
        .iter()
        .map(|c| {
            c.origin()
                .table_column()
                .map(|tc| (tc.table.to_string(), tc.name.to_string()))
        })
        .collect()
}

fn collect_rows<R: Row>(rows: &[R]) -> (Vec<String>, Vec<String>, Vec<Vec<CellValue>>)
where
    usize: ColumnIndex<R>,
    for<'r> String: Decode<'r, R::Database>,
    for<'r> Vec<u8>: Decode<'r, R::Database>,
{
    let Some(first) = rows.first() else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let meta = first.columns();
    let columns = column_names(meta);
    let column_types = driver_column_types(meta);
    let rows = rows
        .iter()
        .map(|row| {
            row.columns()
                .iter()
                .enumerate()
                .map(|(ix, column)| cell(row, ix, column.type_info().name()))
                .collect()
        })
        .collect();
    (columns, column_types, rows)
}

fn apply_type_lookup(
    origins: &[ColumnOriginKey],
    types: &mut [String],
    lookup: &HashMap<(String, String), String>,
) {
    for (ix, origin) in origins.iter().enumerate() {
        let Some((table, column)) = origin else {
            continue;
        };
        if let Some(full) = lookup.get(&(table.clone(), column.clone())) {
            if let Some(slot) = types.get_mut(ix) {
                *slot = full.clone();
            }
        }
    }
}

/// Replace driver type names with `information_schema` `COLUMN_TYPE` (e.g. `varchar(30)`).
async fn enrich_mysql_types(
    conn: &mut MySqlConnection,
    origins: &[ColumnOriginKey],
    types: &mut [String],
) {
    let tables: Vec<String> = origins
        .iter()
        .flatten()
        .map(|(table, _)| table.clone())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    if tables.is_empty() {
        return;
    }
    let mut lookup = HashMap::new();
    for qualified in tables {
        let (schema, table) = match qualified.split_once('.') {
            Some((schema, table)) => (Some(schema.to_string()), table.to_string()),
            None => (None, qualified.clone()),
        };
        let rows: Vec<(String, String)> = if let Some(schema) = schema {
            sqlx::query_as(
                "SELECT CAST(column_name AS CHAR), CAST(column_type AS CHAR) \
                 FROM information_schema.columns \
                 WHERE table_schema = ? AND table_name = ?",
            )
            .bind(schema)
            .bind(&table)
            .fetch_all(&mut *conn)
            .await
            .unwrap_or_default()
        } else {
            sqlx::query_as(
                "SELECT CAST(column_name AS CHAR), CAST(column_type AS CHAR) \
                 FROM information_schema.columns \
                 WHERE table_schema = DATABASE() AND table_name = ?",
            )
            .bind(&table)
            .fetch_all(&mut *conn)
            .await
            .unwrap_or_default()
        };
        for (name, column_type) in rows {
            lookup.insert((qualified.clone(), name), column_type.to_ascii_lowercase());
        }
    }
    apply_type_lookup(origins, types, &lookup);
}

/// Replace driver type names with `format_type` (e.g. `character varying(30)`).
async fn enrich_postgres_types(
    conn: &mut PgConnection,
    origins: &[ColumnOriginKey],
    types: &mut [String],
) {
    let tables: Vec<String> = origins
        .iter()
        .flatten()
        .map(|(table, _)| table.clone())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    if tables.is_empty() {
        return;
    }
    let mut lookup = HashMap::new();
    for qualified in tables {
        let (schema, table) = templates::split_pg_table(&qualified);
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod) \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 \
               AND a.attnum > 0 AND NOT a.attisdropped",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&mut *conn)
        .await
        .unwrap_or_default();
        for (name, column_type) in rows {
            lookup.insert((qualified.clone(), name), column_type.to_ascii_lowercase());
        }
    }
    apply_type_lookup(origins, types, &lookup);
}

/// Replace driver type names with declared `pragma_table_info` types (e.g. `VARCHAR(30)`).
async fn enrich_sqlite_types(
    conn: &mut SqliteConnection,
    origins: &[ColumnOriginKey],
    types: &mut [String],
) {
    let tables: Vec<String> = origins
        .iter()
        .flatten()
        .map(|(table, _)| table.clone())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    if tables.is_empty() {
        return;
    }
    let mut lookup = HashMap::new();
    for table in tables {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT name, type FROM pragma_table_info(?)")
                .bind(&table)
                .fetch_all(&mut *conn)
                .await
                .unwrap_or_default();
        for (name, column_type) in rows {
            if column_type.is_empty() {
                continue;
            }
            lookup.insert((table.clone(), name), column_type.to_ascii_lowercase());
        }
    }
    apply_type_lookup(origins, types, &lookup);
}

fn cell<R: Row>(row: &R, ix: usize, type_name: &str) -> CellValue
where
    usize: ColumnIndex<R>,
    for<'r> String: Decode<'r, R::Database>,
    for<'r> Vec<u8>: Decode<'r, R::Database>,
{
    if row.try_get_raw(ix).map_or(true, |v| v.is_null()) {
        return CellValue::Null;
    }
    let type_name = type_name.to_ascii_uppercase();
    // PostgreSQL BYTEA already arrives as `\x..` text.
    let is_binary = type_name.contains("BLOB") || type_name.contains("BINARY");
    let text = match row.try_get_unchecked::<String, _>(ix) {
        Ok(text) if !is_binary => text,
        _ => {
            return match row.try_get_unchecked::<Vec<u8>, _>(ix) {
                Ok(bytes) => CellValue::Text(format!("<二进制 {} 字节>", bytes.len())),
                Err(_) => CellValue::Text("<无法显示>".into()),
            };
        }
    };
    let is_int = type_name.contains("INT") && !type_name.contains("INTERVAL") && !type_name.contains("POINT");
    let is_float = ["FLOAT", "DOUBLE", "REAL"].iter().any(|t| type_name.contains(t));
    if is_int && let Ok(v) = text.parse() {
        CellValue::Int(v)
    } else if is_float && let Ok(v) = text.parse() {
        CellValue::Float(v)
    } else {
        CellValue::Text(text)
    }
}

/// PostgreSQL has no `SHOW CREATE TABLE`, so this assembles one from the catalog:
/// columns, constraints and the indexes not backing a constraint. `None` if missing.
async fn postgres_ddl(conn: &mut PgConnection, table: &str) -> Result<Option<String>, sqlx::Error> {
    let (schema, name) = templates::split_pg_table(table);
    let target = templates::qualified_table(Dialect::PostgreSql, "", table);
    let Some((oid, kind)) = sqlx::query_as::<_, (i64, String)>(
        "SELECT c.oid::int8, c.relkind::text FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2",
    )
    .bind(schema)
    .bind(name)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };

    if kind == "v" || kind == "m" {
        let definition: String = sqlx::query_scalar("SELECT pg_get_viewdef($1::int8::oid, true)")
            .bind(oid)
            .fetch_one(&mut *conn)
            .await?;
        let create = if kind == "m" { "CREATE MATERIALIZED VIEW" } else { "CREATE VIEW" };
        return Ok(Some(format!("{create} {target} AS\n{}", definition.trim_end())));
    }

    let columns: Vec<(String, String, Option<String>, bool, String, String)> = sqlx::query_as(
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), \
                pg_get_expr(d.adbin, d.adrelid), a.attnotnull, \
                a.attidentity::text, a.attgenerated::text \
         FROM pg_attribute a \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = $1::int8::oid AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
    )
    .bind(oid)
    .fetch_all(&mut *conn)
    .await?;
    // `n` is the NOT NULL constraint of PostgreSQL 18+, already on the columns.
    let constraints: Vec<(String, String)> = sqlx::query_as(
        "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint \
         WHERE conrelid = $1::int8::oid AND contype <> 'n' \
         ORDER BY contype <> 'p', conname",
    )
    .bind(oid)
    .fetch_all(&mut *conn)
    .await?;
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i \
         WHERE i.indrelid = $1::int8::oid \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = i.indexrelid) \
         ORDER BY i.indexrelid",
    )
    .bind(oid)
    .fetch_all(&mut *conn)
    .await?;

    let quote = |ident: &str| templates::quote_ident(Dialect::PostgreSql, ident);
    let mut lines: Vec<String> = columns
        .into_iter()
        .map(|(column, data_type, default, not_null, identity, generated)| {
            let mut line = format!("{} {data_type}", quote(&column));
            match (identity.as_str(), generated.as_str(), default) {
                ("a", _, _) => line.push_str(" GENERATED ALWAYS AS IDENTITY"),
                ("d", _, _) => line.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
                (_, "s", Some(expr)) => line.push_str(&format!(" GENERATED ALWAYS AS ({expr}) STORED")),
                (_, _, Some(default)) => line.push_str(&format!(" DEFAULT {default}")),
                _ => {}
            }
            if not_null && identity.is_empty() {
                line.push_str(" NOT NULL");
            }
            line
        })
        .collect();
    lines.extend(
        constraints
            .into_iter()
            .map(|(name, definition)| format!("CONSTRAINT {} {definition}", quote(&name))),
    );
    let mut ddl = format!("CREATE TABLE {target} (\n    {}\n);", lines.join(",\n    "));
    for index in indexes {
        ddl.push_str(&format!("\n\n{index};"));
    }
    Ok(Some(ddl))
}

/// `~` or `~/…` resolved against the home directory, as a shell would.
fn expand_home(path: &str) -> std::path::PathBuf {
    let path = path.trim();
    let rest = match path.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with(['/', std::path::MAIN_SEPARATOR]) => &rest[1..],
        _ => return path.into(),
    };
    match dirs::home_dir() {
        Some(home) if rest.is_empty() => home,
        Some(home) => home.join(rest),
        None => path.into(),
    }
}

fn group_tables(databases: Vec<String>, rows: Vec<(String, String)>) -> Vec<DatabaseSchema> {
    let mut schema: Vec<DatabaseSchema> = databases
        .into_iter()
        .map(|name| DatabaseSchema {
            name,
            tables: Vec::new(),
        })
        .collect();
    for (database, table) in rows {
        if let Some(db) = schema.iter_mut().find(|db| db.name == database) {
            db.tables.push(table);
        }
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::executable_statements;
    use futures_lite::future::block_on;

    fn sqlite(path: &std::path::Path) -> ConnectionConfig {
        ConnectionConfig {
            name: "test".into(),
            kind: Dialect::Sqlite,
            target: ConnectionTarget::File {
                path: path.to_string_lossy().into_owned(),
            },
        }
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rss-{}-{name}", std::process::id()))
    }

    fn create_db(path: &std::path::Path) {
        block_on(async {
            let options = SqliteConnectOptions::new().filename(path).create_if_missing(true);
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            conn.execute("CREATE TABLE users (id INTEGER); CREATE VIEW v_users AS SELECT * FROM users")
                .await
                .unwrap();
            conn.close().await.unwrap();
        });
    }

    #[test]
    fn sqlite_valid_file() {
        let path = temp_path("ok.db");
        create_db(&path);
        let info = block_on(test_connection(sqlite(&path))).unwrap();
        assert!(info.server_version.starts_with("SQLite 3."));
        assert!(info.databases.is_empty());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn sqlite_schema_lists_tables_and_views() {
        let path = temp_path("schema.db");
        create_db(&path);
        let schema = block_on(load_schema(sqlite(&path))).unwrap();
        assert_eq!(
            schema,
            vec![DatabaseSchema {
                name: "main".into(),
                tables: vec!["users".into(), "v_users".into()],
            }]
        );
        std::fs::remove_file(path).ok();
    }

    /// Edits one row through a generated UPDATE and checks only that row changed.
    fn assert_row_update(config: ConnectionConfig, database: &str, table: &str) {
        let kind = config.kind;
        let meta = block_on(table_meta(config.clone(), database.into(), table.into())).unwrap();
        assert_eq!(meta.primary_key, ["org", "id"]);
        assert_eq!(meta.columns, ["org", "id", "name", "note"]);
        let sql = crate::sql::row_update::update_row_sql(
            kind,
            database,
            table,
            &[("name".into(), Some("it's \\ ok".into())), ("note".into(), None)],
            &[("org".into(), "1".into()), ("id".into(), "2".into())],
        );
        let run = block_on(run_statements(config.clone(), Some(database.into()), vec![sql])).unwrap();
        assert_eq!(run.rows_affected, 1);
        let select = format!(
            "SELECT name, note FROM {} ORDER BY id",
            crate::sql::templates::qualified_table(kind, database, table)
        );
        let rows = block_on(run_query(config, Some(database.into()), select)).unwrap().rows;
        assert_eq!(
            rows,
            [
                [CellValue::Text("a".into()), CellValue::Text("x".into())],
                [CellValue::Text("it's \\ ok".into()), CellValue::Null],
            ]
        );
    }

    const ROW_UPDATE_TABLE: &str = "(org INTEGER, id INTEGER, name TEXT, note TEXT, PRIMARY KEY (org, id))";
    const ROW_UPDATE_ROWS: &str = "VALUES (1, 1, 'a', 'x'), (1, 2, 'b', 'y')";

    #[test]
    fn sqlite_edits_row_by_primary_key() {
        let path = temp_path("edit.db");
        create_db(&path);
        block_on(run_statements(
            sqlite(&path),
            None,
            vec![
                format!("CREATE TABLE t {ROW_UPDATE_TABLE}"),
                format!("INSERT INTO t {ROW_UPDATE_ROWS}"),
            ],
        ))
        .unwrap();
        assert_row_update(sqlite(&path), "main", "t");
        let users = block_on(table_meta(sqlite(&path), "main".into(), "users".into())).unwrap();
        assert!(users.primary_key.is_empty());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn sqlite_table_meta_lists_unique_columns() {
        let path = temp_path("unique_meta.db");
        block_on(async {
            let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            conn.execute(
                "CREATE TABLE t (
                    id INTEGER PRIMARY KEY,
                    email TEXT NOT NULL UNIQUE,
                    a TEXT,
                    b TEXT,
                    UNIQUE (a, b)
                )",
            )
            .await
            .unwrap();
            conn.close().await.unwrap();
        });
        let meta = block_on(table_meta(sqlite(&path), "main".into(), "t".into())).unwrap();
        assert_eq!(meta.primary_key, ["id"]);
        let mut unique = meta.unique_columns;
        unique.sort();
        assert_eq!(unique, ["a", "b", "email"]);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn sqlite_ddl_includes_indexes() {
        let path = temp_path("ddl.db");
        create_db(&path);
        block_on(run_statements(
            sqlite(&path),
            None,
            vec!["CREATE INDEX users_id ON users (id)".into()],
        ))
        .unwrap();
        let ddl = block_on(table_ddl(sqlite(&path), "main".into(), "users".into())).unwrap();
        assert_eq!(ddl, "CREATE TABLE users (id INTEGER);\n\nCREATE INDEX users_id ON users (id);");
        let view = block_on(table_ddl(sqlite(&path), "main".into(), "v_users".into())).unwrap();
        assert_eq!(view, "CREATE VIEW v_users AS SELECT * FROM users;");
        let missing = block_on(table_ddl(sqlite(&path), "main".into(), "nope".into()));
        assert!(missing.unwrap_err().contains("nope"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn sqlite_table_columns_in_order() {
        let path = temp_path("columns.db");
        block_on(async {
            let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            conn.execute("CREATE TABLE t (id INTEGER, \"full name\" TEXT, age INTEGER)")
                .await
                .unwrap();
            conn.close().await.unwrap();
        });
        let columns = block_on(table_columns(sqlite(&path), "main".into(), "t".into())).unwrap();
        assert_eq!(
            columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["id", "full name", "age"]
        );
        assert_eq!(
            columns.iter().map(|c| c.data_type.as_str()).collect::<Vec<_>>(),
            ["integer", "text", "integer"]
        );
        let missing = block_on(table_columns(sqlite(&path), "main".into(), "nope".into())).unwrap();
        assert!(missing.is_empty());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn sqlite_runs_statements_in_order() {
        let path = temp_path("run.db");
        create_db(&path);
        let run = |sql: &[&str]| {
            block_on(run_statements(
                sqlite(&path),
                Some("ignored".into()),
                sql.iter().map(|s| s.to_string()).collect(),
            ))
        };

        let inserted = run(&["INSERT INTO users VALUES (1)", "INSERT INTO users VALUES (2), (3)"]).unwrap();
        assert_eq!((inserted.executed, inserted.rows_affected), (2, 2));
        assert!(inserted.result.columns.is_empty());

        let selected = run(&["UPDATE users SET id = id * 10 WHERE id > 1", "SELECT id FROM users ORDER BY id"])
            .unwrap();
        assert_eq!(selected.result.columns, ["id"]);
        assert_eq!(
            selected.result.rows,
            [[CellValue::Int(1)], [CellValue::Int(20)], [CellValue::Int(30)]]
        );

        let error = run(&["SELECT 1", "SELECT * FROM missing"]).err().unwrap();
        assert!(error.starts_with("第 2 条语句失败："), "{error}");
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn sqlite_query_reads_every_type() {
        let path = temp_path("query.db");
        block_on(async {
            let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            conn.execute(
                "CREATE TABLE t (id INTEGER, score REAL, name TEXT, note TEXT, data BLOB); \
                 INSERT INTO t VALUES (1, 2.5, '张三', NULL, x'000102'); \
                 CREATE TABLE empty (a INTEGER, b TEXT);",
            )
            .await
            .unwrap();
            conn.close().await.unwrap();
        });

        let sql = preview_sql(Dialect::Sqlite, "main", "t", 100);
        let result = block_on(run_query(sqlite(&path), None, sql)).unwrap();
        assert_eq!(result.columns, ["id", "score", "name", "note", "data"]);
        assert_eq!(
            result.rows,
            vec![vec![
                CellValue::Int(1),
                CellValue::Float(2.5),
                CellValue::Text("张三".into()),
                CellValue::Null,
                CellValue::Text("<二进制 3 字节>".into()),
            ]]
        );

        let sql = preview_sql(Dialect::Sqlite, "main", "empty", 100);
        let empty = block_on(run_query(sqlite(&path), None, sql)).unwrap();
        assert_eq!(empty.columns, ["a", "b"]);
        assert!(empty.rows.is_empty());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn preview_sql_quotes_identifiers() {
        assert_eq!(
            preview_sql(Dialect::MySql, "shop", "or`ders", 10),
            "SELECT * FROM `shop`.`or``ders` LIMIT 10;"
        );
        assert_eq!(
            preview_sql(Dialect::PostgreSql, "db", "users", 10),
            "SELECT * FROM \"public\".\"users\" LIMIT 10;"
        );
        assert_eq!(
            preview_sql(Dialect::PostgreSql, "db", "audit.log", 10),
            "SELECT * FROM \"audit\".\"log\" LIMIT 10;"
        );
        assert_eq!(
            preview_sql(Dialect::Sqlite, "main", "a\"b", 10),
            "SELECT * FROM \"a\"\"b\" LIMIT 10;"
        );
    }

    #[test]
    fn sqlite_missing_file_fails() {
        assert!(block_on(test_connection(sqlite(&temp_path("missing.db")))).is_err());
    }

    #[test]
    fn sqlite_non_database_file_fails() {
        let path = temp_path("garbage.db");
        std::fs::write(&path, b"this is definitely not a sqlite database file").unwrap();
        assert!(block_on(test_connection(sqlite(&path))).is_err());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn refused_server_reports_error() {
        let config = ConnectionConfig {
            name: "test".into(),
            kind: Dialect::MySql,
            target: ConnectionTarget::Server {
                host: "127.0.0.1".into(),
                port: 1,
                user: "root".into(),
                password: String::new(),
                save_password: false,
                databases: Vec::new(),
            },
        };
        let error = block_on(test_connection(config)).err().unwrap();
        assert!(!error.is_empty());
    }

    /// `RSS_TEST_MYSQL` / `RSS_TEST_POSTGRES` = `host:port:user:password`.
    fn server_from_env(var: &str, kind: Dialect, databases: &[&str]) -> Option<ConnectionConfig> {
        let value = std::env::var(var).ok()?;
        let mut parts = value.splitn(4, ':');
        let (host, port, user, password) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        Some(ConnectionConfig {
            name: "test".into(),
            kind,
            target: ConnectionTarget::Server {
                host: host.into(),
                port: port.parse().ok()?,
                user: user.into(),
                password: password.into(),
                save_password: false,
                databases: databases.iter().map(|db| db.to_string()).collect(),
            },
        })
    }

    #[test]
    #[ignore = "needs RSS_TEST_MYSQL"]
    fn mysql_server() {
        let config = server_from_env("RSS_TEST_MYSQL", Dialect::MySql, &[]).unwrap();
        let info = block_on(test_connection(config.clone())).unwrap();
        assert!(info.server_version.starts_with("MySQL "));
        assert!(info.databases.iter().any(|db| db == "information_schema"));

        let schema = block_on(load_schema(config)).unwrap();
        assert!(schema.iter().any(|db| db.name == "mysql" && !db.tables.is_empty()));

        let two = server_from_env("RSS_TEST_MYSQL", Dialect::MySql, &["sys", "mysql"]).unwrap();
        let schema = block_on(load_schema(two)).unwrap();
        let names: Vec<_> = schema.iter().map(|db| db.name.as_str()).collect();
        assert_eq!(names, ["sys", "mysql"]);
        assert!(schema[1].tables.iter().any(|t| t == "user"));

        let config = server_from_env("RSS_TEST_MYSQL", Dialect::MySql, &[]).unwrap();
        let sql = "SELECT 1 AS i, CAST(2.5 AS DOUBLE) AS f, CAST(3.10 AS DECIMAL(5,2)) AS d, \
                   TIMESTAMP '2024-01-02 03:04:05' AS ts, NULL AS n, 'x' AS s";
        let result = block_on(run_query(config.clone(), None, sql.into())).unwrap();
        assert_eq!(
            result.rows[0],
            vec![
                CellValue::Int(1),
                CellValue::Float(2.5),
                CellValue::Text("3.10".into()),
                CellValue::Text("2024-01-02 03:04:05".into()),
                CellValue::Null,
                CellValue::Text("x".into()),
            ]
        );
        let preview = preview_sql(Dialect::MySql, "mysql", "user", 5);
        let result = block_on(run_query(config.clone(), Some("mysql".into()), preview)).unwrap();
        assert!(result.columns.iter().any(|c| c.eq_ignore_ascii_case("user")));
        assert!(!result.rows.is_empty());

        let columns = block_on(table_columns(config.clone(), "mysql".into(), "db".into())).unwrap();
        let names: Vec<_> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(&names[..3], ["Host", "Db", "User"]);
        assert!(!columns[0].data_type.is_empty());

        block_on(run_statements(
            config.clone(),
            None,
            vec![
                "DROP DATABASE IF EXISTS rss_test".into(),
                "CREATE DATABASE rss_test".into(),
                format!("CREATE TABLE rss_test.t {ROW_UPDATE_TABLE}"),
                format!("INSERT INTO rss_test.t {ROW_UPDATE_ROWS}"),
            ],
        ))
        .unwrap();
        assert_row_update(config.clone(), "rss_test", "t");

        let ddl = block_on(table_ddl(config, "rss_test".into(), "t".into())).unwrap();
        assert!(ddl.starts_with("CREATE TABLE `t` ("), "{ddl}");
        assert!(ddl.contains("PRIMARY KEY (`org`,`id`)"), "{ddl}");
        assert!(ddl.ends_with(';'), "{ddl}");
    }

    #[test]
    #[ignore = "needs RSS_TEST_POSTGRES"]
    fn postgres_server() {
        let config = server_from_env("RSS_TEST_POSTGRES", Dialect::PostgreSql, &[]).unwrap();
        let info = block_on(test_connection(config)).unwrap();
        assert!(info.server_version.starts_with("PostgreSQL "));
        assert!(info.databases.iter().any(|db| db == "postgres"));

        let selected = info.databases.iter().map(String::as_str).collect::<Vec<_>>();
        let all = server_from_env("RSS_TEST_POSTGRES", Dialect::PostgreSql, &selected).unwrap();
        let schema = block_on(load_schema(all)).unwrap();
        let names: Vec<_> = schema.iter().map(|db| db.name.as_str()).collect();
        assert_eq!(names, selected);

        let config = server_from_env("RSS_TEST_POSTGRES", Dialect::PostgreSql, &[]).unwrap();
        let sql = "SELECT 1::int8 AS i, 2.5::float8 AS f, 3.10::numeric AS d, \
                   '2024-01-02 03:04:05'::timestamp AS ts, NULL::text AS n, true AS b";
        let result = block_on(run_query(config.clone(), Some("postgres".into()), sql.into())).unwrap();
        assert_eq!(
            result.rows[0],
            vec![
                CellValue::Int(1),
                CellValue::Float(2.5),
                CellValue::Text("3.10".into()),
                CellValue::Text("2024-01-02 03:04:05".into()),
                CellValue::Null,
                CellValue::Text("t".into()),
            ]
        );
        let empty = block_on(run_query(
            config.clone(),
            Some("postgres".into()),
            "SELECT 1 AS a WHERE false".into(),
        ))
        .unwrap();
        assert_eq!(empty.columns, ["a"]);

        block_on(run_statements(
            config.clone(),
            Some("postgres".into()),
            vec![
                "DROP SCHEMA IF EXISTS rss_test CASCADE".into(),
                "CREATE SCHEMA rss_test".into(),
                "CREATE TABLE rss_test.t (id int, name text)".into(),
            ],
        ))
        .unwrap();
        let columns =
            block_on(table_columns(config.clone(), "postgres".into(), "rss_test.t".into())).unwrap();
        assert_eq!(
            columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["id", "name"]
        );
        assert!(columns.iter().all(|c| !c.data_type.is_empty()));

        block_on(run_statements(
            config.clone(),
            Some("postgres".into()),
            vec![
                format!("CREATE TABLE rss_test.e {ROW_UPDATE_TABLE}"),
                format!("INSERT INTO rss_test.e {ROW_UPDATE_ROWS}"),
            ],
        ))
        .unwrap();
        assert_row_update(config.clone(), "postgres", "rss_test.e");

        let run = |sql: Vec<String>| {
            block_on(run_statements(config.clone(), Some("postgres".into()), sql)).unwrap()
        };
        run(vec![
            "CREATE TABLE rss_test.d (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
             email text NOT NULL UNIQUE, score numeric(5,2) DEFAULT 0, \
             doubled numeric GENERATED ALWAYS AS (score * 2) STORED)"
                .into(),
            "CREATE INDEX d_score ON rss_test.d (score)".into(),
            "CREATE VIEW rss_test.dv AS SELECT id FROM rss_test.d".into(),
        ]);
        let ddl = block_on(table_ddl(config.clone(), "postgres".into(), "rss_test.d".into())).unwrap();
        assert!(ddl.starts_with("CREATE TABLE \"rss_test\".\"d\" (\n    \"id\" integer GENERATED ALWAYS AS IDENTITY,"), "{ddl}");
        assert!(ddl.contains("\"score\" numeric(5,2) DEFAULT 0"), "{ddl}");
        assert!(ddl.contains("\"doubled\" numeric GENERATED ALWAYS AS ((score * (2)::numeric)) STORED"), "{ddl}");
        assert!(ddl.contains("PRIMARY KEY (id)"), "{ddl}");
        assert!(ddl.contains("UNIQUE (email)"), "{ddl}");
        assert!(ddl.contains("CREATE INDEX d_score ON rss_test.d USING btree (score);"), "{ddl}");
        // The generated DDL recreates the table elsewhere.
        let copy = ddl
            .replace("\"rss_test\".\"d\"", "\"rss_copy\".\"d\"")
            .replace("ON rss_test.d", "ON rss_copy.d");
        run(vec!["DROP SCHEMA IF EXISTS rss_copy CASCADE".into(), "CREATE SCHEMA rss_copy".into()]);
        run(executable_statements(&copy));
        let view = block_on(table_ddl(config, "postgres".into(), "rss_test.dv".into())).unwrap();
        assert!(view.starts_with("CREATE VIEW \"rss_test\".\"dv\" AS\n SELECT id"), "{view}");
    }

    #[test]
    fn sqlite_reloads_tables() {
        let path = temp_path("reload.db");
        block_on(async {
            let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            conn.execute("CREATE TABLE b (id INTEGER); CREATE TABLE a (id INTEGER)").await.unwrap();
        });
        let tables = block_on(load_tables(sqlite(&path), "main".into())).unwrap();
        assert_eq!(tables, vec!["a", "b"]);

        block_on(run_statements(sqlite(&path), None, vec!["DROP TABLE a".into()])).unwrap();
        assert_eq!(block_on(load_tables(sqlite(&path), "main".into())).unwrap(), vec!["b"]);
    }

    #[test]
    fn expands_home_in_sqlite_paths() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~/.config/studio.db"), home.join(".config/studio.db"));
        assert_eq!(expand_home(" ~ "), home);
        assert_eq!(expand_home("~other/x.db"), std::path::PathBuf::from("~other/x.db"));
        assert_eq!(expand_home("/tmp/x.db"), std::path::PathBuf::from("/tmp/x.db"));

        let missing = block_on(test_connection(sqlite(std::path::Path::new("~/rss-no-such.db"))));
        let error = missing.err().unwrap();
        assert!(error.contains(&home.join("rss-no-such.db").display().to_string()), "{error}");
    }

    #[test]
    fn groups_tables_by_database_keeping_empty_ones() {
        let schema = group_tables(
            vec!["a".into(), "b".into()],
            vec![("a".into(), "t1".into()), ("a".into(), "t2".into())],
        );
        assert_eq!(schema[0].tables, vec!["t1", "t2"]);
        assert!(schema[1].tables.is_empty());
    }
}
