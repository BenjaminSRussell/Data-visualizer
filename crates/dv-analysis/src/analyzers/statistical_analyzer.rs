//! Port of `analysis/analyzers/statistical_analyzer.py` (numpy/scipy replaced by `crate::stats`).

use crate::general_metrics::compute_depth_health_score;
use crate::stats;
use crate::url_utilities::{extract_fragment, get_path_length, get_query_param_count};
use crate::util::{get_int, get_str, obj, truthy, Counter};
use anyhow::{bail, Result};
use indexmap::IndexMap;
use serde_json::{Map, Value};

#[derive(Default)]
pub struct StatisticalAnalyzer {
    urls: Vec<String>,
    depths: Vec<i64>,
    path_lengths: Vec<i64>,
    query_counts: Vec<i64>,
    fragment_counts: Vec<i64>,
    link_counts: Vec<i64>,
}

fn f(v: &[i64]) -> Vec<f64> {
    v.iter().map(|x| *x as f64).collect()
}

fn health_grade(score: f64) -> &'static str {
    if score >= 90.0 {
        "A"
    } else if score >= 80.0 {
        "B"
    } else if score >= 70.0 {
        "C"
    } else if score >= 60.0 {
        "D"
    } else {
        "F"
    }
}

fn interpret_correlation(corr: f64) -> String {
    let a = corr.abs();
    let direction = if corr > 0.0 { "positive" } else { "negative" };
    let strength = if a < 0.1 {
        "negligible"
    } else if a < 0.3 {
        "weak"
    } else if a < 0.5 {
        "moderate"
    } else if a < 0.7 {
        "strong"
    } else {
        "very strong"
    };
    format!("{strength} {direction} correlation")
}

