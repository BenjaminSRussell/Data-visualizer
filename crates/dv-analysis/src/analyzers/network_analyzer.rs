//! Port of `analysis/analyzers/network_analyzer.py`.

use crate::pyurl::urlparse;
use crate::url_utilities::{get_base_url, is_internal_link, parse_url_components, resolve_link};
use crate::util::{get_int, get_links, get_str, obj, sort_desc_by, Counter};
use anyhow::Result;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value};

#[derive(Default)]
pub struct NetworkAnalyzer {
    pub graph: IndexMap<String, IndexSet<String>>,
    pub reverse_graph: IndexMap<String, IndexSet<String>>,
    pub url_data: IndexMap<String, Value>,
}

impl NetworkAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn out_degree(&self, url: &str) -> usize {
        self.graph.get(url).map_or(0, IndexSet::len)
    }
    pub fn in_degree(&self, url: &str) -> usize {
        self.reverse_graph.get(url).map_or(0, IndexSet::len)
    }

    pub fn analyze(&mut self, data: &[Value]) -> Result<Value> {
        self.build_network(data)?;
        Ok(obj([
            ("network_metrics", self.compute_network_metrics()),
            ("centrality", self.compute_centrality()),
            ("clustering", self.analyze_clusters()),
            ("link_patterns", self.analyze_link_patterns()?),
            ("domain_analysis", self.analyze_domains()?),
            ("authority_hub_analysis", self.compute_authority_hubs()),
            ("community_detection", self.detect_communities()),
            ("bottlenecks", self.find_bottlenecks()),
        ]))
    }

    pub fn build_network(&mut self, data: &[Value]) -> Result<()> {
        for item in data {
            let url = get_str(item, "url");
            if url.is_empty() {
                continue;
            }
            self.url_data.insert(url.to_string(), item.clone());
            let base = get_base_url(url)?;
            for link in get_links(item) {
                if let Some(target) = resolve_link(link, url, Some(&base))? {
                    if is_internal_link(url, &target) {
                        self.graph
                            .entry(url.to_string())
                            .or_default()
                            .insert(target.clone());
                        self.reverse_graph
                            .entry(target)
                            .or_default()
                            .insert(url.to_string());
                    }
                }
            }
        }
        Ok(())
    }

    fn depth_of(&self, url: &str) -> i64 {
        get_int(&self.url_data[url], "depth").unwrap_or(0)
    }

    fn compute_network_metrics(&self) -> Value {
        let n = self.url_data.len();
        let edges: usize = self.graph.values().map(IndexSet::len).sum();
        let possible = n * n.saturating_sub(1);
        let density = if possible > 0 {
            edges as f64 / possible as f64
        } else {
            0.0
        };
        let ins: Vec<usize> = self.url_data.keys().map(|u| self.in_degree(u)).collect();
        let outs: Vec<usize> = self.url_data.keys().map(|u| self.out_degree(u)).collect();
        let (si, so): (usize, usize) = (ins.iter().sum(), outs.iter().sum());
        let nf = n as f64;
        obj([
            ("nodes", n.into()),
            ("edges", edges.into()),
            ("density", density.into()),
            (
                "average_degree",
                if n > 0 {
                    Value::from((si + so) as f64 / (2.0 * nf))
                } else {
                    0.into()
                },
            ),
            (
                "average_in_degree",
                if n > 0 {
                    Value::from(si as f64 / nf)
                } else {
                    0.into()
                },
            ),
            (
                "average_out_degree",
                if n > 0 {
                    Value::from(so as f64 / nf)
                } else {
                    0.into()
                },
            ),
            (
                "max_in_degree",
                ins.iter().max().copied().unwrap_or(0).into(),
            ),
            (
                "max_out_degree",
                outs.iter().max().copied().unwrap_or(0).into(),
            ),
            ("reciprocity", self.calculate_reciprocity().into()),
        ])
    }

    fn calculate_reciprocity(&self) -> f64 {
        let (mut recip, mut total) = (0usize, 0usize);
        for (url, targets) in &self.graph {
            for t in targets {
                total += 1;
                if self.graph.get(t).is_some_and(|s| s.contains(url)) {
                    recip += 1;
                }
            }
        }
        if total > 0 {
            recip as f64 / total as f64
        } else {
            0.0
        }
    }

    fn compute_centrality(&self) -> Value {
        let top = |mut v: Vec<(String, f64)>, label: &str, as_int: bool| -> Value {
            sort_desc_by(&mut v, |x| x.1);
            v.truncate(20);
            v.into_iter()
                .map(|(u, s)| {
                    obj([
                        ("url", u.into()),
                        (
                            label,
                            if as_int {
                                Value::from(s as i64)
                            } else {
                                Value::from(s)
                            },
                        ),
                    ])
                })
                .collect::<Vec<_>>()
                .into()
        };
        let urls: Vec<&String> = self.url_data.keys().collect();
        let deg: Vec<(String, f64)> = urls
            .iter()
            .map(|u| {
                (
                    (*u).clone(),
                    (self.in_degree(u) + self.out_degree(u)) as f64,
                )
            })
            .collect();
        let btw: Vec<(String, f64)> = urls
            .iter()
            .map(|u| {
                (
                    (*u).clone(),
                    1.0 / (1.0 + (self.depth_of(u) - 3).abs() as f64),
                )
            })
            .collect();
        let ind: Vec<(String, f64)> = urls
            .iter()
            .map(|u| ((*u).clone(), self.in_degree(u) as f64))
            .collect();
        let outd: Vec<(String, f64)> = urls
            .iter()
            .map(|u| ((*u).clone(), self.out_degree(u) as f64))
            .collect();
        obj([
            ("top_by_degree", top(deg, "degree", true)),
            ("top_by_in_degree", top(ind, "in_degree", true)),
            ("top_by_out_degree", top(outd, "out_degree", true)),
            ("top_by_betweenness", top(btw, "betweenness", false)),
        ])
    }

    fn analyze_clusters(&self) -> Value {
        let mut coefs: Vec<(String, f64)> = Vec::new();
        for url in self.url_data.keys() {
            let empty = IndexSet::new();
            let nb = self.graph.get(url).unwrap_or(&empty);
            let k = nb.len();
            if k < 2 {
                coefs.push((url.clone(), 0.0));
                continue;
            }
            let mut between = 0usize;
            for n1 in nb {
                for n2 in nb {
                    if n1 != n2 && self.graph.get(n1).is_some_and(|s| s.contains(n2)) {
                        between += 1;
                    }
                }
            }
            coefs.push((url.clone(), between as f64 / (k * (k - 1)) as f64));
        }
        let global = if coefs.is_empty() {
            0.0
        } else {
            coefs.iter().map(|c| c.1).sum::<f64>() / coefs.len() as f64
        };
        sort_desc_by(&mut coefs, |x| x.1);
        let highly: Vec<Value> = coefs
            .into_iter()
            .take(20)
            .filter(|(_, c)| *c > 0.0)
            .map(|(u, c)| obj([("url", u.into()), ("clustering_coefficient", c.into())]))
            .collect();
        obj([
            ("global_clustering_coefficient", global.into()),
            ("highly_clustered_pages", highly.into()),
        ])
    }

    fn analyze_link_patterns(&self) -> Result<Value> {
        let (mut self_links, mut sibling, mut external, mut fragment) = (0i64, 0i64, 0i64, 0i64);
        let mut cross: IndexMap<i64, i64> = IndexMap::new();
        for (url, item) in &self.url_data {
            let sd = get_int(item, "depth").unwrap_or(0);
            for link in get_links(item) {
                if link == url || link.starts_with('#') {
                    self_links += 1;
                    if link.starts_with('#') {
                        fragment += 1;
                    }
                    continue;
                }
                let base = get_base_url(url)?;
                let Some(target) = resolve_link(link, url, Some(&base))? else {
                    continue;
                };
                if !is_internal_link(url, &target) {
                    external += 1;
                    continue;
                }
                if let Some(t) = self.url_data.get(&target) {
                    let diff = get_int(t, "depth").unwrap_or(0) - sd;
                    if diff == 0 {
                        sibling += 1;
                    } else {
                        *cross.entry(diff).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut cd = Map::new();
        for (k, v) in cross {
            cd.insert(k.to_string(), v.into());
        }
        Ok(obj([
            ("self_links", self_links.into()),
            ("fragment_links", fragment.into()),
            ("external_links", external.into()),
            ("sibling_links", sibling.into()),
            ("cross_depth_distribution", Value::Object(cd)),
        ]))
    }

    fn analyze_domains(&self) -> Result<Value> {
        let mut counts: Counter<String> = Counter::new();
        for (url, item) in &self.url_data {
            let _source = urlparse(url)?.netloc;
            for link in get_links(item) {
                if link.starts_with("http") {
                    if let Ok(p) = urlparse(link) {
                        counts.add(p.netloc);
                    }
                }
            }
        }
        Ok(obj([
            ("unique_domains_linked", counts.len().into()),
            ("top_linked_domains", counts.most_common_obj(Some(20))),
            (
                "domain_diversity_score",
                if self.url_data.is_empty() {
                    Value::from(0)
                } else {
                    Value::from(counts.len() as f64 / self.url_data.len() as f64)
                },
            ),
        ]))
    }

    fn compute_authority_hubs(&self) -> Value {
        let hub: IndexMap<&String, f64> = self.url_data.keys().map(|u| (u, 1.0)).collect();
        let mut new_auth: IndexMap<&String, f64> = IndexMap::new();
        for u in self.url_data.keys() {
            let score: f64 = self.reverse_graph.get(u).map_or(0.0, |s| {
                s.iter()
                    .map(|src| hub.get(src).copied().unwrap_or(0.0))
                    .sum()
            });
            new_auth.insert(u, score);
        }
        let mut max_auth = new_auth.values().cloned().fold(0.0, f64::max);
        if max_auth == 0.0 {
            max_auth = 1.0;
        }
        let authority: IndexMap<&String, f64> =
            new_auth.iter().map(|(u, s)| (*u, s / max_auth)).collect();
        let mut new_hub: IndexMap<&String, f64> = IndexMap::new();
        for u in self.url_data.keys() {
            let score: f64 = self.graph.get(u).map_or(0.0, |s| {
                s.iter()
                    .map(|t| authority.get(t).copied().unwrap_or(0.0))
                    .sum()
            });
            new_hub.insert(u, score);
        }
        let mut max_hub = new_hub.values().cloned().fold(0.0, f64::max);
        if max_hub == 0.0 {
            max_hub = 1.0;
        }
        let hubs: IndexMap<&String, f64> = new_hub.iter().map(|(u, s)| (*u, s / max_hub)).collect();
        let top = |m: &IndexMap<&String, f64>, label: &str| -> Value {
            let mut v: Vec<(&String, f64)> = m.iter().map(|(u, s)| (*u, *s)).collect();
            sort_desc_by(&mut v, |x| x.1);
            v.into_iter()
                .take(20)
                .map(|(u, s)| obj([("url", u.clone().into()), (label, s.into())]))
                .collect::<Vec<_>>()
                .into()
        };
        obj([
            ("top_authorities", top(&authority, "authority_score")),
            ("top_hubs", top(&hubs, "hub_score")),
        ])
    }

    fn detect_communities(&self) -> Value {
        let mut comms: IndexMap<String, usize> = IndexMap::new();
        for url in self.url_data.keys() {
            let c = parse_url_components(url);
            let key = c
                .path_segments
                .first()
                .cloned()
                .unwrap_or_else(|| "root".to_string());
            *comms.entry(key).or_insert(0) += 1;
        }
        let total = comms.len();
        let mut sorted: Vec<(String, usize)> = comms.into_iter().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
        let n = self.url_data.len();
        let top: Vec<Value> = sorted
            .into_iter()
            .take(20)
            .map(|(name, size)| {
                obj([
                    ("community", name.into()),
                    ("size", size.into()),
                    (
                        "percentage",
                        if n > 0 {
                            Value::from(size as f64 / n as f64 * 100.0)
                        } else {
                            Value::from(0.0)
                        },
                    ),
                ])
            })
            .collect();
        obj([
            ("total_communities", total.into()),
            ("top_communities", top.into()),
        ])
    }

    fn find_bottlenecks(&self) -> Value {
        let mut b: Vec<(String, usize, usize)> = Vec::new();
        for url in self.url_data.keys() {
            let (i, o) = (self.in_degree(url), self.out_degree(url));
            if i == 1 && o > 5 {
                b.push((url.clone(), i, o));
            }
        }
        b.sort_by_key(|a| std::cmp::Reverse(a.2));
        let count = b.len();
        let ex: Vec<Value> = b
            .into_iter()
            .take(20)
            .map(|(u, i, o)| {
                obj([
                    ("url", u.into()),
                    ("in_degree", i.into()),
                    ("out_degree", o.into()),
                ])
            })
            .collect();
        obj([("count", count.into()), ("examples", ex.into())])
    }
}

pub fn execute(data: &[Value]) -> Result<Value> {
    NetworkAnalyzer::new().analyze(data)
}

pub fn format_summary(results: &Value) -> String {
    let mut s = String::from("Network analysis summary\n");
    let m = &results["network_metrics"];
    s += &format!(
        "Nodes: {}\nEdges: {}\n",
        crate::util::commas(m["nodes"].as_i64().unwrap_or(0)),
        crate::util::commas(m["edges"].as_i64().unwrap_or(0))
    );
    s += &format!("Density: {:.6}\n", m["density"].as_f64().unwrap_or(0.0));
    s += &format!(
        "Average Degree: {:.2}\n",
        m["average_degree"].as_f64().unwrap_or(0.0)
    );
    if let Some(top) = results["centrality"]["top_by_degree"]
        .as_array()
        .and_then(|a| a.first())
    {
        let u: String = top["url"].as_str().unwrap_or("").chars().take(60).collect();
        s += &format!("Most central page: {} (degree: {})\n", u, top["degree"]);
    }
    let c = &results["community_detection"];
    s += &format!("Communities: {}\n", c["total_communities"]);
    if let Some(t) = c["top_communities"].as_array().and_then(|a| a.first()) {
        s += &format!(
            "Largest: {} ({:.1}%)\n",
            t["community"].as_str().unwrap_or(""),
            t["percentage"].as_f64().unwrap_or(0.0)
        );
    }
    s
}
