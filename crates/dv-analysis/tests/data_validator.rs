//! Port of tests/test_data_validator.py.
use dv_analysis::config::Settings;
use dv_analysis::data_validator::{validate_records, ValidateOptions};
use serde_json::{json, Value};
use std::path::Path;

fn write_jsonl(path: &Path, rows: &[Value]) {
    let body: Vec<String> = rows.iter().map(Value::to_string).collect();
    std::fs::write(path, body.join("\n") + "\n").unwrap();
}

fn valid_record(url: &str) -> Value {
    json!({
        "url": url,
        "url_normalized": url,
        "depth": 1,
        "parent_url": null,
        "fragments": [],
        "discovered_at": 0,
        "queued_at": 0,
        "crawled_at": 0,
        "response_time_ms": 100,
        "status_code": 200,
        "content_type": "text/html",
        "content_length": 1024,
        "title": "Example",
        "links": ["https://example.com/about"],
    })
}

#[test]
fn validate_records_success() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("valid.jsonl");
    write_jsonl(
        &p,
        &[
            valid_record("https://example.com"),
            valid_record("https://example.com/about"),
        ],
    );

    let settings = Settings::from_env().unwrap();
    let r = validate_records(&p, &settings, ValidateOptions::default()).unwrap();

    assert!(r.valid, "{:?}", r.errors);
    assert_eq!(r.summary_get("records"), Some(&json!(2)));
    assert_eq!(r.summary_get("duplicates"), Some(&json!(0)));
}

#[test]
fn validate_records_detects_schema_errors() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("invalid.jsonl");
    write_jsonl(&p, &[json!({"depth": 1, "links": []})]);

    let settings = Settings::from_env().unwrap();
    let r = validate_records(&p, &settings, ValidateOptions::default()).unwrap();

    assert!(!r.valid);
    assert!(r.errors.iter().any(|e| e.contains("url")));
}
