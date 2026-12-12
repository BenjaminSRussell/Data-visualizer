//! Parity test: runs the Rust implementation on the shared fixtures and compares against the
//! goldens written by `parity/analysis/gen_golden.py` from the ORIGINAL Python.
//!
//! Comparison policy (mirrors the header of gen_golden.py):
//! * parsed JSON; object key order ignored, array order significant;
//! * numbers: absolute/relative tolerance 1e-9 (`FLOAT_TOL`), int vs float not distinguished;
//!   NaN/inf are `null` on both sides;
//! * `url_normalizer` batch entries: `fragments`/`links` are sorted on both sides (Python builds
//!   them with `list(set(...))`);
//! * a golden `{"__error__": ...}` means Python raised; Rust must return an error too (only the
//!   fact of the error is compared, not the message).
//! * Shapiro-Wilk p-values (statistical analyzer) use a looser 1e-7 tolerance: the port of
//!   scipy's swilk differs from scipy by roughly 1e-9 in p because of normal-quantile precision.

use dv_analysis::analyzers::{
    network_analyzer, semantic_path_analyzer, statistical_analyzer, subdomain_analyzer,
    url_component_parser,
};
use dv_analysis::config::Settings;
use dv_analysis::data_validator::{validate_records, ValidateOptions};
use dv_analysis::general_metrics as gm;
use dv_analysis::pattern_recognition::PatternRecognizer;
use dv_analysis::url_components::URLComponentCache;
use dv_analysis::url_normalizer::{get_url_hash, normalize_url, URLNormalizer};
use dv_analysis::url_utilities as uu;
use dv_analysis::{load_urls, pathway_mapper};
use serde_json::{json, Map, Value};
use std::fmt::Debug;
use std::path::PathBuf;

const FLOAT_TOL: f64 = 1e-9;
const SHAPIRO_TOL: f64 = 1e-7;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../")
}

fn fixture_path(name: &str) -> PathBuf {
    if name == "sample" {
        root().join("data/input/sample.jsonl")
    } else {
        root().join(format!("parity/analysis/fixtures/{name}.jsonl"))
    }
}

fn att<T: Into<Value>, E: Debug>(r: Result<T, E>) -> Value {
    match r {
        Ok(v) => v.into(),
        Err(e) => json!({"__error__": format!("{e:?}")}),
    }
}

fn strs<T: AsRef<str>>(v: &[T]) -> Value {
    Value::Array(
        v.iter()
            .map(|s| Value::String(s.as_ref().to_string()))
            .collect(),
    )
}

