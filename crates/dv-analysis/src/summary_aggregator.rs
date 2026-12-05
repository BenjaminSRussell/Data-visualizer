//! Port of `analysis/summary_aggregator.py`.

use crate::config::resolve;
use crate::util::{obj, truthy};
use anyhow::Result;
use chrono::{Local, Utc};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub const ANALYSIS_TARGETS: &[(&str, &str)] = &[
    ("basic", "analysis_results.json"),
    ("enhanced", "enhanced_analysis_results.json"),
    ("mlx", "enhanced_results.json"),
];

#[derive(Debug, Clone)]
pub struct AnalysisSnapshot {
    pub name: String,
    pub metadata: Value,
    pub insights: Value,
    pub summary: Value,
    pub path: Option<PathBuf>,
}

impl AnalysisSnapshot {
    pub fn total_urls(&self) -> i64 {
        let v = self
            .metadata
            .get("total_urls")
            .or_else(|| self.metadata.get("raw_urls"));
        v.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
            .unwrap_or(0)
    }
}

pub fn extract_snapshot(name: &str, directory: &Path) -> Result<Option<AnalysisSnapshot>> {
    if !directory.exists() {
        return Ok(None);
    }
    let Some((_, file)) = ANALYSIS_TARGETS.iter().find(|(n, _)| *n == name) else {
        return Ok(None);
    };
    let candidate = directory.join(file);
    if !candidate.exists() {
        return Ok(None);
    }
    let payload: Value = serde_json::from_str(&std::fs::read_to_string(&candidate)?)?;
    let mut metadata = payload.get("metadata").cloned().unwrap_or(json!({}));
    let insights = payload.get("insights").cloned().unwrap_or(json!({}));
    if let Value::Object(m) = &mut metadata {
        if !m.contains_key("analysis_timestamp") {
            m.insert(
                "analysis_timestamp".into(),
                Local::now()
                    .format("%Y-%m-%dT%H:%M:%S%.6f")
                    .to_string()
                    .into(),
            );
        }
    }
    let g = |k: &str, d: Value| insights.get(k).cloned().unwrap_or(d);
    let summary = obj([
        ("key_findings", g("key_findings", json!([]))),
        ("alerts", g("alerts", json!([]))),
        ("scores", g("scores", json!({}))),
    ]);
    Ok(Some(AnalysisSnapshot {
        name: name.to_string(),
        metadata,
        insights,
        summary,
        path: Some(candidate),
    }))
}

fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| {
        f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()
    })
}

fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn build_markdown_report(snapshots: &[AnalysisSnapshot], aggregate: &Value) -> String {
    let mut lines: Vec<String> = vec![];
    lines.push("# Unified Analysis Summary\n".into());
    lines.push(format!(
        "_Generated: {}_\n",
        py_str(&aggregate["generated_at"])
    ));
    lines.push("## Overview\n".into());
    lines.push(format!(
        "- Total URLs analyzed: **{}**",
        aggregate["totals"]["urls"]
    ));
    let pipes: Vec<String> = aggregate["pipelines"]
        .as_array()
        .map(|a| a.iter().map(py_str).collect())
        .unwrap_or_default();
    lines.push(format!("- Pipelines executed: **{}**", pipes.join(", ")));
    lines.push(format!(
        "- Alerts detected: **{}**\n",
        aggregate["totals"]["alerts"]
    ));
    if let Some(h) = aggregate["highlights"].as_array().filter(|h| !h.is_empty()) {
        lines.push("## Highlights\n".into());
        for x in h {
            lines.push(format!("- {}", py_str(x)));
        }
        lines.push(String::new());
    }
    for s in snapshots {
        lines.push(format!("## {} Analysis\n", title(&s.name)));
        lines.push(format!(
            "- Results path: `{}`",
            s.path
                .as_ref()
                .map_or(String::new(), |p| p.display().to_string())
        ));
        lines.push(format!("- URLs processed: {}", s.total_urls()));
        lines.push(format!(
            "- Generated: {}",
            s.metadata
                .get("analysis_timestamp")
                .map_or("n/a".into(), py_str)
        ));
        if let Some(sc) = s.summary["scores"].as_object().filter(|o| !o.is_empty()) {
            let bits: Vec<String> = sc
                .iter()
                .filter_map(|(k, v)| match v {
                    Value::Number(n) => Some(format!("{k}: {:.1}", n.as_f64().unwrap_or(0.0))),
                    Value::Bool(b) => Some(format!("{k}: {:.1}", f64::from(u8::from(*b)))),
                    _ => None,
                })
                .collect();
            if !bits.is_empty() {
                lines.push(format!("- Scores: {}", bits.join(", ")));
            }
        }
        let kf = if s.summary["key_findings"].is_array() && truthy(&s.summary["key_findings"]) {
            s.summary["key_findings"].clone()
        } else {
            s.insights
                .get("summary")
                .and_then(|x| x.get("summary_points"))
                .cloned()
                .unwrap_or(Value::Null)
        };
        if let Some(a) = kf.as_array().filter(|a| !a.is_empty()) {
            lines.push("\n**Key Findings**".into());
            for f in a.iter().take(5) {
                lines.push(format!("- {}", py_str(f)));
            }
        }
        if let Some(alerts) = s.summary["alerts"].as_array().filter(|a| !a.is_empty()) {
            lines.push("\n**Alerts**".into());
            for al in alerts.iter().take(5) {
                let text = py_str(al);
                let ascii: String = text
                    .chars()
                    .filter(|c| c.is_ascii())
                    .collect::<String>()
                    .trim()
                    .to_string();
                lines.push(format!(
                    "- {}",
                    if ascii.is_empty() {
                        text.trim().to_string()
                    } else {
                        ascii
                    }
                ));
            }
        }
        lines.push(String::new());
    }
    lines.join("\n").trim().to_string() + "\n"
}

