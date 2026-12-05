//! Port of `analysis/pattern_recognition.py` (rule/regex based; no ML).

use crate::pyurl::urlparse;
use crate::util::{commas, obj, py_isdigit, Counter};
use anyhow::{anyhow, Result};
use indexmap::IndexMap;
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub struct PatternRecognizer {
    date_year: Regex,
    date_month: Regex,
    numeric_id: Regex,
    uuid: Regex,
    file_extension: Regex,
    prefix_pattern: Regex,
}

impl Default for PatternRecognizer {
    fn default() -> Self {
        Self::new()
    }
}

fn item_path(item: &Value) -> Result<String> {
    let url = item
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("KeyError: 'url'"))?;
    Ok(urlparse(url)?.path)
}

fn int_map<K: std::fmt::Display + std::hash::Hash + Eq + Clone>(c: &Counter<K>) -> Value {
    let mut m = Map::new();
    for (k, v) in c.iter() {
        m.insert(k.to_string(), (*v).into());
    }
    Value::Object(m)
}

impl PatternRecognizer {
    pub fn new() -> Self {
        Self {
            date_year: Regex::new(r"/(\d{4})(?:/|$)").unwrap(),
            date_month: Regex::new(r"/(\d{2})(?:/|$)").unwrap(),
            numeric_id: Regex::new(r"/(\d+)(?:/|\.|\?|$)").unwrap(),
            uuid: Regex::new(r"/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})")
                .unwrap(),
            file_extension: RegexBuilder::new(r"\.([a-z0-9]+)$")
                .case_insensitive(true)
                .build()
                .unwrap(),
            prefix_pattern: Regex::new(r"/([a-z]{2,3})-").unwrap(),
        }
    }

    pub fn analyze_patterns(&self, url_data: &[Value]) -> Result<Value> {
        println!(
            "\nAnalyzing patterns in {} URLs...",
            commas(url_data.len() as i64)
        );
        let r = obj([
            ("temporal_patterns", self.find_temporal_patterns(url_data)?),
            ("id_patterns", self.find_id_patterns(url_data)?),
            (
                "structure_patterns",
                self.find_structure_patterns(url_data)?,
            ),
            (
                "naming_conventions",
                self.find_naming_conventions(url_data)?,
            ),
            ("file_patterns", self.find_file_patterns(url_data)?),
        ]);
        println!("Pattern analysis done");
        Ok(r)
    }

