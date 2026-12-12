//! Helpers that reproduce Python formatting semantics the original app relied on.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::Value;

/// `json.dumps(v, sort_keys=sort_keys)` with Python's default separators and `ensure_ascii=True`.
pub fn py_dumps(v: &Value, sort_keys: bool) -> String {
    let mut out = String::new();
    dump(v, sort_keys, &mut out);
    out
}

fn dump(v: &Value, sort: bool, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => dump_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump(x, sort, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            let mut keys: Vec<&String> = m.keys().collect();
            if sort {
                keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            }
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump_str(k, out);
                out.push_str(": ");
                dump(&m[*k], sort, out);
            }
            out.push('}');
        }
    }
}

fn dump_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Python `str.title()`.
pub fn py_title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_cased = false;
    for c in s.chars() {
        let cased = c.is_lowercase() || c.is_uppercase();
        if cased {
            if prev_cased {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
        } else {
            out.push(c);
        }
        prev_cased = cased;
    }
    out
}

fn parse_naive(s: &str) -> Option<NaiveDateTime> {
    for f in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(s, f) {
            return Some(d);
        }
    }
    None
}

/// Parse a timestamp string (naive values are taken as UTC).
pub fn parse_ts_utc(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Some(n) = parse_naive(s) {
        return Some(n.and_utc());
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&Utc));
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f%#z"] {
        if let Ok(d) = DateTime::parse_from_str(s, f) {
            return Some(d.with_timezone(&Utc));
        }
    }
    None
}

fn fmt_naive(n: &NaiveDateTime) -> String {
    use chrono::Timelike;
    if n.nanosecond() == 0 {
        n.format("%Y-%m-%dT%H:%M:%S").to_string()
    } else {
        n.format("%Y-%m-%dT%H:%M:%S%.6f").to_string()
    }
}

/// `datetime.isoformat()` for a naive column value (string from the DB); `None` stays null.
pub fn iso_naive(v: &Value) -> Value {
    match v {
        Value::String(s) => match parse_naive(s.trim()) {
            Some(n) => Value::String(fmt_naive(&n)),
            None => match parse_ts_utc(s) {
                Some(d) => Value::String(fmt_naive(&d.naive_utc())),
                None => v.clone(),
            },
        },
        other => other.clone(),
    }
}

/// `datetime.isoformat()` of a timezone-aware (UTC) value, e.g. `2024-01-01T00:00:00+00:00`.
pub fn iso_aware(d: &DateTime<Utc>) -> String {
    format!("{}+00:00", fmt_naive(&d.naive_utc()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dumps_matches_python() {
        let v = json!({"b": 1, "a": [1, 2.5, "é\n"], "c": null});
        assert_eq!(
            py_dumps(&v, true),
            "{\"a\": [1, 2.5, \"\\u00e9\\n\"], \"b\": 1, \"c\": null}"
        );
        assert_eq!(
            py_dumps(&json!({"filters": {}}), true),
            r#"{"filters": {}}"#
        );
    }

    #[test]
    fn title_matches_python() {
        assert_eq!(py_title("url analyses"), "Url Analyses");
        assert_eq!(py_title("v2x data"), "V2X Data");
        assert_eq!(py_title("page metadata"), "Page Metadata");
    }

    #[test]
    fn iso() {
        assert_eq!(
            iso_naive(&json!("2024-01-01 10:00:00")),
            json!("2024-01-01T10:00:00")
        );
        assert_eq!(
            iso_naive(&json!("2024-01-01 10:00:00.5")),
            json!("2024-01-01T10:00:00.500000")
        );
        let d = parse_ts_utc("2024-01-01T10:00:00+01:00").unwrap();
        assert_eq!(iso_aware(&d), "2024-01-01T09:00:00+00:00");
    }
}
