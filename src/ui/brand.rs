//! Database brand logos tinted with each brand's color. PostgreSQL and SQLite are
//! from Simple Icons (CC0); the MySQL dolphin is traced from the official logo.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::*;

use crate::sql::Dialect;

/// The logo, sized for a tree row.
pub fn logo(dialect: Dialect) -> Icon {
    let (svg, color): (&[u8], u32) = match dialect {
        Dialect::MySql => (include_bytes!("../../assets/brands/mysql-v2.svg"), 0x00618A),
        Dialect::PostgreSql => (
            include_bytes!("../../assets/brands/postgresql.svg"),
            0x4169E1,
        ),
        Dialect::Sqlite => (include_bytes!("../../assets/brands/sqlite.svg"), 0x003B57),
    };
    Icon::default().data(svg).text_color(rgb(color)).small()
}
