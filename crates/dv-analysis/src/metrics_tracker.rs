//! Port of `analysis/tracking/metrics_tracker.py`.

use crate::util::obj;
use anyhow::Result;
use chrono::Local;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

const POSITIVE: &[&str] = &[
    "data_quality_score",
    "extraction_success_rate",
    "storage_efficiency",
    "depth_efficiency",
    "largest_component_percent",
    "pages_with_title",
    "pages_with_links",
    "urls_per_second",
];
const NEGATIVE: &[&str] = &[
    "error_rate",
    "duplication_rate",
    "isolated_components",
    "avg_response_time_ms",
];

pub struct MetricsTracker {
    pub history_dir: PathBuf,
    pub snapshots_dir: PathBuf,
    pub trends_dir: PathBuf,
    pub reports_dir: PathBuf,
}

/// Python numeric (`int`/`float`/`bool`) value of a JSON value.
fn num(v: &Value) -> Option<(f64, bool)> {
    match v {
        Value::Number(n) => Some((n.as_f64()?, n.is_i64() || n.is_u64())),
        Value::Bool(b) => Some((f64::from(u8::from(*b)), true)),
        _ => None,
    }
}

fn numv(x: f64, is_int: bool) -> Value {
    if is_int && x.fract() == 0.0 && x.abs() < 9e15 {
        Value::from(x as i64)
    } else {
        Value::from(x)
    }
}

pub fn is_improvement(metric: &str, delta: f64) -> bool {
    if POSITIVE.contains(&metric) {
        delta > 1.0
    } else if NEGATIVE.contains(&metric) {
        delta < -1.0
    } else {
        false
    }
}

pub fn is_regression(metric: &str, delta: f64) -> bool {
    if POSITIVE.contains(&metric) {
        delta < -1.0
    } else if NEGATIVE.contains(&metric) {
        delta > 1.0
    } else {
        false
    }
}

impl MetricsTracker {
    pub fn new(history_dir: &str) -> Result<Self> {
        let h = PathBuf::from(history_dir);
        let t = Self {
            snapshots_dir: h.join("snapshots"),
            trends_dir: h.join("trends"),
            reports_dir: h.join("reports"),
            history_dir: h,
        };
        std::fs::create_dir_all(&t.snapshots_dir)?;
        std::fs::create_dir_all(&t.trends_dir)?;
        std::fs::create_dir_all(&t.reports_dir)?;
        Ok(t)
    }

    pub fn save_snapshot(
        &self,
        metrics: &Value,
        run_id: Option<&str>,
        metadata: Option<&Value>,
    ) -> Result<String> {
        let now = Local::now();
        let snapshot_id = match run_id {
            Some(r) if !r.is_empty() => r.to_string(),
            _ => now.format("%Y%m%d_%H%M%S").to_string(),
        };
        let snapshot = json!({
            "snapshot_id": snapshot_id,
            "timestamp": now.format("%Y-%m-%dT%H:%M:%S%.6f").to_string(),
            "metadata": metadata.cloned().filter(|m| m.as_object().is_none_or(|o| !o.is_empty())).unwrap_or_else(|| json!({})),
            "metrics": metrics,
        });
        let filename = format!("{snapshot_id}.json");
        std::fs::write(
            self.snapshots_dir.join(&filename),
            serde_json::to_string_pretty(&snapshot)?,
        )?;
        println!(" Saved metrics snapshot: {filename}");
        Ok(snapshot_id)
    }

