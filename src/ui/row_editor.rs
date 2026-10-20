//! Helpers for editing a result cell in place (and formerly the row dialog).

use crate::models::CellValue;

pub(crate) fn original_text(value: &CellValue) -> Option<String> {
    (*value != CellValue::Null).then(|| value.display())
}

/// Keeps the cell's type when the new text still parses as it.
pub(crate) fn edited_cell(original: &CellValue, value: Option<String>) -> CellValue {
    match (original, value) {
        (_, None) => CellValue::Null,
        (CellValue::Int(_), Some(v)) if v.parse::<i64>().is_ok() => {
            CellValue::Int(v.parse().unwrap())
        }
        (CellValue::Float(_), Some(v)) if v.parse::<f64>().is_ok() => {
            CellValue::Float(v.parse().unwrap())
        }
        (_, Some(v)) => CellValue::Text(v),
    }
}
