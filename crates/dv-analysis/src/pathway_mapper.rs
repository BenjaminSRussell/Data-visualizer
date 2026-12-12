//! Port of `analysis/mappers/pathway_mapper.py`.

use crate::general_metrics::{analyze_depth_flow, get_max_depth};
use crate::url_utilities::{get_base_url, is_same_domain, parse_url_components, resolve_link};
use crate::util::{get_int, get_links, get_str, obj};
use anyhow::Result;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value};
use std::collections::VecDeque;

#[derive(Default)]
pub struct PathwayMapper {
    url_to_data: IndexMap<String, Value>,
    parent_child_map: IndexMap<String, Vec<String>>,
    child_parent_map: IndexMap<String, String>,
    url_graph: IndexMap<String, IndexSet<String>>,
}

fn pct(n: usize, total: usize) -> Value {
    if total > 0 {
        Value::from(n as f64 / total as f64 * 100.0)
    } else {
        Value::from(0)
    }
}

impl PathwayMapper {
    pub fn new() -> Self {
        Self::default()
    }

    fn depth(&self, url: &str) -> i64 {
        get_int(&self.url_to_data[url], "depth").unwrap_or(0)
    }
    fn outbound(&self, url: &str) -> usize {
        self.url_graph.get(url).map_or(0, IndexSet::len)
    }
    fn inbound(&self, url: &str) -> usize {
        self.url_graph.values().filter(|s| s.contains(url)).count()
    }
    fn children(&self, url: &str) -> usize {
        self.parent_child_map.get(url).map_or(0, Vec::len)
    }

    pub fn analyze(&mut self, data: &[Value]) -> Result<Value> {
        self.build_graph(data)?;
        Ok(obj([
            ("architecture", self.analyze_architecture()?),
            ("entry_points", self.find_entry_points()),
            ("navigation_hubs", self.find_navigation_hubs()),
            ("dead_ends", self.find_dead_ends()),
            ("pathways", self.extract_common_pathways()),
            ("depth_flow", self.analyze_depth_flow()?),
            ("connectivity", self.analyze_connectivity()),
            ("breadcrumb_analysis", self.analyze_breadcrumbs()),
            ("page_importance", self.calculate_page_importance()),
        ]))
    }

    fn build_graph(&mut self, data: &[Value]) -> Result<()> {
        for item in data {
            let url = get_str(item, "url");
            self.url_to_data.insert(url.to_string(), item.clone());
            let parent = get_str(item, "parent_url");
            if !parent.is_empty() && parent != url {
                self.parent_child_map
                    .entry(parent.to_string())
                    .or_default()
                    .push(url.to_string());
                self.child_parent_map
                    .insert(url.to_string(), parent.to_string());
            }
            let base = get_base_url(url)?;
            for link in get_links(item) {
                if let Some(r) = resolve_link(link, url, Some(&base))? {
                    if is_same_domain(url, &r) {
                        self.url_graph.entry(url.to_string()).or_default().insert(r);
                    }
                }
            }
        }
        Ok(())
    }

    fn analyze_architecture(&self) -> Result<Value> {
        let list: Vec<Value> = self.url_to_data.values().cloned().collect();
        let max_depth = get_max_depth(&list)?;
        let rels: usize = self.parent_child_map.values().map(Vec::len).sum();
        let avg = if self.parent_child_map.is_empty() {
            0.0
        } else {
            rels as f64 / self.parent_child_map.len() as f64
        };
        let orphans = self
            .url_to_data
            .keys()
            .filter(|u| {
                !self.child_parent_map.contains_key(*u) && !self.parent_child_map.contains_key(*u)
            })
            .count();
        let kind = if max_depth <= 3 && avg > 10.0 {
            "flat"
        } else if max_depth > 5 && avg < 5.0 {
            "deep"
        } else if avg > 7.0 {
            "wide"
        } else {
            "balanced"
        };
        Ok(obj([
            ("total_pages", self.url_to_data.len().into()),
            ("total_relationships", rels.into()),
            ("max_depth", max_depth.into()),
            (
                "avg_children_per_parent",
                if self.parent_child_map.is_empty() {
                    Value::from(0)
                } else {
                    Value::from(avg)
                },
            ),
            ("orphan_pages", orphans.into()),
            ("architecture_type", kind.into()),
        ]))
    }

