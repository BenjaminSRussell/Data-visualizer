//! Port of `analysis/url_normalizer.py`.

use crate::pyurl::{parse_qs, py_lower, urlparse, urlunparse, ParseResult, UrlResult};
use crate::tld;
use crate::util::{commas, get_int, obj, truthy};
use anyhow::{Context, Result};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Default)]
pub struct NormalizationStats {
    pub total_input: i64,
    pub total_output: i64,
    pub fragments_removed: i64,
    pub duplicates_merged: i64,
    pub urls_cleaned: i64,
}

impl NormalizationStats {
    pub fn to_value(&self) -> Value {
        obj([
            ("total_input", self.total_input.into()),
            ("total_output", self.total_output.into()),
            ("fragments_removed", self.fragments_removed.into()),
            ("duplicates_merged", self.duplicates_merged.into()),
            ("urls_cleaned", self.urls_cleaned.into()),
        ])
    }
}

#[derive(Default)]
pub struct URLNormalizer {
    pub normalization_stats: NormalizationStats,
}

pub fn normalize_url(url: &str, remove_fragment: bool, remove_query: bool) -> UrlResult<String> {
    let p = urlparse(url)?;
    let scheme = if p.scheme.is_empty() {
        "https".to_string()
    } else {
        p.scheme.to_ascii_lowercase()
    };
    let netloc = py_lower(&p.netloc);
    let mut path = p.path.clone();
    if path != "/" && path.ends_with('/') {
        path = path.trim_end_matches('/').to_string();
    }
    Ok(urlunparse(&ParseResult {
        scheme,
        netloc,
        path,
        params: String::new(),
        query: if remove_query { String::new() } else { p.query },
        fragment: if remove_fragment {
            String::new()
        } else {
            p.fragment
        },
    }))
}

