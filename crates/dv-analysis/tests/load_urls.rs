//! Port of tests/unit/test_load_urls.py.
use dv_analysis::load_urls::{execute, validate};
use serde_json::json;

#[test]
fn execute_handles_mixed_entries() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("urls.jsonl");
    let lines = [
        json!({"url": "https://example.com"}).to_string(),
        json!("https://example.org").to_string(),
        json!({"url": ""}).to_string(),
        "invalid".to_string(),
    ];
    std::fs::write(&f, lines.join("\n")).unwrap();
    let records = execute(f.to_str().unwrap());
    assert_eq!(
        records,
        vec![
            json!({"url": "https://example.com"}),
            json!({"url": "https://example.org"})
        ]
    );
}

#[test]
fn execute_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("missing.jsonl");
    assert!(execute(f.to_str().unwrap()).is_empty());
}

#[test]
fn validate_reports_errors() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("urls.jsonl");
    let lines = [
        json!({"url": "https://example.com"}).to_string(),
        "invalid".into(),
        String::new(),
    ];
    std::fs::write(&f, lines.join("\n")).unwrap();
    let r = validate(f.to_str().unwrap());
    assert_eq!(r["valid"], json!(true));
    assert_eq!(r["total_lines"], json!(2));
    assert_eq!(r["valid_urls"], json!(1));
    assert!(r["errors"]
        .as_array()
        .unwrap()
        .contains(&json!("Line 2: Invalid JSON")));
}
