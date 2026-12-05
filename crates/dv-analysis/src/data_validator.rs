//! Port of `analysis/data_validator.py`.
//!
//! The JSON-schema (Draft 7) check for `JSON_RECORD_SCHEMA` is implemented natively with the
//! same error messages as `jsonschema` 4.2x. Pandas/Pandera DataFrame logic is reproduced
//! natively; see `ValidateOptions::pandera_checks`.

use crate::config::Settings;
use crate::util::commas;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// (property, allowed types, minLength)
const PROPERTIES: &[(&str, &[&str], Option<usize>)] = &[
    ("url", &["string"], Some(1)),
    ("url_normalized", &["string"], None),
    ("depth", &["number"], None),
    ("parent_url", &["string", "null"], None),
    ("fragments", &["array"], None),
    ("discovered_at", &["number", "string", "null"], None),
    ("queued_at", &["number", "string", "null"], None),
    ("crawled_at", &["number", "string", "null"], None),
    ("response_time_ms", &["number", "null"], None),
    ("status_code", &["number", "null"], None),
    ("content_type", &["string", "null"], None),
    ("content_length", &["number", "null"], None),
    ("title", &["string", "null"], None),
    ("links", &["array"], None),
];
const REQUIRED: &[&str] = &["url", "depth", "status_code", "content_type", "links"];

/// Options that decide how the Pandera part of the Python validator is handled.
#[derive(Debug, Clone, Copy)]
pub struct ValidateOptions {
    /// `true`: emulate an environment where Pandera is installed (non-negative `depth` and
    /// `content_length` checks). `false`: the Pandera-less path of the Python code, which
    /// appends the "Pandera not available" warning.
    pub pandera_checks: bool,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            pandera_checks: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub summary: Vec<(String, Value)>,
}

impl ValidationResult {
    fn new() -> Self {
        Self {
            valid: true,
            ..Default::default()
        }
    }

    pub fn summary_get(&self, key: &str) -> Option<&Value> {
        self.summary.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn format_report(&self) -> String {
        let mut s = String::from("\nData Quality Validation Report\n");
        s += &format!("Status: {}\n", if self.valid { "PASSED" } else { "FAILED" });
        if !self.summary.is_empty() {
            s += "\nSummary:\n";
            for (k, v) in &self.summary {
                s += &format!("  - {k}: {v}\n");
            }
        }
        if !self.errors.is_empty() {
            s += "\nErrors:\n";
            for e in &self.errors {
                s += &format!("  - {e}\n");
            }
        }
        if !self.warnings.is_empty() {
            s += "\nWarnings:\n";
            for w in &self.warnings {
                s += &format!("  - {w}\n");
            }
        }
        s
    }

    pub fn report(&self) {
        print!("{}", self.format_report());
    }

    pub fn to_value(&self) -> Value {
        let mut summary = serde_json::Map::new();
        for (k, v) in &self.summary {
            summary.insert(k.clone(), v.clone());
        }
        json!({"valid": self.valid, "errors": self.errors, "warnings": self.warnings, "summary": summary})
    }
}

/// Python `repr()` of a JSON value (as jsonschema formats instances).
pub fn py_repr_value(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => py_float_repr(f),
            _ => n.to_string(),
        },
        Value::String(s) => crate::pyurl::py_repr(s),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(py_repr_value).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", crate::pyurl::py_repr(k), py_repr_value(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Python `repr(float)`.
pub fn py_float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let sci = format!("{f:e}"); // shortest round-trip digits, e.g. "1.5e-7"
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if (-4..16).contains(&exp) {
        let s = format!("{f}");
        if s.contains('.') {
            s
        } else {
            format!("{s}.0")
        }
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mant}e{sign}{:02}", exp.abs())
    }
}

fn type_ok(v: &Value, t: &str) -> bool {
    match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "array" => v.is_array(),
        "null" => v.is_null(),
        _ => false,
    }
}

/// `_schema_errors` with a Draft7 validator: `(location, message)` pairs.
pub fn schema_errors(record: &Value) -> Vec<(String, String)> {
    let Value::Object(obj) = record else {
        return vec![(
            "<root>".into(),
            format!("{} is not of type 'object'", py_repr_value(record)),
        )];
    };
    let mut errs = Vec::new();
    for (name, types, min_len) in PROPERTIES {
        let Some(v) = obj.get(*name) else { continue };
        if !types.iter().any(|t| type_ok(v, t)) {
            let ts = types
                .iter()
                .map(|t| format!("'{t}'"))
                .collect::<Vec<_>>()
                .join(", ");
            errs.push((
                name.to_string(),
                format!("{} is not of type {ts}", py_repr_value(v)),
            ));
        } else if let (Some(min), Some(s)) = (min_len, v.as_str()) {
            if s.chars().count() < *min {
                errs.push((
                    name.to_string(),
                    format!("{} should be non-empty", py_repr_value(v)),
                ));
            }
        }
    }
    for r in REQUIRED {
        if !obj.contains_key(*r) {
            errs.push(("<root>".into(), format!("'{r}' is a required property")));
        }
    }
    errs
}

