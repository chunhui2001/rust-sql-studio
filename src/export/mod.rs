//! Result-set export helpers (CSV lives on the grid; XLSX is built here).

pub mod xlsx;

pub use xlsx::write_xlsx;