    pub fn extract_key_metrics(&self, ar: &Value) -> Value {
        let mut km = Map::new();
        for k in [
            "total_urls",
            "unique_urls",
            "total_links",
            "crawl_duration_seconds",
            "urls_per_second",
            "avg_response_time_ms",
            "data_quality_score",
            "extraction_success_rate",
            "error_rate",
            "duplication_rate",
            "storage_efficiency",
            "depth_efficiency",
            "max_depth_reached",
            "avg_depth",
            "unique_domains",
            "graph_density",
            "isolated_components",
            "largest_component_percent",
            "pages_with_title",
            "pages_with_links",
            "avg_links_per_page",
        ] {
            km.insert(k.to_string(), 0.into());
        }
        let get = |v: &Value, k: &str| v.get(k).cloned().unwrap_or(Value::from(0));
        if let Some(stats) = ar.get("statistical") {
            if let Some(s) = stats.get("summary_stats") {
                km.insert("total_urls".into(), get(s, "total_urls"));
                km.insert("avg_depth".into(), get(s, "depth_mean"));
                km.insert("max_depth_reached".into(), get(s, "depth_max"));
                km.insert("avg_links_per_page".into(), get(s, "outbound_links_mean"));
            }
        }
        if let Some(q) = ar.get("data_quality") {
            km.insert("data_quality_score".into(), get(q, "overall_quality_score"));
            if let Some(f) = q.get("fragment_inflation") {
                km.insert("duplication_rate".into(), get(f, "inflation_rate_percent"));
            }
            if let Some(n) = q.get("normalized_efficiency") {
                km.insert("storage_efficiency".into(), get(n, "efficiency_score"));
            }
        }
        if let Some(n) = ar.get("network") {
            if let Some(m) = n.get("network_metrics") {
                km.insert("graph_density".into(), get(m, "density"));
            }
            if let Some(c) = n.get("connectivity") {
                km.insert("isolated_components".into(), get(c, "isolated_pages"));
                km.insert(
                    "largest_component_percent".into(),
                    get(c, "largest_component_percentage"),
                );
            }
        }
        if let Some(p) = ar.get("pathway") {
            if let Some(a) = p.get("architecture") {
                let md = a.get("max_depth").and_then(Value::as_i64).unwrap_or(0);
                km.insert("depth_efficiency".into(), (100 - (md * 10).min(100)).into());
            }
        }
        Value::Object(km)
    }

    pub fn load_snapshot(&self, id: &str) -> Option<Value> {
        let path = self.snapshots_dir.join(format!("{id}.json"));
        if !path.exists() {
            println!(" Snapshot not found: {id}");
            return None;
        }
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    pub fn list_snapshots(&self) -> Vec<Value> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.snapshots_dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let mut out = Vec::new();
        for f in files {
            let parsed = std::fs::read_to_string(&f)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
                .and_then(|s| {
                    let id = s.get("snapshot_id").cloned().ok_or("'snapshot_id'")?;
                    let ts = s.get("timestamp").cloned().ok_or("'timestamp'")?;
                    Ok(obj([
                        ("snapshot_id", id),
                        ("timestamp", ts),
                        ("metadata", s.get("metadata").cloned().unwrap_or(json!({}))),
                    ]))
                });
            match parsed {
                Ok(v) => out.push(v),
                Err(e) => println!(
                    "Warning: Could not load {}: {e}",
                    f.file_name().unwrap_or_default().to_string_lossy()
                ),
            }
        }
        out
    }

    pub fn compare_snapshots(&self, id1: &str, id2: &str) -> Value {
        let (s1, s2) = (self.load_snapshot(id1), self.load_snapshot(id2));
        let (Some(s1), Some(s2)) = (s1, s2) else {
            return json!({});
        };
        if s1.as_object().is_some_and(|o| o.is_empty())
            || s2.as_object().is_some_and(|o| o.is_empty())
        {
            return json!({});
        }
        let mut delta_map = Map::new();
        let (mut imps, mut regs) = (Vec::new(), Vec::new());
        if let (Some(m1), Some(m2)) = (s1["metrics"].as_object(), s2["metrics"].as_object()) {
            for (key, v1) in m1 {
                let Some(v2) = m2.get(key) else { continue };
                if let (Some((a, ai)), Some((b, bi))) = (num(v1), num(v2)) {
                    let delta = b - a;
                    let percent = if a != 0.0 {
                        Value::from(delta / a * 100.0)
                    } else {
                        Value::from(0)
                    };
                    let dv = numv(delta, ai && bi);
                    delta_map.insert(
                        key.clone(),
                        obj([
                            ("baseline", v1.clone()),
                            ("current", v2.clone()),
                            ("delta", dv.clone()),
                            ("percent_change", percent.clone()),
                        ]),
                    );
                    if is_improvement(key, delta) {
                        imps.push(obj([
                            ("metric", key.clone().into()),
                            ("delta", dv),
                            ("percent", percent),
                        ]));
                    } else if is_regression(key, delta) {
                        regs.push(obj([
                            ("metric", key.clone().into()),
                            ("delta", dv),
                            ("percent", percent),
                        ]));
                    }
                }
            }
        }
        obj([
            (
                "baseline",
                obj([
                    ("snapshot_id", id1.into()),
                    ("timestamp", s1["timestamp"].clone()),
                ]),
            ),
            (
                "comparison",
                obj([
                    ("snapshot_id", id2.into()),
                    ("timestamp", s2["timestamp"].clone()),
                ]),
            ),
            ("metrics_delta", Value::Object(delta_map)),
            ("improvements", imps.into()),
            ("regressions", regs.into()),
        ])
    }