/// `validate_records` for a JSONL file.
pub fn validate_records(
    path: &Path,
    settings: &Settings,
    opts: ValidateOptions,
) -> Result<ValidationResult> {
    let mut result = ValidationResult::new();
    let mut records: Vec<serde_json::Map<String, Value>> = Vec::new();

    let text = std::fs::read_to_string(path)?;
    for (i, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let record: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                result.errors.push(format!(
                    "Line {}: invalid JSON ({})",
                    i + 1,
                    crate::pyjson::message(raw, &e)
                ));
                result.valid = false;
                return Ok(result);
            }
        };
        let errors = schema_errors(&record);
        if !errors.is_empty() {
            for (loc, msg) in errors {
                result.errors.push(format!("{loc}: {msg}"));
            }
            result.valid = false;
            continue;
        }
        let Value::Object(o) = record else { continue };
        if !o.get("links").is_some_and(Value::is_array) {
            result.errors.push("links: expected list".into());
            result.valid = false;
            continue;
        }
        records.push(o);
    }

    if records.is_empty() {
        result.errors.push("No valid records were found.".into());
        result.valid = false;
        return Ok(result);
    }

    if opts.pandera_checks {
        let mut failures: Vec<(String, String, String)> = Vec::new();
        for (col, check) in [
            ("depth", "greater_than_or_equal_to(0)"),
            ("content_length", "greater_than_or_equal_to(0)"),
        ] {
            for r in &records {
                if let Some(x) = r.get(col).and_then(Value::as_f64) {
                    if x < 0.0 {
                        failures.push((col.to_string(), check.to_string(), py_float_repr(x)));
                    }
                }
            }
        }
        if !failures.is_empty() {
            result.errors.push(format!(
                "Schema validation failed with {} issue(s).",
                failures.len()
            ));
            for (c, k, f) in failures {
                result
                    .errors
                    .push(format!("Column '{c}' failed '{k}': {f}"));
            }
            result.valid = false;
        }
    } else {
        result
            .warnings
            .push("Pandera not available; skipped dataframe schema validation.".into());
    }

    let n = records.len();
    let mut url_counts: HashMap<String, usize> = HashMap::new();
    for r in &records {
        *url_counts
            .entry(r["url"].as_str().unwrap_or("").to_string())
            .or_insert(0) += 1;
    }
    let duplicates = url_counts.values().filter(|c| **c > 1).count();
    let key_of = |v: Option<&Value>| match v {
        None | Some(Value::Null) => "null".to_string(),
        Some(Value::Number(n)) => format!("n:{}", n.as_f64().unwrap_or(f64::NAN)),
        Some(other) => format!("v:{other}"),
    };
    let status_kinds: HashSet<String> = records
        .iter()
        .map(|r| key_of(r.get("status_code")))
        .collect();
    let ct_kinds: HashSet<String> = records
        .iter()
        .map(|r| key_of(r.get("content_type")))
        .collect();
    result.summary = vec![
        ("records".into(), n.into()),
        ("unique_urls".into(), url_counts.len().into()),
        ("duplicates".into(), duplicates.into()),
        ("status_codes_inspected".into(), status_kinds.len().into()),
        ("content_types_inspected".into(), ct_kinds.len().into()),
    ];

    if duplicates > 0 {
        let pct = duplicates as f64 / n as f64 * 100.0;
        let message = format!("Detected {duplicates} duplicate URL(s).");
        if pct > settings.thresholds.duplicate_percent {
            result.errors.push(format!(
                "{message} Exceeds threshold of {:.1}%.",
                settings.thresholds.duplicate_percent
            ));
            result.valid = false;
        } else {
            result.warnings.push(message);
        }
    }

    if records.iter().any(|r| r.contains_key("title")) {
        let missing = records
            .iter()
            .filter(|r| r.get("title").is_none_or(Value::is_null))
            .count();
        if missing > 0 {
            result
                .warnings
                .push(format!("{missing} record(s) missing title."));
        }
    }

    if !records.iter().any(|r| r.contains_key("response_time_ms")) {
        bail!(anyhow!("KeyError: 'response_time_ms'"));
    }
    let mean = records
        .iter()
        .map(|r| {
            r.get("response_time_ms")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
        })
        .sum::<f64>()
        / n as f64;
    if mean > settings.thresholds.response_time_warning_ms {
        result.warnings.push(format!(
            "Average response time exceeds {:.0} ms.",
            settings.thresholds.response_time_warning_ms
        ));
    }
    let _ = commas;
    Ok(result)
}

/// `main()` of the validator; returns the process exit code.
pub fn run_cli(input_path: &Path, strict: bool, settings: &Settings) -> Result<i32> {
    if !input_path.exists() {
        eprintln!("Input file not found: {}", input_path.display());
        return Ok(2);
    }
    let result = validate_records(input_path, settings, ValidateOptions::default())?;
    result.report();
    if !result.valid {
        return Ok(1);
    }
    if strict && !result.warnings.is_empty() {
        eprintln!("\nWarnings treated as failures (--strict).");
        return Ok(1);
    }
    Ok(0)
}
