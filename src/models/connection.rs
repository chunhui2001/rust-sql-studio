use crate::sql::Dialect;

#[derive(Clone, Debug, PartialEq)]
pub enum ConnectionTarget {
    Server {
        host: String,
        port: u16,
        user: String,
        /// Written to the local store (in plain text) only when `save_password`.
        password: String,
        save_password: bool,
        /// Databases to show; empty means all accessible (MySQL) or the server default (PostgreSQL).
        databases: Vec<String>,
    },
    File {
        path: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionConfig {
    pub name: String,
    pub kind: Dialect,
    pub target: ConnectionTarget,
}

impl ConnectionConfig {
    /// Short description shown next to the connection, e.g. `root@localhost:3306`.
    pub fn address(&self) -> String {
        match &self.target {
            ConnectionTarget::Server { host, port, user, .. } => format!("{user}@{host}:{port}"),
            ConnectionTarget::File { path } => path.clone(),
        }
    }

    pub fn selected_databases(&self) -> &[String] {
        match &self.target {
            ConnectionTarget::Server { databases, .. } => databases,
            ConnectionTarget::File { .. } => &[],
        }
    }
}

impl Dialect {
    pub fn default_port(self) -> Option<u16> {
        match self {
            Dialect::MySql => Some(3306),
            Dialect::PostgreSql => Some(5432),
            Dialect::Sqlite => None,
        }
    }
}
