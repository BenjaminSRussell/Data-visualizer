use std::fs;
use std::path::PathBuf;

use data_visualizer_core::normalize_jsonl;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dv-core-{}-{}", std::process::id(), name));
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

#[test]
fn jsonl_round_trip_merges_and_keeps_unknown_fields() {
    let dir = scratch("roundtrip");
    let input = dir.join("in.jsonl");
    let output = dir.join("out.jsonl");
    fs::write(
        &input,
        concat!(
            "{\"url\": \"https://a.com/x#one\", \"depth\": 1}\n",
            "\n",
            "{\"url\": \"https://a.com/x/\", \"title\": \"T\", \"depth\": 2, \"custom\": 7}\n",
            "{\"url\": \"https://b.com/y\"}\n",
        ),
    )
    .unwrap();

    let stats = normalize_jsonl(&input, &output, true).expect("normalize succeeds");
    assert_eq!(stats.total_input, 3);
    assert_eq!(stats.total_output, 2);
    assert_eq!(stats.duplicates_merged, 1);

    let written = fs::read_to_string(&output).unwrap();
    let lines: Vec<serde_json::Value> = written
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["url"], "https://a.com/x");
    assert_eq!(lines[0]["merged_count"], 2);
    assert_eq!(lines[0]["custom"], 7);
    assert_eq!(lines[1]["url"], "https://b.com/y");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn invalid_json_reports_line_number() {
    let dir = scratch("bad");
    let input = dir.join("in.jsonl");
    let output = dir.join("out.jsonl");
    fs::write(&input, "{\"url\": \"https://ok.com\"}\nnot json\n").unwrap();

    let err = normalize_jsonl(&input, &output, true).unwrap_err();
    assert!(err.to_string().contains("line 2"), "got: {err}");

    let _ = fs::remove_dir_all(&dir);
}