    fn find_entry_points(&self) -> Value {
        let mut eps: Vec<(String, i64, usize, usize)> = Vec::new();
        for url in self.url_to_data.keys() {
            let d = self.depth(url);
            if d <= 2 {
                eps.push((url.clone(), d, self.children(url), self.outbound(url)));
            }
        }
        eps.sort_by_key(|a| std::cmp::Reverse(a.2 + a.3));
        let count = eps.len();
        let top: Vec<Value> = eps
            .into_iter()
            .take(20)
            .map(|(u, d, c, l)| {
                obj([
                    ("url", u.into()),
                    ("depth", d.into()),
                    ("children_count", c.into()),
                    ("links_count", l.into()),
                ])
            })
            .collect();
        obj([("count", count.into()), ("top_entry_points", top.into())])
    }

    fn find_navigation_hubs(&self) -> Value {
        let mut hubs: Vec<(String, usize, usize, i64)> = Vec::new();
        for url in self.url_to_data.keys() {
            let (o, i) = (self.outbound(url), self.inbound(url));
            if o > 20 || i > 10 {
                hubs.push((url.clone(), o, i, self.depth(url)));
            }
        }
        hubs.sort_by_key(|a| std::cmp::Reverse(a.1 + a.2));
        let count = hubs.len();
        let top: Vec<Value> = hubs
            .into_iter()
            .take(20)
            .map(|(u, o, i, d)| {
                obj([
                    ("url", u.into()),
                    ("outbound_links", o.into()),
                    ("inbound_links", i.into()),
                    ("total_connectivity", (o + i).into()),
                    ("depth", d.into()),
                ])
            })
            .collect();
        obj([("count", count.into()), ("top_hubs", top.into())])
    }

    fn find_dead_ends(&self) -> Value {
        let mut de: Vec<Value> = Vec::new();
        for url in self.url_to_data.keys() {
            if self.outbound(url) == 0 {
                de.push(obj([
                    ("url", url.clone().into()),
                    ("depth", self.depth(url).into()),
                    ("has_parent", self.child_parent_map.contains_key(url).into()),
                ]));
            }
        }
        obj([
            ("count", de.len().into()),
            ("percentage", pct(de.len(), self.url_to_data.len())),
            (
                "examples",
                de.into_iter().take(20).collect::<Vec<_>>().into(),
            ),
        ])
    }

    fn trace_pathway(&self, url: &str) -> Vec<String> {
        let max_depth = 10;
        let mut pathway = vec![url.to_string()];
        let mut current = url.to_string();
        let mut depth = 0;
        while self.child_parent_map.contains_key(&current) && depth < max_depth {
            let parent = self.child_parent_map[&current].clone();
            if pathway.contains(&parent) {
                break;
            }
            pathway.insert(0, parent.clone());
            current = parent;
            depth += 1;
        }
        pathway
    }

    fn simplify_urls(urls: &[String]) -> Vec<String> {
        urls.iter()
            .map(|u| {
                let c = parse_url_components(u);
                let path = c.path.trim_matches('/');
                if path.is_empty() {
                    "root".to_string()
                } else {
                    let segs: Vec<&str> = path.split('/').collect();
                    if segs.len() >= 2 {
                        segs[segs.len() - 2..].join("/")
                    } else {
                        segs[segs.len() - 1].to_string()
                    }
                }
            })
            .collect()
    }

