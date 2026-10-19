//! Local persistence: saved connections live in a SQLite file under the user's data
//! directory. Passwords the user chose to save are stored there in plain text.

use std::path::PathBuf;

use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{Connection as _, Row as _};

use crate::models::{ConnectionConfig, ConnectionTarget};
use crate::sql::Dialect;

const CONFIG_DIR: &str = ".config";
const DB_FILE: &str = "studio.db";

/// Schema changes in order; `PRAGMA user_version` records how many have been applied.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE t_connection (
    f_id            INTEGER PRIMARY KEY AUTOINCREMENT,
    f_name          TEXT    NOT NULL,
    f_kind          TEXT    NOT NULL,
    f_host          TEXT,
    f_port          INTEGER,
    f_user          TEXT,
    f_file_path     TEXT,
    f_databases     TEXT    NOT NULL DEFAULT '[]',
    f_save_password INTEGER NOT NULL DEFAULT 1,
    f_sort_order    INTEGER NOT NULL,
    f_created_at    TEXT    NOT NULL DEFAULT (datetime('now')),
    f_updated_at    TEXT    NOT NULL DEFAULT (datetime('now')),
    f_last_used_at  TEXT
)",
    "ALTER TABLE t_connection ADD COLUMN f_password TEXT",
    // Rebuilt to document the columns and keep the password next to the user.
    "CREATE TABLE t_connection_new (
    f_id            INTEGER PRIMARY KEY AUTOINCREMENT, -- 连接 ID，自增，删除后不复用
    f_name          TEXT    NOT NULL,                  -- 连接名称
    f_kind          TEXT    NOT NULL,                  -- 数据库类型：mysql / postgresql / sqlite
    f_host          TEXT,                              -- 主机地址（SQLite 为空）
    f_port          INTEGER,                           -- 端口（SQLite 为空）
    f_user          TEXT,                              -- 用户名（SQLite 为空）
    f_password      TEXT,                              -- 密码，明文；未勾选保存密码时为空
    f_save_password INTEGER NOT NULL DEFAULT 1,        -- 是否保存密码：1 保存，0 不保存
    f_file_path     TEXT,                              -- SQLite 数据库文件路径，支持 ~
    f_databases     TEXT    NOT NULL DEFAULT '[]',     -- 要显示的数据库，JSON 数组；空数组表示全部
    f_sort_order    INTEGER NOT NULL,                  -- 在数据源列表中的排序，越小越靠前
    f_created_at    TEXT    NOT NULL DEFAULT (datetime('now')), -- 创建时间（UTC）
    f_updated_at    TEXT    NOT NULL DEFAULT (datetime('now')), -- 最后修改时间（UTC）
    f_last_used_at  TEXT                               -- 最后一次连接成功的时间（UTC）
);
INSERT INTO t_connection_new
    (f_id, f_name, f_kind, f_host, f_port, f_user, f_password, f_save_password, f_file_path,
     f_databases, f_sort_order, f_created_at, f_updated_at, f_last_used_at)
SELECT f_id, f_name, f_kind, f_host, f_port, f_user, f_password, f_save_password, f_file_path,
       f_databases, f_sort_order, f_created_at, f_updated_at, f_last_used_at