impl StatisticalAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn analyze(&mut self, data: &[Value]) -> Result<Value> {
        self.extract_features(data);
        Ok(obj([
            ("summary_stats", self.compute_summary_stats()),
            ("distributions", self.analyze_distributions()),
            ("correlations", self.compute_correlations()),
            ("anomalies", self.detect_anomalies()),
            ("depth_analysis", self.analyze_depth_patterns()),
            ("link_analysis", self.analyze_link_patterns()),
            ("url_health", self.compute_url_health()?),
            ("temporal_patterns", self.analyze_temporal_patterns(data)?),
            ("content_analysis", self.analyze_content_patterns(data)),
        ]))
    }

    fn extract_features(&mut self, data: &[Value]) {
        for item in data {
            let url = get_str(item, "url");
            self.urls.push(url.to_string());
            self.depths.push(get_int(item, "depth").unwrap_or(0));
            let feats = (|| -> crate::pyurl::UrlResult<(i64, i64, i64)> {
                let pl = get_path_length(url)? as i64;
                let qc = get_query_param_count(url)? as i64;
                let fr = i64::from(extract_fragment(url)?.is_some_and(|s| !s.is_empty()));
                Ok((pl, qc, fr))
            })();
            let (pl, qc, fr) = feats.unwrap_or((0, 0, 0));
            self.path_lengths.push(pl);
            self.query_counts.push(qc);
            self.fragment_counts.push(fr);
            self.link_counts.push(
                item.get("links")
                    .and_then(Value::as_array)
                    .map_or(0, |a| a.len() as i64),
            );
        }
    }

    fn compute_summary_stats(&self) -> Value {
        let mut m = Map::new();
        m.insert("total_urls".into(), self.urls.len().into());
        let mut add = |data: &[i64], name: &str| {
            let a = f(data);
            let nonempty = !a.is_empty();
            let val = |x: f64| {
                if nonempty {
                    Value::from(x)
                } else {
                    Value::from(0)
                }
            };
            m.insert(format!("{name}_count"), a.len().into());
            m.insert(
                format!("{name}_mean"),
                val(if nonempty { stats::mean(&a) } else { 0.0 }),
            );
            m.insert(
                format!("{name}_median"),
                val(if nonempty { stats::median(&a) } else { 0.0 }),
            );
            m.insert(
                format!("{name}_std"),
                val(if nonempty { stats::std(&a) } else { 0.0 }),
            );
            m.insert(
                format!("{name}_min"),
                val(if nonempty { stats::min(&a) } else { 0.0 }),
            );
            m.insert(
                format!("{name}_max"),
                val(if nonempty { stats::max(&a) } else { 0.0 }),
            );
            m.insert(
                format!("{name}_q25"),
                val(if nonempty {
                    stats::percentile(&a, 25.0)
                } else {
                    0.0
                }),
            );
            m.insert(
                format!("{name}_q75"),
                val(if nonempty {
                    stats::percentile(&a, 75.0)
                } else {
                    0.0
                }),
            );
        };
        add(&self.depths, "depth");
        add(&self.path_lengths, "path_length");
        add(&self.query_counts, "query_params");
        add(&self.link_counts, "outbound_links");
        Value::Object(m)
    }

    fn create_histogram(data: &[i64], name: &str, bins: usize) -> Value {
        if data.is_empty() {
            return obj([
                ("bins", Value::Array(vec![])),
                ("counts", Value::Array(vec![])),
            ]);
        }
        let (counts, edges) = stats::histogram(&f(data), bins);
        obj([
            ("bins", edges.into()),
            ("counts", counts.into()),
            ("name", name.into()),
        ])
    }

    fn analyze_distributions(&self) -> Value {
        let mut counter: Counter<i64> = Counter::new();
        for d in &self.depths {
            counter.add(*d);
        }
        let mut keys: Vec<(i64, i64)> = counter.iter().map(|(k, v)| (*k, *v)).collect();
        keys.sort();
        let mut dd = Map::new();
        for (k, v) in keys {
            dd.insert(k.to_string(), v.into());
        }
        let mut m = Map::new();
        m.insert("depth_distribution".into(), Value::Object(dd));
        m.insert(
            "depth_histogram".into(),
            Self::create_histogram(&self.depths, "Depth", 10),
        );
        m.insert(
            "path_length_histogram".into(),
            Self::create_histogram(&self.path_lengths, "Path Length", 20),
        );
        m.insert(
            "link_count_histogram".into(),
            Self::create_histogram(&self.link_counts, "Link Count", 20),
        );
        if self.depths.len() > 8 {
            let sample: Vec<f64> = f(&self.depths[..self.depths.len().min(5000)]);
            let (_, p) = stats::shapiro(&sample);
            m.insert(
                "depth_normality_test".into(),
                obj([("is_normal", (p > 0.05).into()), ("p_value", p.into())]),
            );
        }
        Value::Object(m)
    }

    fn corr_entry(a: &[i64], b: &[i64]) -> Value {
        let (r, p) = stats::pearsonr(&f(a), &f(b));
        obj([
            ("correlation", r.into()),
            ("p_value", p.into()),
            ("significant", (p < 0.05).into()),
            ("interpretation", interpret_correlation(r).into()),
        ])
    }

    fn compute_correlations(&self) -> Value {
        let mut m = Map::new();
        if self.depths.len() > 1 {
            m.insert(
                "depth_vs_link_count".into(),
                Self::corr_entry(&self.depths, &self.link_counts),
            );
            m.insert(
                "depth_vs_path_length".into(),
                Self::corr_entry(&self.depths, &self.path_lengths),
            );
            m.insert(
                "path_length_vs_link_count".into(),
                Self::corr_entry(&self.path_lengths, &self.link_counts),
            );
        }
        Value::Object(m)
    }

    fn find_outliers(data: &[i64], urls: &[String]) -> Value {
        if data.is_empty() {
            return obj([("count", 0.into()), ("examples", Value::Array(vec![]))]);
        }
        let arr = f(data);
        let q1 = stats::percentile(&arr, 25.0);
        let q3 = stats::percentile(&arr, 75.0);
        let iqr = q3 - q1;
        let lower = q1 - 1.5 * iqr;
        let upper = q3 + 1.5 * iqr;
        let idx: Vec<usize> = (0..arr.len())
            .filter(|&i| arr[i] < lower || arr[i] > upper)
            .collect();
        let (mean, std) = (stats::mean(&arr), stats::std(&arr));
        let examples: Vec<Value> = idx
            .iter()
            .take(10)
            .map(|&i| {
                obj([
                    ("url", urls[i].clone().into()),
                    ("value", arr[i].into()),
                    (
                        "z_score",
                        if std > 0.0 {
                            Value::from((arr[i] - mean) / std)
                        } else {
                            0.into()
                        },
                    ),
                ])
            })
            .collect();
        obj([
            ("count", idx.len().into()),
            (
                "percentage",
                (idx.len() as f64 / data.len() as f64 * 100.0).into(),
            ),
            ("lower_bound", lower.into()),
            ("upper_bound", upper.into()),
            ("examples", examples.into()),
        ])
    }

    fn detect_anomalies(&self) -> Value {
        obj([
            (
                "depth_outliers",
                Self::find_outliers(&self.depths, &self.urls),
            ),
            (
                "path_length_outliers",
                Self::find_outliers(&self.path_lengths, &self.urls),
            ),
            (
                "link_count_outliers",
                Self::find_outliers(&self.link_counts, &self.urls),
            ),
        ])
    }

    fn analyze_depth_patterns(&self) -> Value {
        #[derive(Default)]
        struct P {
            count: i64,
            links: i64,
            plen: i64,
            frag: i64,
            query: i64,
        }
        let mut pats: IndexMap<i64, P> = IndexMap::new();
        for (i, d) in self.depths.iter().enumerate() {
            let p = pats.entry(*d).or_default();
            p.count += 1;
            p.links += self.link_counts[i];
            p.plen += self.path_lengths[i];
            p.frag += self.fragment_counts[i];
            p.query += i64::from(self.query_counts[i] > 0);
        }
        let mut out = Map::new();
        for (d, p) in pats {
            let c = p.count as f64;
            out.insert(
                d.to_string(),
                obj([
                    ("count", p.count.into()),
                    ("avg_links", (p.links as f64 / c).into()),
                    ("avg_path_length", (p.plen as f64 / c).into()),
                    ("has_fragment", p.frag.into()),
                    ("has_query", p.query.into()),
                    ("fragment_percentage", (p.frag as f64 / c * 100.0).into()),
                    ("query_percentage", (p.query as f64 / c * 100.0).into()),
                ]),
            );
        }
        Value::Object(out)
    }

    fn analyze_link_patterns(&self) -> Value {
        let mut m = Map::new();
        let no_links = self.link_counts.iter().filter(|c| **c == 0).count();
        m.insert(
            "dead_end_pages".into(),
            obj([
                ("count", no_links.into()),
                (
                    "percentage",
                    if self.link_counts.is_empty() {
                        Value::from(0)
                    } else {
                        Value::from(no_links as f64 / self.link_counts.len() as f64 * 100.0)
                    },
                ),
            ]),
        );
        if !self.link_counts.is_empty() {
            let threshold = stats::percentile(&f(&self.link_counts), 95.0);
            let hubs: Vec<usize> = (0..self.link_counts.len())
                .filter(|&i| self.link_counts[i] as f64 >= threshold)
                .collect();
            let ex: Vec<Value> = hubs
                .iter()
                .take(10)
                .map(|&i| {
                    obj([
                        ("url", self.urls[i].clone().into()),
                        ("link_count", self.link_counts[i].into()),
                    ])
                })
                .collect();
            m.insert(
                "hub_pages".into(),
                obj([
                    ("count", hubs.len().into()),
                    ("threshold", threshold.into()),
                    ("examples", ex.into()),
                ]),
            );
        }
        Value::Object(m)
    }

    fn compute_url_health(&self) -> Result<Value> {
        let n = self.urls.len();
        let optimal = self
            .urls
            .iter()
            .filter(|u| (50..=100).contains(&u.chars().count()))
            .count();
        let url_length_score = if n > 0 {
            optimal as f64 / n as f64 * 100.0
        } else {
            0.0
        };
        let dh = compute_depth_health_score(&self.urls, (2, 4))?;
        let depth_score = dh["depth_score"].as_f64().unwrap_or(0.0);
        let rate = if self.fragment_counts.is_empty() {
            0.0
        } else {
            self.fragment_counts.iter().sum::<i64>() as f64 / self.fragment_counts.len() as f64
                * 100.0
        };
        let fragment_score = (100.0 - rate).max(0.0);
        let overall = url_length_score * 0.3 + depth_score * 0.4 + fragment_score * 0.3;
        Ok(obj([
            ("url_length_score", url_length_score.into()),
            ("depth_score", depth_score.into()),
            ("fragment_score", fragment_score.into()),
            ("overall_health", overall.into()),
            ("health_grade", health_grade(overall).into()),
        ]))
    }

    fn analyze_temporal_patterns(&self, data: &[Value]) -> Result<Value> {
        let ts: Vec<&Value> = data
            .iter()
            .filter_map(|i| i.get("discovered_at"))
            .filter(|v| truthy(v))
            .collect();
        if ts.is_empty() {
            return Ok(obj([("available", false.into())]));
        }
        let mut nums = Vec::new();
        for t in &ts {
            match t.as_f64() {
                Some(x) => nums.push(x),
                None => bail!("unsupported operand type(s) for -: 'str' and 'str'"),
            }
        }
        let (mn, mx) = (stats::min(&nums), stats::max(&nums));
        let pick = |target: f64| -> Value {
            ts.iter()
                .find(|v| v.as_f64() == Some(target))
                .map(|v| (*v).clone())
                .unwrap()
        };
        let span = mx - mn;
        let span_v = {
            let (a, b) = (pick(mx), pick(mn));
            match (a.as_i64(), b.as_i64()) {
                (Some(a), Some(b)) => Value::from(a - b),
                _ => Value::from(span),
            }
        };
        let mut m = Map::new();
        m.insert("available".into(), true.into());
        m.insert("first_discovered".into(), pick(mn));
        m.insert("last_discovered".into(), pick(mx));
        m.insert("time_span_seconds".into(), span_v);
        m.insert(
            "discovery_rate".into(),
            if mx != mn {
                Value::from(nums.len() as f64 / span)
            } else {
                0.into()
            },
        );
        if span > 0.0 {
            let bucket = span / 10.0;
            let mut c: Counter<i64> = Counter::new();
            for t in &nums {
                c.add(((t - mn) / bucket) as i64);
            }
            let mut tl = Map::new();
            for (k, v) in c.iter() {
                tl.insert(k.to_string(), (*v).into());
            }
            m.insert("discovery_timeline".into(), Value::Object(tl));
        }
        Ok(Value::Object(m))
    }

    fn analyze_content_patterns(&self, data: &[Value]) -> Value {
        let mut cts: Counter<String> = Counter::new();
        for item in data {
            if let Some(ct) = item
                .get("content_type")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                cts.add(ct.split(';').next().unwrap_or("").trim().to_string());
            }
        }
        let mut codes: IndexMap<String, (f64, i64)> = IndexMap::new();
        for item in data {
            if let Some(sc) = item.get("status_code").filter(|v| truthy(v)) {
                let e = codes
                    .entry(sc.to_string())
                    .or_insert((sc.as_f64().unwrap_or(f64::NAN), 0));
                e.1 += 1;
            }
        }
        let total: i64 = codes.values().map(|v| v.1).sum();
        let ok: i64 = codes.values().filter(|v| v.0 == 200.0).map(|v| v.1).sum();
        let mut sc = Map::new();
        for (k, (_, c)) in &codes {
            sc.insert(k.clone(), (*c).into());
        }
        obj([
            ("content_types", cts.most_common_obj(Some(10))),
            ("status_codes", Value::Object(sc)),
            (
                "success_rate",
                if total > 0 {
                    Value::from(ok as f64 / total as f64 * 100.0)
                } else {
                    0.into()
                },
            ),
        ])
    }
}