    fn extract_common_pathways(&self) -> Value {
        let mut pathways: IndexMap<String, i64> = IndexMap::new();
        for url in self.url_to_data.keys() {
            let p = self.trace_pathway(url);
            if !p.is_empty() {
                *pathways
                    .entry(Self::simplify_urls(&p).join(" -> "))
                    .or_insert(0) += 1;
            }
        }
        let total = pathways.len();
        let mut sorted: Vec<(String, i64)> = pathways.into_iter().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
        obj([
            ("total_unique_pathways", total.into()),
            (
                "top_pathways",
                sorted
                    .into_iter()
                    .take(30)
                    .map(|(p, c)| obj([("pathway", p.into()), ("frequency", c.into())]))
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ])
    }

    fn analyze_depth_flow(&self) -> Result<Value> {
        let list: Vec<Value> = self.url_to_data.values().cloned().collect();
        let mut flow = analyze_depth_flow(&list)?;
        let mut link_counts: IndexMap<i64, Vec<usize>> = IndexMap::new();
        for url in self.url_to_data.keys() {
            link_counts
                .entry(self.depth(url))
                .or_default()
                .push(self.outbound(url));
        }
        // Python first adds avg_links/total_links = 0 for every depth present in the flow...
        for url in self.url_to_data.keys() {
            if let Some(Value::Object(m)) = flow.get_mut(&self.depth(url).to_string()) {
                if !m.contains_key("avg_links") {
                    m.insert("avg_links".into(), 0.into());
                    m.insert("total_links".into(), 0.into());
                }
            }
        }
        // ...then overwrites avg_links with the real average.
        for (d, links) in link_counts {
            if let Some(Value::Object(m)) = flow.get_mut(&d.to_string()) {
                let avg = links.iter().sum::<usize>() as f64 / links.len() as f64;
                m.insert("avg_links".into(), avg.into());
            }
        }
        Ok(Value::Object(flow))
    }

    fn bfs_component(&self, start: &str, visited: &mut IndexSet<String>) -> usize {
        let mut size = 0;
        let mut queue: VecDeque<String> = VecDeque::new();
        queue.push_back(start.to_string());
        visited.insert(start.to_string());
        while let Some(url) = queue.pop_front() {
            size += 1;
            if let Some(children) = self.parent_child_map.get(&url) {
                for c in children {
                    if visited.insert(c.clone()) {
                        queue.push_back(c.clone());
                    }
                }
            }
            if let Some(parent) = self.child_parent_map.get(&url) {
                if visited.insert(parent.clone()) {
                    queue.push_back(parent.clone());
                }
            }
            if let Some(linked) = self.url_graph.get(&url) {
                for l in linked {
                    if !visited.contains(l) && self.url_to_data.contains_key(l) {
                        visited.insert(l.clone());
                        queue.push_back(l.clone());
                    }
                }
            }
        }
        size
    }

    fn analyze_connectivity(&self) -> Value {
        let total = self.url_to_data.len();
        let mut visited: IndexSet<String> = IndexSet::new();
        let mut comps: Vec<usize> = Vec::new();
        for start in self.url_to_data.keys() {
            if !visited.contains(start) {
                comps.push(self.bfs_component(start, &mut visited));
            }
        }
        let largest = comps.iter().max().copied().unwrap_or(0);
        obj([
            ("total_components", comps.len().into()),
            ("largest_component_size", largest.into()),
            (
                "largest_component_percentage",
                if total > 0 {
                    Value::from(largest as f64 / total as f64 * 100.0)
                } else {
                    0.into()
                },
            ),
            ("is_fully_connected", (comps.len() == 1).into()),
            (
                "isolated_pages",
                comps.iter().filter(|c| **c == 1).count().into(),
            ),
        ])
    }

    fn analyze_breadcrumbs(&self) -> Value {
        let (mut clear, mut unclear, mut total_len) = (0usize, 0usize, 0usize);
        for url in self.url_to_data.keys() {
            let p = self.trace_pathway(url);
            total_len += p.len();
            if p.len() as i64 - 1 == self.depth(url) {
                clear += 1;
            } else {
                unclear += 1;
            }
        }
        let n = self.url_to_data.len();
        let mut m = Map::new();
        m.insert("clear_hierarchy".into(), clear.into());
        m.insert("unclear_hierarchy".into(), unclear.into());
        m.insert(
            "avg_breadcrumb_length".into(),
            if n > 0 {
                Value::from(total_len as f64 / n as f64)
            } else {
                0.into()
            },
        );
        m.insert(
            "hierarchy_clarity_percentage".into(),
            if n > 0 {
                Value::from(clear as f64 / n as f64 * 100.0)
            } else {
                0.into()
            },
        );
        Value::Object(m)
    }

    fn calculate_page_importance(&self) -> Value {
        let mut scores: Vec<(String, i64, i64, usize, usize, usize)> = Vec::new();
        for url in self.url_to_data.keys() {
            let depth = self.depth(url);
            let (out, inb, ch) = (self.outbound(url), self.inbound(url), self.children(url));
            let score = (10 - depth).max(0) * 10
                + out.min(50) as i64 * 2
                + inb.min(20) as i64 * 5
                + ch.min(30) as i64 * 3;
            scores.push((url.clone(), score, depth, inb, out, ch));
        }
        scores.sort_by_key(|a| std::cmp::Reverse(a.1));
        let top: Vec<Value> = scores
            .into_iter()
            .take(30)
            .map(|(u, s, d, i, o, c)| {
                obj([
                    ("url", u.into()),
                    ("importance_score", s.into()),
                    ("depth", d.into()),
                    ("inbound_links", i.into()),
                    ("outbound_links", o.into()),
                    ("children_count", c.into()),
                ])
            })
            .collect();
        obj([("top_important_pages", top.into())])
    }
}

pub fn execute(data: &[Value]) -> Result<Value> {
    PathwayMapper::new().analyze(data)
}

pub fn format_summary(results: &Value) -> String {
    let a = &results["architecture"];
    let mut s = String::from("Pathway mapping summary\nSite architecture:\n");
    s += &format!(
        "Total pages: {}\n",
        crate::util::commas(a["total_pages"].as_i64().unwrap_or(0))
    );
    s += &format!(
        "Architecture type: {}\n",
        a["architecture_type"].as_str().unwrap_or("").to_uppercase()
    );
    s += &format!("Max depth: {}\n", a["max_depth"]);
    s += &format!(
        "Average children per parent: {:.2}\n",
        a["avg_children_per_parent"].as_f64().unwrap_or(0.0)
    );
    s += &format!("Orphan pages: {}\n", a["orphan_pages"]);
    let e = &results["entry_points"];
    s += &format!("Entry points: {}\n", e["count"]);
    if let Some(t) = e["top_entry_points"].as_array().and_then(|x| x.first()) {
        s += &format!("Top entry point: {}\n", t["url"].as_str().unwrap_or(""));
    }
    let h = &results["navigation_hubs"];
    s += &format!("Navigation hubs: {}\n", h["count"]);
    if let Some(t) = h["top_hubs"].as_array().and_then(|x| x.first()) {
        s += &format!(
            "Top hub: {} ({} connections)\n",
            t["url"].as_str().unwrap_or(""),
            t["total_connectivity"]
        );
    }
    let d = &results["dead_ends"];
    s += &format!(
        "Dead ends: {} ({:.1}%)\n",
        d["count"],
        d["percentage"].as_f64().unwrap_or(0.0)
    );
    let c = &results["connectivity"];
    s += &format!(
        "Connectivity:\nComponents: {}\nLargest component: {:.1}%\nIsolated pages: {}\n",
        c["total_components"],
        c["largest_component_percentage"].as_f64().unwrap_or(0.0),
        c["isolated_pages"]
    );
    s
}
