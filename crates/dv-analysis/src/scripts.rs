//! Ports of `scripts/*.py` (check_no_emoji, check_quality, cleanup_cache, find_duplicates,
//! save_metrics, view_trends).

use crate::config::project_root;
use crate::metrics_tracker::{create_tracker, MetricsTracker};
use crate::url_components::{get_components, get_normalized_url};
use crate::util::commas;
use anyhow::{bail, Result};
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

// ---- check_no_emoji --------------------------------------------------------------

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1f300..=0x1f9ff | 0x2600..=0x27bf | 0x1fa00..=0x1faff)
}

fn rglob_py(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                rglob_py(&p, out);
            } else if p.extension().is_some_and(|e| e == "py") {
                out.push(p);
            }
        }
    }
}

/// Returns `(exit_code, report_lines)`.
pub fn check_no_emoji(paths: &[String]) -> (i32, Vec<String>) {
    let files: Vec<PathBuf> = if paths.is_empty() {
        let mut v = Vec::new();
        rglob_py(Path::new("."), &mut v);
        v
    } else {
        paths.iter().map(PathBuf::from).collect()
    };
    let mut bad = false;
    let mut report = Vec::new();
    for path in files {
        if !path.is_file() || path.extension().is_none_or(|e| e != "py") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            if line.chars().any(is_emoji) {
                let t: String = line.trim().chars().take(80).collect();
                report.push(format!(
                    "{}:{}: emoji not allowed: {}",
                    path.display(),
                    i + 1,
                    t
                ));
                bad = true;
            }
        }
    }
    (i32::from(bad), report)
}

// ---- check_quality ---------------------------------------------------------------

pub fn check_quality(data_file: &str) -> Result<i32> {
    let path = Path::new(data_file);
    if !path.exists() {
        println!("Data file not found: {data_file}");
        return Ok(1);
    }
    println!(
        "\nQuick quality check for {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    let text = std::fs::read_to_string(path)?;
    let data: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    let total = data.len();
    println!("\nTotal URLs: {}", commas(total as i64));
    if total == 0 {
        bail!("ZeroDivisionError: division by zero");
    }
    let truthy = |v: Option<&Value>| v.is_some_and(crate::util::truthy);
    let with_title = data.iter().filter(|i| truthy(i.get("title"))).count();
    let with_links = data.iter().filter(|i| truthy(i.get("links"))).count();
    // Deviation from Python: a null/missing status_code is "not an error" (Python raises TypeError on null).
    let errors = data
        .iter()
        .filter(|i| {
            i.get("status_code")
                .and_then(Value::as_f64)
                .is_some_and(|s| s >= 400.0)
        })
        .count();
    let t = total as f64;
    println!("\nExtraction success:");
    println!(
        "  Titles extracted:  {} ({:.1}%)",
        commas(with_title as i64),
        with_title as f64 / t * 100.0
    );
    println!(
        "  Links extracted:   {} ({:.1}%)",
        commas(with_links as i64),
        with_links as f64 / t * 100.0
    );
    println!("\nErrors:");
    println!(
        "  Error URLs:        {} ({:.1}%)",
        commas(errors as i64),
        errors as f64 / t * 100.0
    );
    let unique: IndexSet<&str> = data
        .iter()
        .filter_map(|i| i.get("url").and_then(Value::as_str))
        .filter(|u| !u.is_empty())
        .collect();
    let dups = total as i64 - unique.len() as i64;
    println!("\nDuplication:");
    println!("  Unique URLs:       {}", commas(unique.len() as i64));
    println!(
        "  Duplicate URLs:    {} ({:.1}%)",
        commas(dups),
        dups as f64 / t * 100.0
    );
    let score = with_title as f64 / t * 40.0 + with_links as f64 / t * 30.0
        - errors as f64 / t * 20.0
        - dups as f64 / t * 10.0;
    let grade = if score >= 90.0 {
        "A"
    } else if score >= 80.0 {
        "B"
    } else if score >= 70.0 {
        "C"
    } else if score >= 60.0 {
        "D"
    } else {
        "F"
    };
    println!("\nOverall quality: {score:.1}/100 (Grade: {grade})");
    println!();
    Ok(0)
}

// ---- cleanup_cache ---------------------------------------------------------------

fn rglob_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                rglob_ext(&p, ext, out);
            } else if p.extension().is_some_and(|e| e == ext) {
                out.push(p);
            }
        }
    }
}