pub fn execute(data: &[Value]) -> Result<Value> {
    StatisticalAnalyzer::new().analyze(data)
}

pub fn format_summary(results: &Value) -> String {
    let s = &results["summary_stats"];
    let g = |k: &str| s[k].as_f64().unwrap_or(0.0);
    let mut out = String::from("Statistical analysis summary\n");
    out += &format!(
        "Total URLs: {}\n",
        crate::util::commas(s["total_urls"].as_i64().unwrap_or(0))
    );
    out += &format!(
        "Depth: {:.0} - {:.0} (avg: {:.2})\n",
        g("depth_min"),
        g("depth_max"),
        g("depth_mean")
    );
    out += &format!("Avg Links per Page: {:.2}\n", g("outbound_links_mean"));
    let h = &results["url_health"];
    out += &format!(
        "URL Health Score: {:.1}/100 (Grade: {})\n",
        h["overall_health"].as_f64().unwrap_or(0.0),
        h["health_grade"].as_str().unwrap_or("")
    );
    if let Some(c) = results["correlations"]
        .as_object()
        .filter(|c| !c.is_empty())
    {
        out += "Key correlations:\n";
        for (name, corr) in c {
            if corr["significant"].as_bool().unwrap_or(false) {
                out += &format!(
                    "{}: {}\n",
                    name,
                    corr["interpretation"].as_str().unwrap_or("")
                );
            }
        }
    }
    out
}