FROM t_connection;
-- Keep the AUTOINCREMENT high-water mark so deleted ids stay retired.
CREATE TEMP TABLE t_seq AS SELECT seq FROM sqlite_sequence WHERE name = 't_connection';
DROP TABLE t_connection;
ALTER TABLE t_connection_new RENAME TO t_connection;
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT seq FROM temp.t_seq), 0))
WHERE name = 't_connection';
DROP TABLE temp.t_seq;",
    "CREATE TABLE t_query_history (
    f_id              INTEGER PRIMARY KEY AUTOINCREMENT, -- 历史记录 ID
    f_sql             TEXT    NOT NULL,                  -- 执行的 SQL
    f_connection_name TEXT    NOT NULL,                  -- 执行时使用的连接名称
    f_kind            TEXT    NOT NULL,                  -- 数据库类型：mysql / postgresql / sqlite
    f_database        TEXT    NOT NULL DEFAULT '',       -- 执行时使用的数据库
    f_remark          TEXT,                              -- 备注（别名），为空表示没有备注
    f_run_count       INTEGER NOT NULL DEFAULT 1,        -- 执行次数
    f_created_at      TEXT    NOT NULL DEFAULT (datetime('now')), -- 首次执行时间（UTC）
    f_executed_at     TEXT    NOT NULL DEFAULT (datetime('now'))  -- 最近一次执行时间（UTC）
);
-- 同一连接、同一数据库下的同一条 SQL 只保留一条记录，再次执行时更新次数和时间
CREATE UNIQUE INDEX uk_query_history_sql ON t_query_history (f_sql, f_connection_name, f_database);
CREATE INDEX idx_query_history_executed_at ON t_query_history (f_executed_at);",
    "CREATE TABLE t_setting (
    f_key        TEXT PRIMARY KEY,                        -- 配置项名称，例如 editor_sql（SQL 编辑区内容）
    f_value      TEXT NOT NULL,                           -- 配置项的值
    f_updated_at TEXT NOT NULL DEFAULT (datetime('now'))  -- 最后修改时间（UTC）
);",
    "CREATE TABLE t_saved_sql (
    f_id         INTEGER PRIMARY KEY AUTOINCREMENT,       -- 已保存 SQL 的 ID
    f_name       TEXT    NOT NULL,                        -- 名称，按名称保存时同名覆盖
    f_sql        TEXT    NOT NULL,                        -- SQL 内容（保存时 SQL 编辑区的全部内容）
    f_created_at TEXT    NOT NULL DEFAULT (datetime('now')), -- 首次保存时间（UTC）
    f_updated_at TEXT    NOT NULL DEFAULT (datetime('now'))  -- 最后保存时间（UTC）
);
CREATE UNIQUE INDEX uk_saved_sql_name ON t_saved_sql (f_name);",
];

/// Setting holding the SQL editor's text, restored on the next start.
pub const EDITOR_SQL_SETTING: &str = "editor_sql";

/// Byte offset of the SQL editor caret, restored on the next start.
pub const EDITOR_SQL_CURSOR_SETTING: &str = "editor_sql_cursor";

/// SQL editor viewport scroll offset (`x,y` pixels), restored on the next start.
pub const EDITOR_SQL_SCROLL_SETTING: &str = "editor_sql_scroll";

/// Last selected connection's `t_connection.f_id`, restored on the next start.
pub const LAST_CONNECTION_ID_SETTING: &str = "last_connection_id";

/// Last selected database name (paired with [`LAST_CONNECTION_ID_SETTING`]).
pub const LAST_DATABASE_SETTING: &str = "last_database";

/// Left sidebar, right detail panel, and bottom terminal visibility.
pub const WORKSPACE_PANEL_LAYOUT_SETTING: &str = "workspace_panel_layout";

/// How many of the most recent history entries are loaded.
pub const HISTORY_LIMIT: i64 = 1000;

/// A connection read back from the store.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredConnection {
    pub id: i64,
    pub config: ConnectionConfig,
}

/// One SQL history entry; times are local, formatted `YYYY-MM-DD HH:MM:SS`.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryRecord {
    pub id: i64,
    pub sql: String,
    pub connection_name: String,
    pub kind: Dialect,
    pub database: String,
    pub remark: Option<String>,
    pub run_count: i64,
    pub executed_at: String,
}

const HISTORY_COLUMNS: &str = "f_id, f_sql, f_connection_name, f_kind, f_database, f_remark, f_run_count,
     datetime(f_executed_at, 'localtime') AS f_executed_at";

fn history_record(row: &sqlx::sqlite::SqliteRow) -> HistoryRecord {
    HistoryRecord {
        id: row.get("f_id"),
        sql: row.get("f_sql"),
        connection_name: row.get("f_connection_name"),
        kind: kind_from_str(row.get("f_kind")).unwrap_or_default(),
        database: row.get("f_database"),
        remark: row.get("f_remark"),
        run_count: row.get("f_run_count"),
        executed_at: row.get("f_executed_at"),
    }
}

/// A named SQL saved from the editor; `updated_at` is local, `YYYY-MM-DD HH:MM:SS`.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSql {
    pub id: i64,
    pub name: String,
    pub sql: String,
    pub updated_at: String,
}

const SAVED_SQL_COLUMNS: &str = "f_id, f_name, f_sql, datetime(f_updated_at, 'localtime') AS f_updated_at";