pub fn cleanup_cache(execute: bool, keep_days: i64) -> Result<i32> {
    println!(
        "{}",
        if execute {
            "Cache cleanup (execute mode)"
        } else {
            "Cache cleanup (dry run)"
        }
    );
    let root = project_root();
    let (mut total_size, mut total_files) = (0u64, 0u64);
    let cache_dirs: Vec<PathBuf> = [
        vec!["__pycache__"],
        vec!["analysis", "__pycache__"],
        vec!["analysis", "analyzers", "__pycache__"],
        vec!["analysis", "mappers", "__pycache__"],
        vec!["analysis", "shared", "__pycache__"],
        vec!["analysis", "utils", "__pycache__"],
        vec!["analysis", "tracking", "__pycache__"],
    ]
    .into_iter()
    .map(|parts| parts.iter().fold(root.clone(), |p, s| p.join(s)))
    .collect();
    let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();
    let action = if execute { "Delete" } else { "Found" };
    println!("Cleaning Python cache files:");
    for dir in cache_dirs {
        if dir.exists() {
            let mut files = Vec::new();
            rglob_ext(&dir, "pyc", &mut files);
            for f in files {
                let size = std::fs::metadata(&f)?.len();
                total_size += size;
                total_files += 1;
                println!("{action} {} ({} bytes)", rel(&f), commas(size as i64));
                if execute {
                    std::fs::remove_file(&f)?;
                }
            }
            if execute && dir.exists() && std::fs::remove_dir(&dir).is_ok() {
                println!("Removed empty {}/", rel(&dir));
            }
        }
    }
    let metrics_dir = root.join("metrics_history").join("snapshots");
    if metrics_dir.exists() {
        let cutoff = std::time::SystemTime::now()
            - std::time::Duration::from_secs((keep_days.max(0) as u64) * 86400);
        let mut old: Vec<PathBuf> = std::fs::read_dir(&metrics_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter(|p| {
                std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .is_ok_and(|m| m < cutoff)
            })
            .collect();
        old.sort();
        if !old.is_empty() {
            println!("\nOld metric snapshots (>{keep_days} days):");
            for f in old {
                let size = std::fs::metadata(&f)?.len();
                total_size += size;
                total_files += 1;
                println!(
                    "{action} {} ({} bytes)",
                    f.file_name().unwrap_or_default().to_string_lossy(),
                    commas(size as i64)
                );
                if execute {
                    std::fs::remove_file(&f)?;
                }
            }
        }
    }
    println!("Total files: {total_files}");
    println!(
        "Total size: {:.2} KB ({} bytes)",
        total_size as f64 / 1024.0,
        commas(total_size as i64)
    );
    if execute {
        println!("Cleanup complete.");
    } else {
        println!("Run with --execute to delete these files.");
    }
    Ok(0)
}

// ---- find_duplicates -------------------------------------------------------------

pub fn find_exact_duplicates(urls: &[String]) -> IndexMap<String, Vec<String>> {
    let mut g: IndexMap<String, Vec<String>> = IndexMap::new();
    for u in urls {
        g.entry(u.clone()).or_default().push(u.clone());
    }
    g
}

pub fn find_fragment_duplicates(urls: &[String]) -> IndexMap<String, Vec<String>> {
    let mut g: IndexMap<String, Vec<String>> = IndexMap::new();
    for u in urls {
        g.entry(get_normalized_url(u, true, false))
            .or_default()
            .push(u.clone());
    }
    g
}

pub fn find_param_duplicates(urls: &[String]) -> IndexMap<String, Vec<String>> {
    let mut g: IndexMap<String, Vec<String>> = IndexMap::new();
    for u in urls {
        let c = get_components(u);
        g.entry(format!("{}://{}{}", c.scheme, c.netloc, c.path))
            .or_default()
            .push(u.clone());
    }
    g
}

pub fn find_duplicates(data_file: &str, by_fragment: bool, by_params: bool) -> Result<i32> {
    let path = Path::new(data_file);
    if !path.exists() {
        println!("Data file not found: {data_file}");
        return Ok(1);
    }
    println!("Duplicate URL finder");
    let text = std::fs::read_to_string(path)?;
    let mut urls: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if let Some(u) = v
                .get("url")
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty())
            {
                urls.push(u.to_string());
            }
        }
    }
    println!("Total URLs: {}", commas(urls.len() as i64));
    let groups = if by_fragment {
        println!("Mode: fragment differences");
        find_fragment_duplicates(&urls)
    } else if by_params {
        println!("Mode: parameter differences");
        find_param_duplicates(&urls)
    } else {
        println!("Mode: exact matches");
        find_exact_duplicates(&urls)
    };
    let dup: Vec<(&String, &Vec<String>)> = groups.iter().filter(|(_, v)| v.len() > 1).collect();
    let wasted: usize = dup.iter().map(|(_, v)| v.len() - 1).sum();
    if urls.is_empty() {
        bail!("ZeroDivisionError: division by zero");
    }
    println!("Results:");
    println!("  Duplicate groups: {}", commas(dup.len() as i64));
    println!(
        "  Wasted URLs: {} ({:.1}%)",
        commas(wasted as i64),
        wasted as f64 / urls.len() as f64 * 100.0
    );
    if !dup.is_empty() {
        println!("Top duplicate clusters:");
        let mut sorted = dup.clone();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.1.len()));
        for (i, (base, list)) in sorted.iter().take(10).enumerate() {
            println!("{}. {} duplicates", i + 1, list.len());
            println!("   Base: {base}");
            for u in list.iter().take(3) {
                println!("     {u}");
            }
            if list.len() > 3 {
                println!("     ... {} more", list.len() - 3);
            }
        }
    }
    Ok(0)
}

