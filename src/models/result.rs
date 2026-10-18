use std::cmp::Ordering;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
}

impl CellValue {
    pub fn is_numeric(&self) -> bool {
        matches!(self, CellValue::Int(_) | CellValue::Float(_))
    }

    pub fn display(&self) -> String {
        match self {
            CellValue::Null => "NULL".into(),
            CellValue::Int(v) => v.to_string(),
            CellValue::Float(v) => v.to_string(),
            CellValue::Text(v) => v.clone(),
        }
    }

    /// Total order used for sorting result columns; NULL sorts first.
    pub fn compare(&self, other: &Self) -> Ordering {
        use CellValue::*;
        match (self, other) {
            (Null, Null) => Ordering::Equal,
            (Null, _) => Ordering::Less,
            (_, Null) => Ordering::Greater,
            (Int(a), Int(b)) => a.cmp(b),
            (Int(a), Float(b)) => (*a as f64).total_cmp(b),
            (Float(a), Int(b)) => a.total_cmp(&(*b as f64)),
            (Float(a), Float(b)) => a.total_cmp(b),
            (a, b) => a.display().cmp(&b.display()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub columns: Vec<String>,
    /// Database type name per column (from driver metadata), same length as `columns`.
    pub column_types: Vec<String>,
    pub rows: Vec<Vec<CellValue>>,
    pub elapsed: Duration,
}

#[cfg(test)]
mod tests {
    use super::CellValue::*;

    #[test]
    fn compare_sorts_null_first_and_numbers_numerically() {
        let mut values = vec![Int(10), Null, Float(2.5), Int(3)];
        values.sort_by(|a, b| a.compare(b));
        assert_eq!(values, vec![Null, Float(2.5), Int(3), Int(10)]);
    }
}