    fn groups<'a>(re: &Regex, s: &'a str) -> Vec<&'a str> {
        re.captures_iter(s)
            .filter_map(|c| c.get(1))
            .map(|m| m.as_str())
            .collect()
    }

    fn find_temporal_patterns(&self, data: &[Value]) -> Result<Value> {
        let mut years: Vec<i64> = vec![];
        let mut months: Vec<i64> = vec![];
        let mut combos = 0usize;
        for item in data {
            let path = item_path(item)?;
            let ym = Self::groups(&self.date_year, &path);
            for y in &ym {
                let y: i64 = y.parse()?;
                if (2000..=2030).contains(&y) {
                    years.push(y);
                }
            }
            let mm = Self::groups(&self.date_month, &path);
            for m in &mm {
                let m: i64 = m.parse()?;
                if (1..=12).contains(&m) {
                    months.push(m);
                }
            }
            if !ym.is_empty() && !mm.is_empty() {
                combos += 1;
            }
        }
        let mut yc: Counter<i64> = Counter::new();
        years.iter().for_each(|y| yc.add(*y));
        let mut mc: Counter<i64> = Counter::new();
        months.iter().for_each(|m| mc.add(*m));
        let mut top = Map::new();
        if !months.is_empty() {
            for (k, v) in mc.most_common(Some(5)) {
                top.insert(k.to_string(), v.into());
            }
        }
        Ok(obj([
            ("has_temporal_patterns", (!years.is_empty()).into()),
            ("years_found", years.len().into()),
            ("unique_years", yc.len().into()),
            ("year_distribution", int_map(&yc)),
            ("month_distribution", int_map(&mc)),
            ("year_month_patterns", combos.into()),
            ("most_common_months", Value::Object(top)),
        ]))
    }

    fn find_id_patterns(&self, data: &[Value]) -> Result<Value> {
        let mut ids: Vec<i64> = vec![];
        let mut uuid_count = 0;
        let mut with_ids = 0;
        for item in data {
            let path = item_path(item)?;
            for s in Self::groups(&self.numeric_id, &path) {
                if s.len() < 10 {
                    ids.push(s.parse()?);
                }
            }
            if self.uuid.is_match(&path) {
                uuid_count += 1;
            }
        }
        for item in data {
            if self.numeric_id.is_match(&item_path(item)?) {
                with_ids += 1;
            }
        }
        let uniq: BTreeSet<i64> = ids.iter().copied().collect();
        let range: Value = if ids.is_empty() {
            vec![Value::Null, Value::Null].into()
        } else {
            vec![
                Value::from(*ids.iter().min().unwrap()),
                Value::from(*ids.iter().max().unwrap()),
            ]
            .into()
        };
        Ok(obj([
            ("urls_with_numeric_ids", with_ids.into()),
            ("total_numeric_ids", ids.len().into()),
            ("unique_numeric_ids", uniq.len().into()),
            ("urls_with_uuids", uuid_count.into()),
            ("id_range", range),
        ]))
    }

    fn find_structure_patterns(&self, data: &[Value]) -> Result<Value> {
        let mut structures: Counter<String> = Counter::new();
        let mut by_depth: IndexMap<usize, Counter<String>> = IndexMap::new();
        for item in data {
            let path = item_path(item)?;
            let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
            let structure: Vec<String> = segs
                .iter()
                .map(|seg| {
                    // `date_year.match(seg)` / `uuid.match(seg)` need a leading "/" and a
                    // segment never has one, so (as in Python) those branches never fire.
                    if py_isdigit(seg) {
                        "<NUM>".to_string()
                    } else if seg.contains('.') {
                        "<FILE>".to_string()
                    } else {
                        seg.to_string()
                    }
                })
                .collect();
            let s = format!("/{}", structure.join("/"));
            structures.add(s.clone());
            by_depth.entry(segs.len()).or_default().add(s);
        }
        let mut var = Map::new();
        for (d, c) in &by_depth {
            var.insert(d.to_string(), c.len().into());
        }
        Ok(obj([
            ("unique_structures", structures.len().into()),
            (
                "most_common_structures",
                structures.most_common_obj(Some(20)),
            ),
            ("depth_structure_variety", Value::Object(var)),
        ]))
    }

    fn find_naming_conventions(&self, data: &[Value]) -> Result<Value> {
        let mut prefixes: Counter<String> = Counter::new();
        // `Counter(["-", "_", "."])` starts every separator at 1.
        let mut sep: IndexMap<&str, i64> = IndexMap::from([("-", 1), ("_", 1), (".", 1)]);
        let (mut kebab, mut snake) = (0, 0);
        for item in data {
            let path = item_path(item)?;
            for p in Self::groups(&self.prefix_pattern, &path) {
                prefixes.add(p.to_string());
            }
            *sep.get_mut("-").unwrap() += path.matches('-').count() as i64;
            *sep.get_mut("_").unwrap() += path.matches('_').count() as i64;
            *sep.get_mut(".").unwrap() += path.matches('.').count() as i64;
            if path.contains('-') {
                kebab += 1;
            }
            if path.contains('_') {
                snake += 1;
            }
        }
        let mut su = Map::new();
        for (k, v) in sep {
            su.insert(k.to_string(), v.into());
        }
        Ok(obj([
            ("common_prefixes", prefixes.most_common_obj(Some(10))),
            ("separator_usage", Value::Object(su)),
            ("kebab_case_urls", kebab.into()),
            ("snake_case_urls", snake.into()),
        ]))
    }

    fn find_file_patterns(&self, data: &[Value]) -> Result<Value> {
        let mut ext: Counter<String> = Counter::new();
        for item in data {
            let path = item_path(item)?;
            if let Some(c) = self.file_extension.captures(&path) {
                ext.add(c[1].to_lowercase());
            }
        }
        Ok(obj([
            ("urls_with_extensions", ext.total().into()),
            ("unique_extensions", ext.len().into()),
            ("extension_distribution", ext.most_common_obj(Some(20))),
        ]))
    }

    pub fn find_url_template(&self, urls: &[String]) -> Result<String> {
        if urls.is_empty() {
            return Ok(String::new());
        }
        let parsed: Vec<_> = urls.iter().map(|u| urlparse(u)).collect::<Result<_, _>>()?;
        let domains: BTreeSet<&String> = parsed.iter().map(|p| &p.netloc).collect();
        let common_domain = if domains.len() == 1 {
            (*domains.iter().next().unwrap()).clone()
        } else {
            "<DOMAIN>".to_string()
        };
        let paths: Vec<Vec<&str>> = parsed
            .iter()
            .map(|p| p.path.split('/').filter(|s| !s.is_empty()).collect())
            .collect();
        let max_depth = paths.iter().map(Vec::len).min().unwrap_or(0);
        let mut common: Vec<String> = vec![];
        for i in 0..max_depth {
            let segs: Vec<&str> = paths.iter().map(|p| p[i]).collect();
            let uniq: BTreeSet<&&str> = segs.iter().collect();
            if uniq.len() == 1 {
                common.push(segs[0].to_string());
            } else if segs.iter().all(|s| py_isdigit(s)) {
                common.push("<NUM>".into());
            } else {
                common.push("<VAR>".into());
            }
        }
        Ok(format!("{}/{}", common_domain, common.join("/")))
    }
}