fn urls_of(data: &[Value]) -> Vec<String> {
    data.iter()
        .filter_map(|d| d.get("url").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn opt_str(r: Result<Option<String>, impl Debug>) -> Value {
    match r {
        Ok(Some(s)) => Value::String(s),
        Ok(None) => Value::Null,
        Err(e) => json!({"__error__": format!("{e:?}")}),
    }
}

fn url_util_bundle(urls: &[String]) -> Value {
    let mut per_url = Map::new();
    for u in urls {
        let frag = uu::extract_fragment(u);
        let frag_class = match &frag {
            Ok(Some(f)) => Some(uu::classify_fragment(f)),
            _ => None,
        };
        let mut e = Map::new();
        e.insert("components".into(), uu::parse_url_components(u).to_value());
        e.insert(
            "path_depth".into(),
            att(uu::get_path_depth(u).map(|v| v as i64)),
        );
        e.insert("base_url".into(), att(uu::get_base_url(u)));
        e.insert("fragment".into(), opt_str(frag));
        e.insert(
            "file_extension".into(),
            opt_str(uu::extract_file_extension(u)),
        );
        e.insert(
            "path_segments".into(),
            att(uu::extract_path_segments(u).map(|v| strs(&v))),
        );
        e.insert(
            "query_param_count".into(),
            att(uu::get_query_param_count(u).map(|v| v as i64)),
        );
        e.insert(
            "path_length".into(),
            att(uu::get_path_length(u).map(|v| v as i64)),
        );
        if let Some(c) = frag_class {
            e.insert("fragment_class".into(), c.into());
        }
        per_url.insert(u.clone(), Value::Object(e));
    }
    let mut pairs = Vec::new();
    for (i, a) in urls.iter().enumerate() {
        let b = &urls[(i + 1) % urls.len()];
        let mut p = Map::new();
        p.insert("a".into(), a.clone().into());
        p.insert("b".into(), b.clone().into());
        p.insert("same_domain".into(), uu::is_same_domain(a, b).into());
        p.insert("internal".into(), uu::is_internal_link(a, b).into());
        p.insert("resolved".into(), opt_str(uu::resolve_link(b, a, None)));
        p.insert(
            "resolved_rel".into(),
            opt_str(uu::resolve_link("../x/y?z=1#f", a, None)),
        );
        p.insert(
            "resolved_abs".into(),
            opt_str(uu::resolve_link("/root", a, None)),
        );
        p.insert(
            "resolved_proto".into(),
            opt_str(uu::resolve_link("//h.test/p", a, None)),
        );
        p.insert(
            "resolved_frag".into(),
            opt_str(uu::resolve_link("#x", a, None)),
        );
        p.insert(
            "resolved_mail".into(),
            opt_str(uu::resolve_link("mailto:a@b.c", a, None)),
        );
        p.insert(
            "resolved_base".into(),
            opt_str(uu::resolve_link("rel/p", a, Some("https://base.test/dir/"))),
        );
        pairs.push(Value::Object(p));
    }
    // Python `zip(urls, urls[1:] + urls[:1])` yields nothing for an empty list; Rust loop is the same.
    json!({
        "per_url": per_url,
        "pairs": pairs,
        "count_fragments": att(uu::count_fragments(urls)),
        "depth_distribution": att(uu::get_depth_distribution(urls)),
    })
}

fn components_bundle(urls: &[String]) -> Value {
    let mut per_url = Map::new();
    for u in urls {
        let mut c = URLComponentCache::new();
        let mut e = Map::new();
        e.insert("components".into(), c.get_components(u).to_value());
        e.insert(
            "norm_default".into(),
            c.get_normalized_url(u, true, true).into(),
        );
        e.insert(
            "norm_keep_fragment".into(),
            c.get_normalized_url(u, false, true).into(),
        );
        e.insert(
            "norm_keep_tracking".into(),
            c.get_normalized_url(u, true, false).into(),
        );
        e.insert(
            "norm_keep_all".into(),
            c.get_normalized_url(u, false, false).into(),
        );
        per_url.insert(u.clone(), Value::Object(e));
    }
    let mut cache = URLComponentCache::new();
    cache.bulk_parse(urls);
    for u in urls.iter().take(5) {
        cache.get_components(u);
    }
    json!({"per_url": per_url, "bulk_stats": cache.get_cache_stats()})
}

fn normalizer_bundle(data: &[Value]) -> Value {
    let urls = urls_of(data);
    let mut per_url = Map::new();
    for u in &urls {
        let n = URLNormalizer::new();
        per_url.insert(
            u.clone(),
            json!({
                "default": att(normalize_url(u, true, false)),
                "keep_fragment": att(normalize_url(u, false, false)),
                "remove_query": att(normalize_url(u, true, true)),
                "hash": att(get_url_hash(u)),
                "components": att(n.extract_components(u)),
            }),
        );
    }
    let mut out = Map::new();
    out.insert("per_url".into(), Value::Object(per_url));
    for (label, rf, mm) in [
        ("batch_default", true, true),
        ("batch_keep_fragments", false, true),
        ("batch_no_merge", true, false),
    ] {
        let mut norm = URLNormalizer::new();
        let batch = norm.normalize_batch(data, rf, mm);
        let v = match batch {
            Ok(mut items) => {
                for item in &mut items {
                    sort_fields(item);
                }
                Value::Array(items)
            }
            Err(e) => json!({"__error__": format!("{e:?}")}),
        };
        out.insert(label.into(), v);
        out.insert(format!("{label}_stats"), norm.get_stats());
    }
    Value::Object(out)
}

fn sort_fields(item: &mut Value) {
    for f in ["fragments", "links"] {
        if let Some(Value::Array(a)) = item.get_mut(f) {
            a.sort_by_key(|v| v.to_string());
        }
    }
}

fn general_bundle(data: &[Value]) -> Value {
    let urls = urls_of(data);
    json!({
        "depth_distribution": att(gm::calculate_depth_distribution(&urls)),
        "depth_patterns": att(gm::analyze_depth_patterns(data)),
        "depth_flow": att(gm::analyze_depth_flow(data).map(Value::Object)),
        "health_default": att(gm::compute_depth_health_score(&urls, (2, 4))),
        "health_range": att(gm::compute_depth_health_score(&urls, (1, 2))),
        "max_depth": att(gm::get_max_depth(data)),
        "classify": (0..12).map(gm::classify_depth_level).collect::<Vec<_>>(),
    })
}

fn pattern_bundle(data: &[Value]) -> Value {
    let pr = PatternRecognizer::new();
    json!({
        "patterns": att(pr.analyze_patterns(data)),
        "template": att(pr.find_url_template(&urls_of(data))),
        "template_pair": att(pr.find_url_template(&[
            "https://a.test/x/1/y".to_string(),
            "https://a.test/x/22/y".to_string(),
        ])),
    })
}

fn compute(module: &str, fixture: &str) -> Value {
    let path = fixture_path(fixture);
    let p = path.to_string_lossy().to_string();
    if module == "data_validator" {
        let settings = Settings::from_env().expect("settings");
        let opts = ValidateOptions {
            pandera_checks: false,
        };
        return att(validate_records(&path, &settings, opts).map(|r| r.to_value()));
    }
    if module == "load_urls" {
        let (e, v) = if fixture == "missing_file" {
            (
                load_urls::execute("does/not/exist.jsonl"),
                load_urls::validate("does/not/exist.jsonl"),
            )
        } else {
            (load_urls::execute(&p), load_urls::validate(&p))
        };
        return json!({"execute": e, "validate": v});
    }
    let data = load_urls::execute(&p);
    let urls = urls_of(&data);
    match module {
        "analyzer_statistical" => att(statistical_analyzer::execute(&data)),
        "analyzer_network" => att(network_analyzer::execute(&data)),
        "analyzer_semantic_path" => att(semantic_path_analyzer::execute(&data)),
        "analyzer_pathway" => att(pathway_mapper::execute(&data)),
        "analyzer_subdomain" => att(subdomain_analyzer::execute(&data)),
        "analyzer_url_components" => att(url_component_parser::execute(&data)),
        "pattern_recognition" => pattern_bundle(&data),
        "general_metrics" => general_bundle(&data),
        "url_normalizer" => normalizer_bundle(&data),
        "url_utilities" => url_util_bundle(&urls),
        "url_components" => components_bundle(&urls),
        other => panic!("unknown module {other}"),
    }
}

fn is_shapiro_path(path: &str) -> bool {
    path.contains("shapiro")
}

fn diff(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (
                x.as_f64().unwrap_or(f64::NAN),
                y.as_f64().unwrap_or(f64::NAN),
            );
            let tol = if is_shapiro_path(path) {
                SHAPIRO_TOL
            } else {
                FLOAT_TOL
            };
            if (x - y).abs() > tol * y.abs().max(1.0) {
                out.push(format!("{path}: rust {x} != golden {y}"));
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            if x.contains_key("__error__") && y.contains_key("__error__") {
                return;
            }
            for (k, v) in y {
                match x.get(k) {
                    Some(xv) => diff(xv, v, &format!("{path}.{k}"), out),
                    None => out.push(format!("{path}.{k}: missing in rust")),
                }
            }
            for k in x.keys() {
                if !y.contains_key(k) {
                    out.push(format!("{path}.{k}: extra in rust"));
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                out.push(format!(
                    "{path}: len rust {} != golden {}",
                    x.len(),
                    y.len()
                ));
            }
            for (i, (xv, yv)) in x.iter().zip(y).enumerate() {
                diff(xv, yv, &format!("{path}[{i}]"), out);
            }
        }
        _ => {
            if a != b {
                let (sa, sb) = (a.to_string(), b.to_string());
                let cut = |s: &str| s.chars().take(160).collect::<String>();
                out.push(format!("{path}: rust {} != golden {}", cut(&sa), cut(&sb)));
            }
        }
    }
}

fn run_module(module: &str) {
    let gold = root().join("parity/analysis/golden");
    let manifest: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(gold.join("_manifest.json")).unwrap())
            .unwrap();
    let mut failures = Vec::new();
    let mut count = 0;
    for m in manifest.iter().filter(|m| m["module"] == module) {
        let fixture = m["fixture"].as_str().unwrap();
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(gold.join(m["file"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
        let rust = compute(module, fixture);
        let mut d = Vec::new();
        diff(&rust, &golden, "$", &mut d);
        let verdict = if d.is_empty() { "pass" } else { "FAIL" };
        println!("{module:<26} {fixture:<16} {verdict}");
        for line in d.iter().take(12) {
            println!("    {line}");
        }
        if !d.is_empty() {
            failures.push(format!("{module}/{fixture}"));
        }
        count += 1;
    }
    assert!(count > 0, "no goldens for {module}");
    assert!(failures.is_empty(), "parity failures: {failures:?}");
}

macro_rules! parity_tests {
    ($($name:ident => $module:expr),* $(,)?) => {
        $(#[test] fn $name() { run_module($module); })*
    };
}

parity_tests! {
    statistical => "analyzer_statistical",
    network => "analyzer_network",
    semantic_path => "analyzer_semantic_path",
    pathway => "analyzer_pathway",
    subdomain => "analyzer_subdomain",
    url_component_parser => "analyzer_url_components",
    pattern_recognition => "pattern_recognition",
    general_metrics => "general_metrics",
    url_normalizer => "url_normalizer",
    url_utilities => "url_utilities",
    url_components => "url_components",
    load_urls => "load_urls",
    data_validator => "data_validator",
}
