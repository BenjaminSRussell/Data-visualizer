//! Parity tests: expected values were produced by running the Python
//! `analysis/url_normalizer.py` (CPython 3.13) on the same inputs. See
//! `tests/fixtures/url_normalizer_golden.json`.

use data_visualizer_core::{normalize_url, url_hash, UrlNormalizer, UrlRecord};
use serde_json::Value;

const GOLDEN: &str = include_str!("fixtures/url_normalizer_golden.json");

fn golden() -> Value {
    serde_json::from_str(GOLDEN).expect("golden fixture is valid JSON")
}

#[test]
fn normalize_url_matches_python_for_every_case() {
    let golden = golden();
    let cases = golden["normalize"].as_array().expect("normalize array");
    assert_eq!(cases.len(), 140);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let rf = case["remove_fragment"].as_bool().unwrap();
        let rq = case["remove_query"].as_bool().unwrap();
        let expected = case["expected"].as_str().unwrap();
        assert_eq!(
            normalize_url(input, rf, rq),
            expected,
            "normalize_url({input:?}, remove_fragment={rf}, remove_query={rq})"
        );
    }
}

#[test]
fn url_hash_matches_python_for_every_case() {
    let golden = golden();
    for case in golden["hash"].as_array().expect("hash array") {
        let input = case["input"].as_str().unwrap();
        assert_eq!(
            url_hash(input),
            case["expected"].as_str().unwrap(),
            "hash of {input:?}"
        );
    }
}

#[test]
fn batch_normalization_matches_python_output_and_stats() {
    let golden = golden();
    let batches = golden["batch"].as_array().expect("batch array");
    assert_eq!(batches.len(), 12);
    for batch in batches {
        let name = batch["name"].as_str().unwrap();
        let rf = batch["remove_fragments"].as_bool().unwrap();
        let mm = batch["merge_metadata"].as_bool().unwrap();
        let records: Vec<UrlRecord> =
            serde_json::from_value(batch["input"].clone()).expect("records deserialize");

        let mut normalizer = UrlNormalizer::new();
        let out = normalizer.normalize_batch(records, rf, mm);

        let actual = serde_json::to_value(&out).unwrap();
        assert_eq!(actual, batch["output"], "batch {name} rf={rf} mm={mm}");

        let stats = normalizer.stats();
        let expected = &batch["stats"];
        assert_eq!(
            stats.total_input as u64,
            expected["total_input"].as_u64().unwrap()
        );
        assert_eq!(
            stats.total_output as u64,
            expected["total_output"].as_u64().unwrap()
        );
        assert_eq!(
            stats.fragments_removed as u64,
            expected["fragments_removed"].as_u64().unwrap()
        );
        assert_eq!(
            stats.duplicates_merged as u64,
            expected["duplicates_merged"].as_u64().unwrap()
        );
        assert_eq!(
            stats.urls_cleaned as u64,
            expected["urls_cleaned"].as_u64().unwrap()
        );
    }
}