// ---- save_metrics ----------------------------------------------------------------

pub fn save_metrics(run_id: Option<&str>, metadata: &[String], results_file: &str) -> Result<i32> {
    let p = Path::new(results_file);
    if !p.exists() {
        println!("Results file not found: {results_file}");
        println!("Run the analysis first to generate results.");
        return Ok(1);
    }
    let analysis: Value = serde_json::from_str(&std::fs::read_to_string(p)?)?;
    let mut md = serde_json::Map::new();
    for item in metadata {
        if let Some((k, v)) = item.split_once('=') {
            md.insert(k.to_string(), v.into());
        }
    }
    let tracker = create_tracker("metrics_history")?;
    let km = tracker.extract_key_metrics(&analysis);
    let id = tracker.save_snapshot(&km, run_id, Some(&Value::Object(md)))?;
    println!("Metrics saved with ID: {id}");
    let snaps = tracker.list_snapshots();
    if snaps.len() >= 2 {
        println!("Quick comparison with previous run:");
        let cmp = tracker.compare_snapshots(
            snaps[snaps.len() - 2]["snapshot_id"].as_str().unwrap_or(""),
            snaps[snaps.len() - 1]["snapshot_id"].as_str().unwrap_or(""),
        );
        let empty = vec![];
        let imps = cmp
            .get("improvements")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        let regs = cmp
            .get("regressions")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        println!("Improvements: {}", imps.len());
        for i in imps.iter().take(3) {
            println!(
                "{}: {:+.1}%",
                i["metric"].as_str().unwrap_or(""),
                i["percent"].as_f64().unwrap_or(0.0)
            );
        }
        println!("Regressions: {}", regs.len());
        for r in regs.iter().take(3) {
            println!(
                "{}: {:+.1}%",
                r["metric"].as_str().unwrap_or(""),
                r["percent"].as_f64().unwrap_or(0.0)
            );
        }
    }
    println!("Tip: Run 'dv-analysis view-trends' to see historical trends");
    Ok(0)
}

// ---- view_trends -----------------------------------------------------------------

pub fn format_timestamp(iso: &str) -> String {
    let s = iso.replace('Z', "+00:00");
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&s) {
        return dt.naive_local().format("%Y-%m-%d %H:%M:%S").to_string();
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d"] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(iso, fmt) {
            return dt.format("%Y-%m-%d %H:%M:%S").to_string();
        }
    }
    iso.to_string()
}

fn f64_of(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn print_summary_report(t: &MetricsTracker) {
    println!("Performance trends summary");
    let r = t.generate_summary_report();
    if r["status"] == "insufficient_data" {
        println!("{}", r["message"].as_str().unwrap_or(""));
        println!("Run your scraper and store metrics with: dv-analysis save-metrics");
        return;
    }
    println!("Total snapshots: {}", r["total_snapshots"]);
    let l = &r["latest_snapshot"];
    println!(
        "Latest snapshot: {} ({})",
        l["snapshot_id"].as_str().unwrap_or(""),
        format_timestamp(l["timestamp"].as_str().unwrap_or(""))
    );
    println!("{}", r["summary"].as_str().unwrap_or(""));
    println!("Key metric trends (last 5 runs):");
    if let Some(trends) = r["trends"].as_object() {
        for (name, trend) in trends {
            if let Some(dp) = trend["data_points"].as_array().filter(|d| !d.is_empty()) {
                let first = f64_of(&dp[0]["value"]).unwrap_or(0.0);
                let last = f64_of(&dp[dp.len() - 1]["value"]).unwrap_or(0.0);
                println!(
                    "{name}: first={first:.2}, latest={last:.2}, trend={}",
                    trend["trend"].as_str().unwrap_or("")
                );
            }
        }
    }
}

fn print_snapshot_list(t: &MetricsTracker) {
    println!("Saved metrics snapshots");
    let snaps = t.list_snapshots();
    if snaps.is_empty() {
        println!("No snapshots found.");
        println!("Run your scraper and save metrics with: dv-analysis save-metrics");
        return;
    }
    println!("Total snapshots: {}", snaps.len());
    for s in &snaps {
        let mut ms = String::new();
        if let Some(m) = s["metadata"].as_object().filter(|m| !m.is_empty()) {
            let items: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_str().map_or(v.to_string(), String::from)))
                .collect();
            ms = format!(" ({})", items.join(", "));
        }
        println!("{}", s["snapshot_id"].as_str().unwrap_or(""));
        println!(
            "Time: {}{}",
            format_timestamp(s["timestamp"].as_str().unwrap_or("")),
            ms
        );
    }
}

