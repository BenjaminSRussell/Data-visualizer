//! Port of `analysis/load_urls.py`.

use crate::util::truthy;
use serde_json::Value;
use std::path::Path;

/// Parse a JSONL file into URL dictionaries (`execute`).
pub fn execute(file_path: &str) -> Vec<Value> {
    let mut urls = Vec::new();
    let path = Path::new(file_path);
    if !path.exists() {
        eprintln!("File not found: {file_path}");
        return urls;
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Error loading JSONL file {file_path}: {e}");
            return urls;
        }
    };
    for (i, line) in text.lines().enumerate() {
        let line_num = i + 1;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let data: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "Line {line_num}: Invalid JSON - {}",
                    crate::pyjson::message(line, &e)
                );
                continue;
            }
        };
        match &data {
            Value::Object(o) => {
                if o.get("url").is_some_and(truthy) {
                    urls.push(data);
                } else {
                    eprintln!("Line {line_num}: No 'url' field found");
                }
            }
            Value::String(s) if !s.is_empty() => urls.push(serde_json::json!({ "url": s })),
            other => eprintln!(
                "Line {line_num}: Unsupported entry type {}",
                py_type_name(other)
            ),
        }
    }
    urls
}

pub fn py_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Check JSONL file validity (`validate`).
pub fn validate(file_path: &str) -> Value {
    let mut errors: Vec<Value> = Vec::new();
    let (mut total, mut valid_urls) = (0i64, 0i64);
    let mut valid = false;
    let path = Path::new(file_path);
    if !path.exists() {
        errors.push(format!("File not found: {file_path}").into());
    } else {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                for (i, line) in text.lines().enumerate() {
                    total += 1;
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<Value>(line) {
                        Err(_) => errors.push(format!("Line {}: Invalid JSON", i + 1).into()),
                        Ok(Value::Object(o)) if o.get("url").is_some_and(truthy) => valid_urls += 1,
                        Ok(Value::String(s)) if !s.is_empty() => valid_urls += 1,
                        Ok(_) => {}
                    }
                }
                valid = valid_urls > 0;
            }
            Err(e) => errors.push(e.to_string().into()),
        }
    }
    crate::util::obj([
        ("valid", valid.into()),
        ("total_lines", total.into()),
        ("valid_urls", valid_urls.into()),
        ("errors", errors.into()),
    ])
}