pub fn get_url_hash(url: &str) -> UrlResult<String> {
    let n = normalize_url(url, true, false)?;
    Ok(Sha256::digest(n.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn set_key(v: &mut Value, k: &str, val: Value) {
    if let Value::Object(m) = v {
        m.insert(k.to_string(), val);
    }
}

fn links_len(v: &Value) -> usize {
    v.get("links").and_then(Value::as_array).map_or(0, Vec::len)
}

impl URLNormalizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn normalize_batch(
        &mut self,
        url_data: &[Value],
        remove_fragments: bool,
        merge_metadata: bool,
    ) -> UrlResult<Vec<Value>> {
        self.normalization_stats.total_input = url_data.len() as i64;
        let mut groups: IndexMap<String, Vec<&Value>> = IndexMap::new();
        for item in url_data {
            let url = item.get("url").and_then(Value::as_str).unwrap_or("");
            let n = normalize_url(url, remove_fragments, false)?;
            groups.entry(n).or_default().push(item);
        }
        let mut out = Vec::new();
        for (normalized, items) in groups {
            let mut merged;
            if items.len() == 1 {
                merged = items[0].clone();
                set_key(&mut merged, "url", normalized.clone().into());
                set_key(&mut merged, "url_hash", get_url_hash(&normalized)?.into());
            } else {
                merged = self.merge_duplicate_urls(&normalized, &items, merge_metadata)?;
                self.normalization_stats.duplicates_merged += items.len() as i64 - 1;
            }
            let mf = urlparse(merged.get("url").and_then(Value::as_str).unwrap_or(""))?.fragment;
            let of = urlparse(items[0].get("url").and_then(Value::as_str).unwrap_or(""))?.fragment;
            if mf != of {
                self.normalization_stats.fragments_removed += 1;
            }
            out.push(merged);
        }
        self.normalization_stats.total_output = out.len() as i64;
        self.normalization_stats.urls_cleaned = out.len() as i64;
        Ok(out)
    }

    fn merge_duplicate_urls(
        &self,
        normalized_url: &str,
        dups: &[&Value],
        merge_metadata: bool,
    ) -> UrlResult<Value> {
        let key = |x: &Value| {
            (
                x.get("content_type").is_some_and(truthy),
                x.get("title").is_some_and(truthy),
                links_len(x) as i64,
                -get_int(x, "depth").unwrap_or(999),
            )
        };
        // `max` keeps the first maximal element.
        let mut best = dups[0];
        for d in &dups[1..] {
            if key(d) > key(best) {
                best = d;
            }
        }
        let mut merged = best.clone();
        set_key(&mut merged, "url", normalized_url.into());
        set_key(
            &mut merged,
            "url_hash",
            get_url_hash(normalized_url)?.into(),
        );
        if merge_metadata {
            let mut frags: Vec<String> = Vec::new();
            for d in dups {
                let f = urlparse(d.get("url").and_then(Value::as_str).unwrap_or(""))?.fragment;
                if !f.is_empty() && !frags.contains(&f) {
                    frags.push(f);
                }
            }
            if !frags.is_empty() {
                set_key(&mut merged, "fragments", frags.into());
            }
            // Python uses `list(set(...))` (unordered); first-seen order is used here.
            let mut links: Vec<Value> = Vec::new();
            for d in dups {
                if let Some(a) = d.get("links").and_then(Value::as_array) {
                    for l in a {
                        if !links.contains(l) {
                            links.push(l.clone());
                        }
                    }
                }
            }
            set_key(&mut merged, "links", Value::Array(links));
            let times: Vec<&Value> = dups
                .iter()
                .filter_map(|d| d.get("discovered_at"))
                .filter(|v| truthy(v))
                .collect();
            if !times.is_empty() {
                let mut min = times[0];
                for t in &times[1..] {
                    let less = match (t.as_f64(), min.as_f64()) {
                        (Some(a), Some(b)) => a < b,
                        _ => t.as_str().unwrap_or("") < min.as_str().unwrap_or(""),
                    };
                    if less {
                        min = t;
                    }
                }
                set_key(&mut merged, "discovered_at", min.clone());
            }
            set_key(&mut merged, "merged_count", dups.len().into());
            let srcs: Vec<Value> = dups
                .iter()
                .map(|d| d.get("url").cloned().unwrap_or(Value::Null))
                .collect();
            set_key(&mut merged, "source_urls", Value::Array(srcs));
        }
        Ok(merged)
    }

    pub fn extract_components(&self, url: &str) -> UrlResult<Value> {
        let p = urlparse(url)?;
        let ex = tld::extract(url);
        let segs: Vec<String> = p
            .path
            .split('/')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        let last = p.path.rsplit('/').next().unwrap_or("").to_string();
        let qp = if p.query.is_empty() {
            IndexMap::new()
        } else {
            parse_qs(&p.query, false)
        };
        let mut qpv = Map::new();
        for (k, v) in &qp {
            qpv.insert(k.clone(), v.clone().into());
        }
        Ok(obj([
            ("scheme", p.scheme.clone().into()),
            ("netloc", p.netloc.clone().into()),
            ("path", p.path.clone().into()),
            ("query", p.query.clone().into()),
            ("fragment", p.fragment.clone().into()),
            ("subdomain", ex.subdomain.clone().into()),
            ("domain", ex.domain.clone().into()),
            ("suffix", ex.suffix.clone().into()),
            ("registered_domain", ex.registered_domain().into()),
            ("fqdn", ex.fqdn().into()),
            ("path_depth", segs.len().into()),
            ("path_segments", segs.into()),
            ("query_params", Value::Object(qpv)),
            ("query_param_count", qp.len().into()),
            (
                "filename",
                if last.is_empty() {
                    Value::Null
                } else {
                    last.clone().into()
                },
            ),
            (
                "file_extension",
                if last.contains('.') {
                    p.path.rsplit('.').next().unwrap_or("").to_string().into()
                } else {
                    Value::Null
                },
            ),
        ]))
    }

    pub fn get_stats(&self) -> Value {
        self.normalization_stats.to_value()
    }

    pub fn format_stats(&self) -> String {
        let s = &self.normalization_stats;
        let reduction = s.total_input - s.total_output;
        let pct = if s.total_input != 0 {
            reduction as f64 / s.total_input as f64 * 100.0
        } else {
            0.0
        };
        format!(
            "URL normalization statistics\nInput URLs: {}\nOutput URLs: {}\nReduction: {} URLs ({:.1}%)\nFragments removed: {}\nDuplicates merged: {}",
            commas(s.total_input),
            commas(s.total_output),
            commas(reduction),
            pct,
            commas(s.fragments_removed),
            commas(s.duplicates_merged)
        )
    }

    pub fn print_stats(&self) {
        println!("{}", self.format_stats());
    }
}

/// `normalize_jsonl_file`.
pub fn normalize_jsonl_file(
    input_file: &str,
    output_file: &str,
    remove_fragments: bool,
) -> Result<Vec<Value>> {
    let text =
        std::fs::read_to_string(input_file).with_context(|| format!("reading {input_file}"))?;
    let mut urls = Vec::new();
    for line in text.lines() {
        if !line.trim().is_empty() {
            urls.push(serde_json::from_str::<Value>(line)?);
        }
    }
    println!(
        "Loaded {} URLs from {}",
        commas(urls.len() as i64),
        input_file
    );
    let mut n = URLNormalizer::new();
    let normalized = n.normalize_batch(&urls, remove_fragments, true)?;
    let mut out = String::new();
    for item in &normalized {
        out.push_str(&serde_json::to_string(item)?);
        out.push('\n');
    }
    std::fs::write(output_file, out)?;
    println!(
        "Saved {} normalized URLs to {}",
        commas(normalized.len() as i64),
        output_file
    );
    n.print_stats();
    Ok(normalized)
}