fn print_comparison(t: &MetricsTracker, id1: &str, id2: &str) {
    println!("Snapshot comparison");
    let c = t.compare_snapshots(id1, id2);
    if c.as_object().is_none_or(|o| o.is_empty()) {
        println!("Could not load one or both snapshots.");
        return;
    }
    println!(
        "Baseline: {} ({})",
        c["baseline"]["snapshot_id"].as_str().unwrap_or(""),
        format_timestamp(c["baseline"]["timestamp"].as_str().unwrap_or(""))
    );
    println!(
        "Comparison: {} ({})",
        c["comparison"]["snapshot_id"].as_str().unwrap_or(""),
        format_timestamp(c["comparison"]["timestamp"].as_str().unwrap_or(""))
    );
    for (label, key) in [
        ("Improvements", "improvements"),
        ("Regressions", "regressions"),
    ] {
        let mut list: Vec<&Value> = c[key]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        if !list.is_empty() {
            println!("{label} ({}):", list.len());
            crate::util::sort_desc_by(&mut list, |x| x["percent"].as_f64().unwrap_or(0.0).abs());
            for i in list {
                println!(
                    "{}: {:+8.1}% (delta {:+.2})",
                    i["metric"].as_str().unwrap_or(""),
                    i["percent"].as_f64().unwrap_or(0.0),
                    i["delta"].as_f64().unwrap_or(0.0)
                );
            }
        }
    }
    if let Some(md) = c["metrics_delta"].as_object() {
        let stable: Vec<&String> = md
            .iter()
            .filter(|(_, v)| v["percent_change"].as_f64().unwrap_or(0.0).abs() < 1.0)
            .map(|(k, _)| k)
            .collect();
        if !stable.is_empty() {
            println!("Stable ({} metrics):", stable.len());
            for m in stable.iter().take(10) {
                println!(
                    "{}: {:.2} (no significant change)",
                    m,
                    md[m.as_str()]["current"].as_f64().unwrap_or(0.0)
                );
            }
        }
    }
}

fn print_metric_trend(t: &MetricsTracker, metric: &str) {
    println!("Trend: {metric}");
    let trend = t.generate_trend_report(metric, 20);
    let Some(dp) = trend["data_points"].as_array().filter(|d| !d.is_empty()) else {
        println!("No data found for metric: {metric}");
        return;
    };
    println!("Trend direction: {}", trend["trend"].as_str().unwrap_or(""));
    println!("Data points: {}", dp.len());
    for (i, p) in dp.iter().enumerate() {
        let ts = format_timestamp(p["timestamp"].as_str().unwrap_or(""));
        let value = &p["value"];
        if i > 0 {
            if let (Some(v), Some(prev)) = (value.as_f64(), dp[i - 1]["value"].as_f64()) {
                let pct = if prev != 0.0 {
                    (v - prev) / prev * 100.0
                } else {
                    0.0
                };
                println!("{ts} {v:8.2} ({pct:+.1}%)");
            } else {
                println!("{ts} {value}");
            }
        } else {
            println!("{ts} {:8.2} (baseline)", value.as_f64().unwrap_or(0.0));
        }
    }
}

pub fn view_trends(list: bool, compare: Option<(&str, &str)>, metric: Option<&str>) -> Result<i32> {
    let t = create_tracker("metrics_history")?;
    if list {
        print_snapshot_list(&t);
    } else if let Some((a, b)) = compare {
        print_comparison(&t, a, b);
    } else if let Some(m) = metric {
        print_metric_trend(&t, m);
    } else {
        print_summary_report(&t);
    }
    let _ = json!(null);
    Ok(0)
}