pub fn aggregate_snapshots(snapshots: &[AnalysisSnapshot]) -> Value {
    let urls: i64 = snapshots.iter().map(AnalysisSnapshot::total_urls).sum();
    let alerts: usize = snapshots
        .iter()
        .map(|s| s.summary["alerts"].as_array().map_or(0, Vec::len))
        .sum();
    let mut highlights: Vec<Value> = vec![];
    for s in snapshots {
        if let Some(k) = s.summary["key_findings"].as_array() {
            highlights.extend(k.iter().take(2).cloned());
        }
    }
    highlights.truncate(6);
    let snaps: Vec<Value> = snapshots
        .iter()
        .map(|s| {
            obj([
                ("pipeline", s.name.clone().into()),
                ("metadata", s.metadata.clone()),
                ("insights", s.insights.clone()),
                ("summary", s.summary.clone()),
                (
                    "source",
                    s.path
                        .as_ref()
                        .map_or(String::new(), |p| p.display().to_string())
                        .into(),
                ),
            ])
        })
        .collect();
    obj([
        (
            "generated_at",
            Utc::now()
                .format("%Y-%m-%dT%H:%M:%S%.6f")
                .to_string()
                .into(),
        ),
        (
            "pipelines",
            snapshots
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>()
                .into(),
        ),
        (
            "totals",
            obj([("urls", urls.into()), ("alerts", alerts.into())]),
        ),
        ("highlights", highlights.into()),
        ("snapshots", snaps.into()),
    ])
}

/// `main()`: returns the exit code.
pub fn run(output_root: &str, print_stdout: bool) -> Result<i32> {
    let root = resolve(Path::new(output_root));
    if !root.exists() {
        eprintln!("Output directory not found: {}", root.display());
        return Ok(1);
    }
    let mut snaps = Vec::new();
    for (name, _) in ANALYSIS_TARGETS {
        if let Some(s) = extract_snapshot(name, &root.join(name))? {
            snaps.push(s);
        }
    }
    if snaps.is_empty() {
        eprintln!("No analysis results found to aggregate.");
        return Ok(1);
    }
    let aggregate = aggregate_snapshots(&snaps);
    let dir = root.join("SUMMARY");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("summary.json"),
        serde_json::to_string_pretty(&aggregate)?,
    )?;
    let report = build_markdown_report(&snaps, &aggregate);
    std::fs::write(dir.join("summary.md"), &report)?;
    if print_stdout {
        println!("{report}");
    }
    let _: Map<String, Value> = Map::new();
    Ok(0)
}