fn saved_sql(row: &sqlx::sqlite::SqliteRow) -> SavedSql {
    SavedSql {
        id: row.get("f_id"),
        name: row.get("f_name"),
        sql: row.get("f_sql"),
        updated_at: row.get("f_updated_at"),
    }
}

/// Handle to the store file; every operation opens its own short-lived connection.
#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    /// `~/.config/studio.db` on every platform.
    pub fn default_location() -> Result<Self, String> {
        let home = dirs::home_dir().ok_or("找不到用户主目录")?;
        Ok(Self::at(home.join(CONFIG_DIR).join(DB_FILE)))
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    #[cfg(test)]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Opens the file, creating and migrating it as needed. A file SQLite reports as not a
    /// database or as corrupt is moved aside (`studio.db.bak-<unix time>`) and replaced by
    /// a fresh one, so a damaged store never keeps the app from starting. Any other
    /// failure is returned as is and leaves the file alone.
    pub async fn open_or_reset(&self) -> Result<Option<PathBuf>, String> {
        match self.open().await {
            Ok(conn) => {
                _ = conn.close().await;
                Ok(None)
            }
            Err(OpenError::Damaged(error)) if self.path.exists() => {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let backup = self.path.with_extension(format!("db.bak-{secs}"));
                std::fs::rename(&self.path, &backup)
                    .map_err(|e| format!("本地存储损坏（{error}），且无法备份：{e}"))?;
                self.connect().await?.close().await.map_err(|e| e.to_string())?;
                Ok(Some(backup))
            }
            Err(error) => Err(error.into_message()),
        }
    }

    async fn connect(&self) -> Result<SqliteConnection, String> {
        self.open().await.map_err(OpenError::into_message)
    }

    async fn open(&self) -> Result<SqliteConnection, OpenError> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| {
                OpenError::Other(format!("无法创建目录 {}：{e}", dir.display()))
            })?;
        }
        let options = SqliteConnectOptions::new()
            .filename(&self.path)
            .create_if_missing(true);
        let mut conn = SqliteConnection::connect_with(&options)
            .await
            .map_err(|e| OpenError::of(&e, format!("无法打开本地存储 {}：{e}", self.path.display())))?;
        migrate(&mut conn)
            .await
            .map_err(|e| OpenError::of(&e, format!("本地存储升级失败：{e}")))?;
        // It may hold plain-text passwords.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(conn)
    }

    /// All connections in display order.
    pub async fn list_connections(&self) -> Result<Vec<StoredConnection>, String> {
        let mut conn = self.connect().await?;
        let rows = sqlx::query(
            "SELECT f_id, f_name, f_kind, f_host, f_port, f_user, f_password, f_file_path,
                    f_databases, f_save_password
             FROM t_connection ORDER BY f_sort_order, f_id",
        )
        .fetch_all(&mut conn)
        .await
        .map_err(|e| e.to_string())?;
        rows.iter()
            .map(|row| {
                let id: i64 = row.get("f_id");
                let kind = kind_from_str(row.get("f_kind"))
                    .ok_or_else(|| format!("连接 {id} 的类型无法识别"))?;
                let target = if kind == Dialect::Sqlite {
                    ConnectionTarget::File {
                        path: row.get::<Option<String>, _>("f_file_path").unwrap_or_default(),
                    }
                } else {
                    let databases: String = row.get("f_databases");
                    ConnectionTarget::Server {
                        host: row.get::<Option<String>, _>("f_host").unwrap_or_default(),
                        port: row
                            .get::<Option<i64>, _>("f_port")
                            .and_then(|p| u16::try_from(p).ok())
                            .or(kind.default_port())
                            .unwrap_or_default(),
                        user: row.get::<Option<String>, _>("f_user").unwrap_or_default(),
                        password: row.get::<Option<String>, _>("f_password").unwrap_or_default(),
                        save_password: row.get::<i64, _>("f_save_password") != 0,
                        databases: serde_json::from_str(&databases).unwrap_or_default(),
                    }
                };
                Ok(StoredConnection {
                    id,
                    config: ConnectionConfig {
                        name: row.get("f_name"),
                        kind,
                        target,
                    },
                })
            })
            .collect()
    }

    /// Saves a new connection after the existing ones and returns its id.
    pub async fn insert_connection(&self, config: &ConnectionConfig) -> Result<i64, String> {
        let mut conn = self.connect().await?;
        let fields = Fields::of(config);
        let result = sqlx::query(
            "INSERT INTO t_connection
                 (f_name, f_kind, f_host, f_port, f_user, f_password, f_file_path, f_databases,
                  f_save_password, f_sort_order)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?,
                     (SELECT COALESCE(MAX(f_sort_order), 0) + 1 FROM t_connection))",
        )
        .bind(&config.name)
        .bind(kind_str(config.kind))
        .bind(fields.host)
        .bind(fields.port)
        .bind(fields.user)
        .bind(fields.password)
        .bind(fields.file_path)
        .bind(fields.databases)
        .bind(fields.save_password)
        .execute(&mut conn)
        .await
        .map_err(|e| e.to_string())?;
        Ok(result.last_insert_rowid())
    }

    pub async fn update_connection(&self, id: i64, config: &ConnectionConfig) -> Result<(), String> {
        let mut conn = self.connect().await?;
        let fields = Fields::of(config);
        sqlx::query(
            "UPDATE t_connection
             SET f_name = ?, f_kind = ?, f_host = ?, f_port = ?, f_user = ?, f_password = ?,
                 f_file_path = ?, f_databases = ?, f_save_password = ?, f_updated_at = datetime('now')
             WHERE f_id = ?",
        )
        .bind(&config.name)
        .bind(kind_str(config.kind))
        .bind(fields.host)
        .bind(fields.port)
        .bind(fields.user)
        .bind(fields.password)
        .bind(fields.file_path)
        .bind(fields.databases)
        .bind(fields.save_password)
        .bind(id)
        .execute(&mut conn)
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn delete_connection(&self, id: i64) -> Result<(), String> {
        let mut conn = self.connect().await?;
        sqlx::query("DELETE FROM t_connection WHERE f_id = ?")
            .bind(id)
            .execute(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Records a successful connect.
    pub async fn touch_connection(&self, id: i64) -> Result<(), String> {
        let mut conn = self.connect().await?;
        sqlx::query("UPDATE t_connection SET f_last_used_at = datetime('now') WHERE f_id = ?")
            .bind(id)
            .execute(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl Store {
    /// The most recently executed entries, newest first.
    pub async fn list_history(&self, limit: i64) -> Result<Vec<HistoryRecord>, String> {
        let mut conn = self.connect().await?;
        let sql = format!(
            "SELECT {HISTORY_COLUMNS} FROM t_query_history ORDER BY f_executed_at DESC, f_id DESC LIMIT ?"
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(limit)
            .fetch_all(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(rows.iter().map(history_record).collect())
    }

    /// Records an execution: a new entry, or the existing one for the same SQL, connection
    /// and database with its count and time bumped (its remark is kept).
    pub async fn record_history(
        &self,
        sql: &str,
        connection_name: &str,
        kind: Dialect,
        database: &str,
    ) -> Result<HistoryRecord, String> {
        let mut conn = self.connect().await?;
        let query = format!(
            "INSERT INTO t_query_history (f_sql, f_connection_name, f_kind, f_database)
             VALUES (?, ?, ?, ?)
             ON CONFLICT (f_sql, f_connection_name, f_database) DO UPDATE
             SET f_run_count = f_run_count + 1, f_executed_at = datetime('now'), f_kind = excluded.f_kind
             RETURNING {HISTORY_COLUMNS}"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(sql)
            .bind(connection_name)
            .bind(kind_str(kind))
            .bind(database)
            .fetch_one(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(history_record(&row))
    }

    /// Sets the remark; blank clears it.
    pub async fn set_history_remark(&self, id: i64, remark: &str) -> Result<(), String> {
        let mut conn = self.connect().await?;
        let remark = Some(remark.trim()).filter(|r| !r.is_empty());
        sqlx::query("UPDATE t_query_history SET f_remark = ? WHERE f_id = ?")
            .bind(remark)
            .bind(id)
            .execute(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn setting(&self, key: &str) -> Result<Option<String>, String> {
        let mut conn = self.connect().await?;
        sqlx::query_scalar("SELECT f_value FROM t_setting WHERE f_key = ?")
            .bind(key)
            .fetch_optional(&mut conn)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let mut conn = self.connect().await?;
        sqlx::query(
            "INSERT INTO t_setting (f_key, f_value) VALUES (?, ?)
             ON CONFLICT (f_key) DO UPDATE SET f_value = excluded.f_value, f_updated_at = datetime('now')",
        )
        .bind(key)
        .bind(value)
        .execute(&mut conn)
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Saved SQL, most recently saved first.
    pub async fn list_saved_sql(&self) -> Result<Vec<SavedSql>, String> {
        let mut conn = self.connect().await?;
        let sql = format!("SELECT {SAVED_SQL_COLUMNS} FROM t_saved_sql ORDER BY f_updated_at DESC, f_id DESC");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(rows.iter().map(saved_sql).collect())
    }

    /// Saves `sql` under `name`, replacing the SQL already saved under that name.
    pub async fn save_sql(&self, name: &str, sql: &str) -> Result<SavedSql, String> {
        let mut conn = self.connect().await?;
        let query = format!(
            "INSERT INTO t_saved_sql (f_name, f_sql) VALUES (?, ?)
             ON CONFLICT (f_name) DO UPDATE SET f_sql = excluded.f_sql, f_updated_at = datetime('now')
             RETURNING {SAVED_SQL_COLUMNS}"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(name)
            .bind(sql)
            .fetch_one(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(saved_sql(&row))
    }

    pub async fn delete_saved_sql(&self, id: i64) -> Result<(), String> {
        let mut conn = self.connect().await?;
        sqlx::query("DELETE FROM t_saved_sql WHERE f_id = ?")
            .bind(id)
            .execute(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn delete_history(&self, id: i64) -> Result<(), String> {
        let mut conn = self.connect().await?;
        sqlx::query("DELETE FROM t_query_history WHERE f_id = ?")
            .bind(id)
            .execute(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

enum OpenError {
    /// SQLite says the file is not a database or is corrupt.
    Damaged(String),
    Other(String),
}

impl OpenError {
    fn of(error: &sqlx::Error, message: String) -> Self {
        const SQLITE_CORRUPT: i64 = 11;
        const SQLITE_NOTADB: i64 = 26;
        let code = match error {
            sqlx::Error::Database(db) => db.code().and_then(|c| c.parse::<i64>().ok()),
            _ => None,
        };
        // Extended result codes keep the primary code in the low byte.
        match code.map(|c| c & 0xff) {
            Some(SQLITE_CORRUPT | SQLITE_NOTADB) => Self::Damaged(message),
            _ => Self::Other(message),
        }
    }

    fn into_message(self) -> String {
        match self {
            Self::Damaged(message) | Self::Other(message) => message,
        }
    }
}

async fn user_version(conn: &mut SqliteConnection) -> Result<usize, sqlx::Error> {
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(conn).await?;
    let version = usize::try_from(version).unwrap_or(0);
    if version > MIGRATIONS.len() {
        return Err(sqlx::Error::Protocol(format!(
            "数据文件来自更新版本的程序（版本 {version}）"
        )));
    }
    Ok(version)
}

/// Brings the schema up to date. Several connections may open the file at once (each
/// panel has its own), so the pending migrations run under one write lock and the
/// version is read again once it is held.
async fn migrate(conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    if user_version(conn).await? == MIGRATIONS.len() {
        return Ok(());
    }
    let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
    let applied = user_version(&mut tx).await?;
    for (version, sql) in MIGRATIONS.iter().enumerate().skip(applied) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(*sql)).execute(&mut *tx).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("PRAGMA user_version = {}", version + 1)))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Column values of a config; the password only when the user chose to save it.
struct Fields {
    host: Option<String>,
    port: Option<i64>,
    user: Option<String>,
    password: Option<String>,
    file_path: Option<String>,
    databases: String,
    save_password: bool,
}

impl Fields {
    fn of(config: &ConnectionConfig) -> Self {
        match &config.target {
            ConnectionTarget::Server {
                host,
                port,
                user,
                password,
                save_password,
                databases,
            } => Self {
                host: Some(host.clone()),
                port: Some(i64::from(*port)),
                user: Some(user.clone()),
                password: save_password.then(|| password.clone()),
                file_path: None,
                databases: serde_json::to_string(databases).unwrap_or_else(|_| "[]".into()),
                save_password: *save_password,
            },
            ConnectionTarget::File { path } => Self {
                host: None,
                port: None,
                user: None,
                password: None,
                file_path: Some(path.clone()),
                databases: "[]".into(),
                save_password: false,
            },
        }
    }
}

fn kind_str(kind: Dialect) -> &'static str {
    match kind {
        Dialect::MySql => "mysql",
        Dialect::PostgreSql => "postgresql",
        Dialect::Sqlite => "sqlite",
    }
}

fn kind_from_str(value: &str) -> Option<Dialect> {
    Dialect::ALL.into_iter().find(|kind| kind_str(*kind) == value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("rss-store-{}-{name}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        Store::at(dir.join("nested").join(DB_FILE))
    }

    fn server(name: &str, password: &str, save_password: bool) -> ConnectionConfig {
        ConnectionConfig {
            name: name.into(),
            kind: Dialect::PostgreSql,
            target: ConnectionTarget::Server {
                host: "db.local".into(),
                port: 5433,
                user: "app".into(),
                password: password.into(),
                save_password,
                databases: vec!["sales".into(), "hr".into()],
            },
        }
    }

    fn file(name: &str) -> ConnectionConfig {
        ConnectionConfig {
            name: name.into(),
            kind: Dialect::Sqlite,
            target: ConnectionTarget::File {
                path: "/tmp/a.db".into(),
            },
        }
    }

    #[test]
    fn round_trips_connections() {
        let store = temp_store("roundtrip");
        let pg = block_on(store.insert_connection(&server("pg", "secret", true))).unwrap();
        let lite = block_on(store.insert_connection(&file("lite"))).unwrap();
        let unsaved = block_on(store.insert_connection(&server("my", "hidden", false))).unwrap();

        let saved = block_on(store.list_connections()).unwrap();
        assert_eq!(saved.iter().map(|c| c.id).collect::<Vec<_>>(), vec![pg, lite, unsaved]);
        assert_eq!(saved[0].config, server("pg", "secret", true));
        assert_eq!(saved[1].config, file("lite"));
        assert_eq!(saved[2].config, server("my", "", false));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let raw = std::fs::read(store.path()).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"hidden"), "unsaved password was written");
    }

    #[test]
    fn updates_and_deletes() {
        let store = temp_store("update");
        let id = block_on(store.insert_connection(&server("pg", "", true))).unwrap();
        let mut renamed = file("renamed");
        block_on(store.update_connection(id, &renamed)).unwrap();
        block_on(store.touch_connection(id)).unwrap();
        assert_eq!(block_on(store.list_connections()).unwrap()[0].config, renamed);

        renamed.name = "again".into();
        let other = block_on(store.insert_connection(&renamed)).unwrap();
        block_on(store.delete_connection(id)).unwrap();
        let left = block_on(store.list_connections()).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, other);
        assert!(block_on(store.insert_connection(&renamed)).unwrap() > other);
    }

    #[test]
    fn documents_columns_and_keeps_data_across_migrations() {
        let store = temp_store("comments");
        let id = block_on(store.insert_connection(&server("pg", "pw", true))).unwrap();
        let removed = block_on(store.insert_connection(&file("gone"))).unwrap();
        block_on(store.delete_connection(removed)).unwrap();

        let sql: String = block_on(async {
            let mut conn = store.connect().await.unwrap();
            sqlx::query_scalar("SELECT sql FROM sqlite_schema WHERE name = 't_connection'")
                .fetch_one(&mut conn)
                .await
                .unwrap()
        });
        assert!(sql.contains("f_password      TEXT,                              -- 密码"), "{sql}");
        assert!(sql.find("f_user").unwrap() < sql.find("f_password").unwrap());

        let saved = block_on(store.list_connections()).unwrap();
        assert_eq!((saved[0].id, &saved[0].config), (id, &server("pg", "pw", true)));
        assert!(block_on(store.insert_connection(&file("next"))).unwrap() > removed);
    }

    #[test]
    fn saves_sql_by_name() {
        let store = temp_store("saved-sql");
        let first = block_on(store.save_sql("对账", "SELECT 1;")).unwrap();
        block_on(store.save_sql("清理", "DELETE FROM t;")).unwrap();
        let again = block_on(store.save_sql("对账", "SELECT 2;")).unwrap();
        assert_eq!((again.id, again.sql.as_str()), (first.id, "SELECT 2;"));
        assert_eq!(again.updated_at.len(), "2026-10-14 19:30:00".len());

        let names = |store: &Store| -> Vec<String> {
            let mut names: Vec<_> =
                block_on(store.list_saved_sql()).unwrap().into_iter().map(|s| s.name).collect();
            names.sort();
            names
        };
        assert_eq!(names(&store), ["对账", "清理"]);
        block_on(store.delete_saved_sql(first.id)).unwrap();
        assert_eq!(names(&store), ["清理"]);
    }

    #[test]
    fn keeps_settings() {
        let store = temp_store("settings");
        assert_eq!(block_on(store.setting(EDITOR_SQL_SETTING)).unwrap(), None);
        block_on(store.set_setting(EDITOR_SQL_SETTING, "SELECT 1;\n-- 草稿")).unwrap();
        block_on(store.set_setting(EDITOR_SQL_SETTING, "")).unwrap();
        assert_eq!(block_on(store.setting(EDITOR_SQL_SETTING)).unwrap().as_deref(), Some(""));
        block_on(store.set_setting(EDITOR_SQL_SETTING, "SELECT 2;")).unwrap();
        assert_eq!(block_on(store.setting(EDITOR_SQL_SETTING)).unwrap().as_deref(), Some("SELECT 2;"));
    }

    #[test]
    fn records_history_per_connection_and_database() {
        let store = temp_store("history");
        let record = |sql: &str, conn: &str, db: &str| {
            block_on(store.record_history(sql, conn, Dialect::MySql, db)).unwrap()
        };
        let first = record("SELECT 1", "local", "sales");
        assert_eq!((first.run_count, first.remark.as_deref()), (1, None));
        assert_eq!(first.executed_at.len(), "2026-10-13 19:40:00".len());

        block_on(store.set_history_remark(first.id, "  每日对账  ")).unwrap();
        let again = record("SELECT 1", "local", "sales");
        assert_eq!(again.id, first.id);
        assert_eq!((again.run_count, again.remark.as_deref()), (2, Some("每日对账")));

        let other_db = record("SELECT 1", "local", "hr");
        assert_ne!(other_db.id, first.id);

        let listed = block_on(store.list_history(10)).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, other_db.id, "newest first");

        block_on(store.set_history_remark(first.id, " ")).unwrap();
        block_on(store.delete_history(other_db.id)).unwrap();
        let listed = block_on(store.list_history(10)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].database.as_str(), listed[0].remark.as_deref()), ("sales", None));
    }

    #[test]
    fn concurrent_opens_share_one_migration() {
        let store = temp_store("concurrent");
        let threads: Vec<_> = (0..8)
            .map(|ix| {
                let store = store.clone();
                std::thread::spawn(move || {
                    if ix % 2 == 0 {
                        block_on(store.open_or_reset()).map(|backup| assert_eq!(backup, None))
                    } else {
                        block_on(store.list_history(10)).map(|_| ())
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap().unwrap();
        }
        let dir = store.path().parent().unwrap();
        let files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(files.iter().all(|f| !f.to_string_lossy().contains(".bak")), "{files:?}");
    }

    #[test]
    fn leaves_a_newer_store_alone() {
        let store = temp_store("newer");
        block_on(store.open_or_reset()).unwrap();
        block_on(async {
            let mut conn = store.connect().await.unwrap();
            sqlx::raw_sql("PRAGMA user_version = 999").execute(&mut conn).await.unwrap();
        });
        assert!(block_on(store.open_or_reset()).unwrap_err().contains("更新版本"));
        assert!(store.path().exists());
    }

    #[test]
    fn migrates_once_and_replaces_a_damaged_file() {
        let store = temp_store("damaged");
        assert_eq!(block_on(store.open_or_reset()).unwrap(), None);
        assert_eq!(block_on(store.open_or_reset()).unwrap(), None);

        std::fs::write(store.path(), b"this is not a sqlite database at all").unwrap();
        let backup = block_on(store.open_or_reset()).unwrap().expect("backed up");
        assert!(backup.exists());
        assert!(block_on(store.list_connections()).unwrap().is_empty());
    }
}
