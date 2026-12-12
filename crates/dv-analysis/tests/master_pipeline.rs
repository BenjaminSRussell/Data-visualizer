//! Port of tests/unit/test_master_pipeline.py.
use dv_analysis::master_pipeline::MasterPipeline;
use serde_json::json;

#[test]
fn load_data_filters_invalid_records() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.jsonl");
    let lines = [
        json!({"url": "https://example.com", "depth": 1}).to_string(),
        json!({"foo": "bar"}).to_string(),
        json!("https://example.org").to_string(),
        "not-json".to_string(),
        String::new(),
    ];
    std::fs::write(&input, lines.join("\n")).unwrap();
    let out = dir.path().join("out");

    let mut p = MasterPipeline::new(
        input.to_str().unwrap(),
        Some(out.to_str().unwrap()),
        None,
        None,
    )
    .unwrap();

    assert!(p.load_data());
    assert_eq!(
        p.data,
        vec![
            json!({"url": "https://example.com", "depth": 1}),
            json!({"url": "https://example.org"})
        ]
    );
}

#[test]
fn load_data_missing_file_returns_false() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.jsonl");
    let out = dir.path().join("out");

    let mut p = MasterPipeline::new(
        missing.to_str().unwrap(),
        Some(out.to_str().unwrap()),
        None,
        None,
    )
    .unwrap();

    assert!(!p.load_data());
    assert!(p.data.is_empty());
}
