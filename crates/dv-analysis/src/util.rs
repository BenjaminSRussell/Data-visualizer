//! Small helpers that mirror Python idioms (`collections.Counter`, `dict.get`, ...).

use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::hash::Hash;

/// Insertion-ordered `collections.Counter`.
#[derive(Debug, Clone)]
pub struct Counter<K: Hash + Eq + Clone> {
    pub map: IndexMap<K, i64>,
}

impl<K: Hash + Eq + Clone> Default for Counter<K> {
    fn default() -> Self {
        Self {
            map: IndexMap::new(),
        }
    }
}

impl<K: Hash + Eq + Clone> Counter<K> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&mut self, k: K) {
        *self.map.entry(k).or_insert(0) += 1;
    }
    pub fn add_n(&mut self, k: K, n: i64) {
        *self.map.entry(k).or_insert(0) += n;
    }
    pub fn get(&self, k: &K) -> i64 {
        self.map.get(k).copied().unwrap_or(0)
    }
    pub fn total(&self) -> i64 {
        self.map.values().sum()
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&K, &i64)> {
        self.map.iter()
    }
    /// `Counter.most_common(n)`: stable, descending by count.
    pub fn most_common(&self, n: Option<usize>) -> Vec<(K, i64)> {
        let mut v: Vec<(K, i64)> = self.map.iter().map(|(k, c)| (k.clone(), *c)).collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.1));
        if let Some(n) = n {
            v.truncate(n);
        }
        v
    }
}

impl Counter<String> {
    /// `dict(counter.most_common(n))` as a JSON object.
    pub fn most_common_obj(&self, n: Option<usize>) -> Value {
        let mut m = Map::new();
        for (k, c) in self.most_common(n) {
            m.insert(k, Value::from(c));
        }
        Value::Object(m)
    }
    /// `dict(counter)` as a JSON object.
    pub fn to_obj(&self) -> Value {
        let mut m = Map::new();
        for (k, c) in self.map.iter() {
            m.insert(k.clone(), Value::from(*c));
        }
        Value::Object(m)
    }
}

/// Build a JSON object from `(key, value)` pairs.
pub fn obj<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

/// `Value::from(f64)` (NaN/inf become JSON null, documented parity policy).
pub fn fv(x: f64) -> Value {
    Value::from(x)
}

/// `item.get(key, "")` restricted to strings.
pub fn get_str<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `item.get("links", [])`, keeping string entries only.
pub fn get_links(item: &Value) -> Vec<&str> {
    item.get("links")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Numeric field as integer: `None` when missing or `null`.
pub fn get_int(item: &Value, key: &str) -> Option<i64> {
    match item.get(key) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `str.isdigit()` approximation (ASCII digits plus other Unicode numeric digits).
pub fn py_isdigit(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_digit() || (!c.is_ascii() && c.is_numeric()))
}

/// `str.isalnum()`.
pub fn py_isalnum(s: &str) -> bool {
    !s.is_empty() && s.chars().all(char::is_alphanumeric)
}

/// Python `f"{n:,}"` for integers.
pub fn commas(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// `sorted(items, key=..., reverse=True)` for f64 keys (stable).
pub fn sort_desc_by<T, F: Fn(&T) -> f64>(v: &mut [T], key: F) {
    v.sort_by(|a, b| {
        key(b)
            .partial_cmp(&key(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Python `round-half-even`-free `format(x, '+.1f')` helper.
pub fn signed1(x: f64) -> String {
    format!("{x:+.1}")
}

/// `str.title()` for simple ASCII identifiers (first letter upper, rest lower).
pub fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| {
        f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()
    })
}
