//! Hue-style query variables: `${name}` or `${name=default}`, substituted as plain
//! text everywhere in the SQL, quotes included (`WHERE name = '${name}'`).

use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub default: Option<String>,
}

struct Occurrence<'a> {
    range: Range<usize>,
    name: &'a str,
    default: Option<&'a str>,
}

fn occurrences(sql: &str) -> impl Iterator<Item = Occurrence<'_>> {
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(start) = sql[from..].find("${").map(|i| from + i) {
            from = start + 2;
            let Some(len) = sql[from..].find('}') else {
                return None;
            };
            let body = &sql[from..from + len];
            let (name, default) = match body.split_once('=') {
                Some((name, default)) => (name.trim(), Some(default.trim())),
                None => (body.trim(), None),
            };
            if is_name(name) {
                from += len + 1;
                return Some(Occurrence {
                    range: start..from,
                    name,
                    default,
                });
            }
        }
        None
    })
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// Variables in order of first use; the first default given for a name wins.
pub fn variables(sql: &str) -> Vec<Variable> {
    let mut found: Vec<Variable> = Vec::new();
    for occ in occurrences(sql) {
        match found.iter_mut().find(|v| v.name == occ.name) {
            Some(var) => {
                if var.default.is_none() {
                    var.default = occ.default.map(str::to_string);
                }
            }
            None => found.push(Variable {
                name: occ.name.to_string(),
                default: occ.default.map(str::to_string),
            }),
        }
    }
    found
}

/// Replaces every variable with its value, or lists the variables without one.
/// An empty value counts as missing.
pub fn substitute(sql: &str, values: &HashMap<String, String>) -> Result<String, Vec<String>> {
    let mut out = String::with_capacity(sql.len());
    let mut missing: Vec<String> = Vec::new();
    let mut last = 0;
    for occ in occurrences(sql) {
        out.push_str(&sql[last..occ.range.start]);
        last = occ.range.end;
        match values.get(occ.name).filter(|v| !v.is_empty()) {
            Some(value) => out.push_str(value),
            None => {
                if !missing.iter().any(|m| m == occ.name) {
                    missing.push(occ.name.to_string());
                }
            }
        }
    }
    out.push_str(&sql[last..]);
    if missing.is_empty() { Ok(out) } else { Err(missing) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn finds_variables_in_order_with_defaults() {
        let sql = "SELECT * FROM t WHERE name='${name}' AND x=${ x = 1 } LIMIT ${id}; -- ${name=bob}";
        assert_eq!(
            variables(sql),
            [
                Variable { name: "name".into(), default: Some("bob".into()) },
                Variable { name: "x".into(), default: Some("1".into()) },
                Variable { name: "id".into(), default: None },
            ]
        );
    }

    #[test]
    fn ignores_malformed_placeholders() {
        assert!(variables("SELECT '${}', '${1a}', '${a b}', '${open").is_empty());
        assert_eq!(variables("${a-b} ${ok}")[0].name, "ok");
    }

    #[test]
    fn substitutes_everywhere() {
        let sql = "SELECT * FROM t WHERE name='${name}' LIMIT ${id=5};";
        assert_eq!(
            substitute(sql, &values(&[("name", "keesh"), ("id", "10")])).unwrap(),
            "SELECT * FROM t WHERE name='keesh' LIMIT 10;"
        );
    }

    #[test]
    fn reports_missing_once() {
        let sql = "${a} ${b} ${a}";
        assert_eq!(substitute(sql, &values(&[("b", "")])).unwrap_err(), ["a", "b"]);
        assert_eq!(substitute("no vars", &values(&[])).unwrap(), "no vars");
    }
}
