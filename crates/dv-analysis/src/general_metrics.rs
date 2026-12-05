//! Port of `analysis/utils/general_metrics.py`.

use crate::pyurl::UrlResult;
use crate::url_utilities::{get_path_depth, parse_url_components};
use crate::util::{get_int, get_links, get_str, obj, Counter};
use indexmap::IndexMap;
use serde_json::{Map, Value};

/// `item.get("depth")`, falling back to path depth when missing/null (as the Python does).
fn depth_or_path(item: &Value, url: &str) -> UrlResult<i64> {
    match get_int(item, "depth") {
        Some(d) => Ok(d),
        None => Ok(get_path_depth(url)? as i64),
    }
}

pub fn calculate_depth_distribution(urls: &[String]) -> UrlResult<Value> {
    let mut depths = Vec::new();
    for u in urls {
        depths.push(get_path_depth(u)? as i64);
    }
    if depths.is_empty() {
        return Ok(obj([
            ("distribution", Value::Object(Map::new())),
            ("histogram", Value::Object(Map::new())),
            ("average", 0.into()),
            ("median", 0.into()),
            ("max", 0.into()),
            ("min", 0.into()),
            ("total_urls", 0.into()),
        ]));
    }
    let mut counter: Counter<i64> = Counter::new();
    for d in &depths {
        counter.add(*d);
    }
    let total = depths.len();
    let avg = depths.iter().sum::<i64>() as f64 / total as f64;
    let mut sorted = depths.clone();
    sorted.sort();
    let mut keys: Vec<(i64, i64)> = counter.iter().map(|(k, v)| (*k, *v)).collect();
    keys.sort();
    let mk = || {
        let mut m = Map::new();
        for (k, v) in &keys {
            m.insert(k.to_string(), (*v).into());
        }
        Value::Object(m)
    };
    Ok(obj([
        ("distribution", mk()),
        ("histogram", mk()),
        ("average", avg.into()),
        ("median", sorted[total / 2].into()),
        ("max", (*depths.iter().max().unwrap()).into()),
        ("min", (*depths.iter().min().unwrap()).into()),
        ("total_urls", total.into()),
    ]))
}

pub fn analyze_depth_patterns(data: &[Value]) -> UrlResult<Value> {
    struct P {
        count: i64,
        total_links: i64,
        total_path_length: i64,
        has_fragment: i64,
        has_query: i64,
        urls: Vec<String>,
    }
    let mut patterns: IndexMap<i64, P> = IndexMap::new();
    for item in data {
        let url = get_str(item, "url");
        if url.is_empty() {
            continue;
        }
        let depth = depth_or_path(item, url)?;
        let c = parse_url_components(url);
        let p = patterns.entry(depth).or_insert(P {
            count: 0,
            total_links: 0,
            total_path_length: 0,
            has_fragment: 0,
            has_query: 0,
            urls: vec![],
        });
        p.count += 1;
        p.urls.push(url.to_string());
        p.total_links += item
            .get("links")
            .and_then(Value::as_array)
            .map_or(0, |a| a.len() as i64);
        p.total_path_length += c.path.chars().count() as i64;
        if c.has_fragment {
            p.has_fragment += 1;
        }
        if c.has_query {
            p.has_query += 1;
        }
    }
    let _ = get_links;
    let mut result = Map::new();
    for (depth, p) in patterns {
        let n = p.count as f64;
        result.insert(
            depth.to_string(),
            obj([
                ("count", p.count.into()),
                ("avg_links", (p.total_links as f64 / n).into()),
                ("avg_path_length", (p.total_path_length as f64 / n).into()),
                (
                    "fragment_percentage",
                    (p.has_fragment as f64 / n * 100.0).into(),
                ),
                ("query_percentage", (p.has_query as f64 / n * 100.0).into()),
                (
                    "sample_urls",
                    p.urls.iter().take(5).cloned().collect::<Vec<_>>().into(),
                ),
            ]),
        );
    }
    Ok(Value::Object(result))
}

/// Returns `{depth(str): {count, avg_children, max_children, min_children, total_children}}`.
pub fn analyze_depth_flow(data: &[Value]) -> UrlResult<Map<String, Value>> {
    let mut parent_child: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut url_to_depth: IndexMap<String, i64> = IndexMap::new();
    for item in data {
        let url = get_str(item, "url");
        if url.is_empty() {
            continue;
        }
        let depth = depth_or_path(item, url)?;
        url_to_depth.insert(url.to_string(), depth);
        let parent = get_str(item, "parent_url");
        if !parent.is_empty() && parent != url {
            parent_child
                .entry(parent.to_string())
                .or_default()
                .push(url.to_string());
        }
    }
    let mut flow: IndexMap<i64, (i64, Vec<i64>)> = IndexMap::new();
    for (url, depth) in &url_to_depth {
        let e = flow.entry(*depth).or_insert((0, vec![]));
        e.0 += 1;
        e.1.push(parent_child.get(url).map_or(0, |v| v.len() as i64));
    }
    let mut result = Map::new();
    for (depth, (count, children)) in flow {
        let total: i64 = children.iter().sum();
        result.insert(
            depth.to_string(),
            obj([
                ("count", count.into()),
                ("avg_children", (total as f64 / count as f64).into()),
                (
                    "max_children",
                    children.iter().max().copied().unwrap_or(0).into(),
                ),
                (
                    "min_children",
                    children.iter().min().copied().unwrap_or(0).into(),
                ),
                ("total_children", total.into()),
            ]),
        );
    }
    Ok(result)
}

pub fn compute_depth_health_score(urls: &[String], optimal_range: (i64, i64)) -> UrlResult<Value> {
    let mut depths = Vec::new();
    for u in urls {
        depths.push(get_path_depth(u)? as i64);
    }
    if depths.is_empty() {
        return Ok(obj([
            ("depth_score", 0.into()),
            ("optimal_count", 0.into()),
            ("too_shallow", 0.into()),
            ("too_deep", 0.into()),
            ("optimal_percentage", 0.into()),
        ]));
    }
    let (lo, hi) = optimal_range;
    let optimal = depths.iter().filter(|d| lo <= **d && **d <= hi).count();
    let shallow = depths.iter().filter(|d| **d < lo).count();
    let deep = depths.iter().filter(|d| **d > hi).count();
    let total = depths.len();
    let pct = optimal as f64 / total as f64 * 100.0;
    Ok(obj([
        ("depth_score", pct.into()),
        ("optimal_count", optimal.into()),
        ("too_shallow", shallow.into()),
        ("too_deep", deep.into()),
        ("optimal_percentage", pct.into()),
        ("total_urls", total.into()),
    ]))
}

pub fn get_max_depth(data: &[Value]) -> UrlResult<i64> {
    let mut max_depth = 0;
    for item in data {
        let depth = match get_int(item, "depth") {
            Some(d) => d,
            None => {
                let url = get_str(item, "url");
                if url.is_empty() {
                    continue;
                }
                get_path_depth(url)? as i64
            }
        };
        if depth > max_depth {
            max_depth = depth;
        }
    }
    Ok(max_depth)
}

pub fn classify_depth_level(depth: i64) -> &'static str {
    if depth <= 1 {
        "shallow"
    } else if (2..=4).contains(&depth) {
        "optimal"
    } else if (5..=7).contains(&depth) {
        "deep"
    } else {
        "very_deep"
    }
}