    pub fn generate_trend_report(&self, metric: &str, limit: usize) -> Value {
        let all = self.list_snapshots();
        let snaps = &all[all.len().saturating_sub(limit)..];
        let mut points: Vec<Value> = Vec::new();
        for info in snaps {
            if let Some(s) = self.load_snapshot(info["snapshot_id"].as_str().unwrap_or("")) {
                if let Some(v) = s["metrics"].get(metric) {
                    points.push(obj([
                        ("timestamp", s["timestamp"].clone()),
                        ("value", v.clone()),
                    ]));
                }
            }
        }
        let mut trend = "unknown";
        if points.len() >= 2 {
            if let (Some((first, _)), Some((last, _))) = (
                num(&points[0]["value"]),
                num(&points[points.len() - 1]["value"]),
            ) {
                let imp = is_improvement(metric, last - first);
                if last > first * 1.05 {
                    trend = if imp { "improving" } else { "worsening" };
                } else if last < first * 0.95 {
                    trend = if imp { "worsening" } else { "improving" };
                } else {
                    trend = "stable";
                }
            }
        }
        obj([
            ("metric", metric.into()),
            ("data_points", points.into()),
            ("trend", trend.into()),
        ])
    }

    pub fn generate_summary_report(&self) -> Value {
        let snaps = self.list_snapshots();
        if snaps.len() < 2 {
            return json!({"status": "insufficient_data", "message": "Need at least 2 snapshots to generate trends"});
        }
        let latest = snaps[snaps.len() - 1].clone();
        let previous = &snaps[snaps.len() - 2];
        let comparison = self.compare_snapshots(
            previous["snapshot_id"].as_str().unwrap_or(""),
            latest["snapshot_id"].as_str().unwrap_or(""),
        );
        let mut trends = Map::new();
        for m in [
            "data_quality_score",
            "duplication_rate",
            "urls_per_second",
            "error_rate",
            "storage_efficiency",
        ] {
            trends.insert(m.to_string(), self.generate_trend_report(m, 5));
        }
        let summary = Self::generate_text_summary(&comparison);
        obj([
            ("status", "success".into()),
            ("total_snapshots", snaps.len().into()),
            ("latest_snapshot", latest),
            ("comparison_with_previous", comparison),
            ("trends", Value::Object(trends)),
            ("summary", summary.into()),
        ])
    }

    fn generate_text_summary(comparison: &Value) -> String {
        let empty = Vec::new();
        let imps = comparison
            .get("improvements")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        let regs = comparison
            .get("regressions")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        let mut s = vec![
            "Performance Comparison:".to_string(),
            format!("  Improvements: {}", imps.len()),
            format!("  Regressions: {}", regs.len()),
        ];
        if !imps.is_empty() {
            s.push("\nTop Improvements:".into());
            for i in imps.iter().take(3) {
                s.push(format!(
                    "  - {}: {:+.1}%",
                    i["metric"].as_str().unwrap_or(""),
                    i["percent"].as_f64().unwrap_or(0.0)
                ));
            }
        }
        if !regs.is_empty() {
            s.push("\nTop Regressions:".into());
            for r in regs.iter().take(3) {
                s.push(format!(
                    "  - {}: {:+.1}%",
                    r["metric"].as_str().unwrap_or(""),
                    r["percent"].as_f64().unwrap_or(0.0)
                ));
            }
        }
        s.join("\n")
    }
}

pub fn create_tracker(history_dir: &str) -> Result<MetricsTracker> {
    MetricsTracker::new(history_dir)
}
