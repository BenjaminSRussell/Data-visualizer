//! Port of `analysis/analyzers/subdomain_analyzer.py`.

use crate::pyurl::{py_lower, urlparse, UrlResult};
use crate::tld;
use crate::util::{get_int, get_links, get_str, obj, Counter};
use anyhow::Result;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value};

#[derive(Default)]
struct DomainData {
    urls: Vec<String>,
    subdomains: IndexSet<String>,
    external_links: Counter<String>,
    internal_links: i64,
    depth_distribution: Counter<i64>,
    path_patterns: Counter<String>,
}

impl DomainData {
    fn avg_depth(&self) -> Option<f64> {
        if self.depth_distribution.is_empty() {
            return None;
        }
        let num: i64 = self.depth_distribution.iter().map(|(d, c)| d * c).sum();
        Some(num as f64 / self.depth_distribution.total() as f64)
    }
    fn external_total(&self) -> i64 {
        self.external_links.total()
    }
}

struct CrossLink {
    source: String,
    target: String,
    source_domain: String,
    target_domain: String,
}

#[derive(Default)]
pub struct SubdomainAnalyzer {
    domains: IndexMap<String, DomainData>,
    subdomain_map: IndexMap<String, Vec<String>>,
    cross_domain_links: Vec<CrossLink>,
    url_data: IndexMap<String, ()>,
}

fn pct_list(v: Vec<Value>) -> Value {
    Value::Array(v)
}

impl SubdomainAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn analyze(&mut self, data: &[Value]) -> Result<Value> {
        self.process_urls(data);
        Ok(obj([
            ("domain_overview", self.get_domain_overview()),
            ("subdomain_analysis", self.analyze_subdomains()),
            ("cross_domain_patterns", self.analyze_cross_domain()),
            ("domain_clustering", self.cluster_by_domain()),
            ("external_dependencies", self.analyze_external_deps()),
            ("tld_analysis", self.analyze_tlds()),
            (
                "domain_authority_estimate",
                self.estimate_domain_authority(),
            ),
            ("subdomain_hierarchy", self.build_subdomain_hierarchy()),
            ("domain_health", self.assess_domain_health()),
        ]))
    }

    fn process_one(&mut self, item: &Value, url: &str) -> UrlResult<()> {
        let parsed = urlparse(url)?;
        let full_domain = py_lower(&parsed.netloc);
        let ex = tld::extract(url);
        let domain = if ex.suffix.is_empty() {
            ex.domain.clone()
        } else {
            format!("{}.{}", ex.domain, ex.suffix)
        };
        let subdomain = if ex.subdomain.is_empty() {
            "root".to_string()
        } else {
            ex.subdomain.clone()
        };
        let dd = self.domains.entry(domain.clone()).or_default();
        dd.urls.push(url.to_string());
        dd.subdomains.insert(subdomain.clone());
        dd.depth_distribution
            .add(get_int(item, "depth").unwrap_or(0));
        let path = parsed.path.trim_matches('/');
        if !path.is_empty() {
            dd.path_patterns
                .add(path.split('/').next().unwrap_or("").to_string());
        }
        self.subdomain_map
            .entry(format!("{subdomain}.{domain}"))
            .or_default()
            .push(url.to_string());
        for link in get_links(item) {
            if link.starts_with("http") {
                let lp = urlparse(link)?;
                let link_domain = py_lower(&lp.netloc);
                let dd = self.domains.get_mut(&domain).unwrap();
                if link_domain == full_domain {
                    dd.internal_links += 1;
                } else {
                    dd.external_links.add(link_domain.clone());
                    self.cross_domain_links.push(CrossLink {
                        source: url.to_string(),
                        target: link.to_string(),
                        source_domain: full_domain.clone(),
                        target_domain: link_domain,
                    });
                }
            }
        }
        Ok(())
    }

    fn process_urls(&mut self, data: &[Value]) {
        for item in data {
            let url = get_str(item, "url");
            if url.is_empty() {
                continue;
            }
            self.url_data.insert(url.to_string(), ());
            // Python swallows any exception per item (partial state is kept).
            let _ = self.process_one(item, url);
        }
    }

    fn get_domain_overview(&self) -> Value {
        let total_urls: usize = self.domains.values().map(|d| d.urls.len()).sum();
        let mut domains = Map::new();
        let mut top: Vec<(String, usize, usize)> = Vec::new();
        for (domain, d) in &self.domains {
            let mut subs: Vec<String> = d.subdomains.iter().cloned().collect();
            subs.sort();
            domains.insert(
                domain.clone(),
                obj([
                    ("url_count", d.urls.len().into()),
                    ("subdomain_count", d.subdomains.len().into()),
                    ("subdomains", subs.into()),
                    ("internal_links", d.internal_links.into()),
                    ("external_links_count", d.external_total().into()),
                    ("unique_external_domains", d.external_links.len().into()),
                    (
                        "avg_depth",
                        d.avg_depth().map_or(Value::from(0), Value::from),
                    ),
                    ("top_paths", d.path_patterns.most_common_obj(Some(10))),
                ]),
            );
            top.push((domain.clone(), d.urls.len(), d.subdomains.len()));
        }
        top.sort_by_key(|a| std::cmp::Reverse(a.1));
        let top_domains: Vec<Value> = top
            .into_iter()
            .take(20)
            .map(|(d, u, s)| {
                obj([
                    ("domain", d.into()),
                    ("url_count", u.into()),
                    ("subdomain_count", s.into()),
                ])
            })
            .collect();
        obj([
            ("total_domains", self.domains.len().into()),
            ("total_subdomains", self.subdomain_map.len().into()),
            ("total_urls", total_urls.into()),
            ("domains", Value::Object(domains)),
            ("top_domains", pct_list(top_domains)),
        ])
    }

    fn analyze_subdomains(&self) -> Value {
        let mut counts: Counter<String> = Counter::new();
        for (k, urls) in &self.subdomain_map {
            counts.add_n(k.clone(), urls.len() as i64);
        }
        let purposes: [(&str, &[&str]); 9] = [
            ("api", &["api", "rest", "graphql", "gateway"]),
            ("content", &["www", "blog", "news", "content", "cms"]),
            ("media", &["cdn", "static", "media", "images", "assets"]),
            ("user", &["user", "account", "profile", "my", "portal"]),
            ("admin", &["admin", "manage", "control", "dashboard"]),
            ("staging", &["staging", "dev", "test", "qa", "beta"]),
            ("mobile", &["m", "mobile", "app"]),
            ("regional", &["us", "eu", "asia", "uk", "ca"]),
            ("service", &["mail", "smtp", "ftp", "auth", "sso"]),
        ];
        let mut classified: IndexMap<String, Vec<String>> = IndexMap::new();
        for full in self.subdomain_map.keys() {
            let sub = py_lower(full.split('.').next().unwrap_or(""));
            let mut done = false;
            for (purpose, kws) in &purposes {
                if kws.contains(&sub.as_str()) || kws.iter().any(|kw| sub.contains(kw)) {
                    classified
                        .entry(purpose.to_string())
                        .or_default()
                        .push(full.clone());
                    done = true;
                    break;
                }
            }
            if !done && sub != "root" {
                classified
                    .entry("other".to_string())
                    .or_default()
                    .push(full.clone());
            }
        }
        let mut multi = 0usize;
        for (full, urls) in &self.subdomain_map {
            if full.matches('.').count() > 1 {
                multi += urls.len();
            }
        }
        let mut pm = Map::new();
        for (k, v) in classified {
            pm.insert(k, v.into());
        }
        obj([
            ("total_unique_subdomains", self.subdomain_map.len().into()),
            ("subdomain_distribution", counts.most_common_obj(Some(20))),
            ("subdomain_purposes", Value::Object(pm)),
            ("multi_subdomain_urls", multi.into()),
        ])
    }

    fn analyze_cross_domain(&self) -> Value {
        let mut unique: IndexSet<&str> = IndexSet::new();
        let mut targets: Counter<String> = Counter::new();
        let mut pairs: Counter<String> = Counter::new();
        let (mut same, mut diff, mut same_org) = (0i64, 0i64, 0i64);
        for l in &self.cross_domain_links {
            unique.insert(&l.target_domain);
            targets.add(l.target_domain.clone());
            pairs.add(format!("{} -> {}", l.source_domain, l.target_domain));
            let s = tld::extract(&l.source);
            let t = tld::extract(&l.target);
            if s.suffix == t.suffix {
                same += 1;
            } else {
                diff += 1;
                if s.domain == t.domain {
                    same_org += 1;
                }
            }
        }
        obj([
            (
                "total_cross_domain_links",
                self.cross_domain_links.len().into(),
            ),
            ("unique_external_domains", unique.len().into()),
            ("top_external_targets", targets.most_common_obj(Some(20))),
            ("domain_pairs", pairs.to_obj()),
            (
                "link_types",
                obj([
                    ("same_tld", same.into()),
                    ("different_tld", diff.into()),
                    ("same_org_different_tld", same_org.into()),
                ]),
            ),
            ("top_domain_pairs", pairs.most_common_obj(Some(10))),
        ])
    }

    fn cluster_by_domain(&self) -> Value {
        let mut by_size: IndexMap<&str, Vec<Value>> = IndexMap::new();
        let mut by_cx: IndexMap<&str, Vec<Value>> = IndexMap::new();
        let mut by_ratio: IndexMap<&str, Vec<Value>> = IndexMap::new();
        for (domain, d) in &self.domains {
            let n = d.urls.len();
            let c = if n < 10 {
                "tiny"
            } else if n < 100 {
                "small"
            } else if n < 1000 {
                "medium"
            } else {
                "large"
            };
            by_size.entry(c).or_default().push(obj([
                ("domain", domain.clone().into()),
                ("url_count", n.into()),
            ]));
        }
        for (domain, d) in &self.domains {
            let n = d.subdomains.len();
            let c = if n == 1 {
                "simple"
            } else if n < 5 {
                "moderate"
            } else {
                "complex"
            };
            by_cx.entry(c).or_default().push(obj([
                ("domain", domain.clone().into()),
                ("subdomain_count", n.into()),
            ]));
        }
        for (domain, d) in &self.domains {
            let total = d.internal_links + d.external_total();
            let ratio = if total > 0 {
                d.external_total() as f64 / total as f64
            } else {
                0.0
            };
            let c = if ratio < 0.2 {
                "mostly_internal"
            } else if ratio < 0.5 {
                "balanced"
            } else {
                "mostly_external"
            };
            by_ratio.entry(c).or_default().push(obj([
                ("domain", domain.clone().into()),
                ("external_ratio", ratio.into()),
            ]));
        }
        let conv = |m: IndexMap<&str, Vec<Value>>| {
            let mut o = Map::new();
            for (k, v) in m {
                o.insert(k.to_string(), v.into());
            }
            Value::Object(o)
        };
        obj([
            ("by_size", conv(by_size)),
            ("by_complexity", conv(by_cx)),
            ("by_external_ratio", conv(by_ratio)),
        ])
    }

    fn analyze_external_deps(&self) -> Value {
        let patterns: [(&str, &[&str]); 9] = [
            ("cdn", &["cloudflare", "akamai", "fastly", "cloudfront"]),
            (
                "analytics",
                &["google-analytics", "ga", "analytics", "mixpanel"],
            ),
            (
                "social",
                &["facebook", "twitter", "linkedin", "instagram", "youtube"],
            ),
            (
                "ads",
                &["doubleclick", "adsense", "adwords", "googlesyndication"],
            ),
            ("auth", &["okta", "auth0", "azure", "sso"]),
            ("payments", &["stripe", "paypal", "square"]),
            ("maps", &["maps.google", "mapbox"]),
            ("fonts", &["fonts.google", "typekit"]),
            ("video", &["youtube", "vimeo", "wistia"]),
        ];
        let mut by_cat: IndexMap<String, Vec<Value>> = IndexMap::new();
        let mut third: Counter<String> = Counter::new();
        for d in self.domains.values() {
            for (ext, count) in d.external_links.iter() {
                let lower = py_lower(ext);
                let mut cat = "other";
                for (c, pats) in &patterns {
                    if pats.iter().any(|p| lower.contains(p)) {
                        cat = c;
                        break;
                    }
                }
                by_cat.entry(cat.to_string()).or_default().push(obj([
                    ("domain", ext.clone().into()),
                    ("link_count", (*count).into()),
                ]));
                third.add_n(ext.clone(), *count);
            }
        }
        let critical: Vec<Value> = third
            .most_common(Some(10))
            .into_iter()
            .map(|(d, c)| {
                obj([
                    ("domain", d.into()),
                    ("total_links", c.into()),
                    (
                        "criticality",
                        (if c > 100 {
                            "high"
                        } else if c > 20 {
                            "medium"
                        } else {
                            "low"
                        })
                        .into(),
                    ),
                ])
            })
            .collect();
        let mut bc = Map::new();
        for (k, v) in by_cat {
            bc.insert(k, v.into());
        }
        obj([
            ("by_category", Value::Object(bc)),
            ("critical_dependencies", critical.into()),
            ("third_party_services", third.to_obj()),
        ])
    }

    fn analyze_tlds(&self) -> Value {
        let mut tlds: Counter<String> = Counter::new();
        let mut doms: Counter<String> = Counter::new();
        for url in self.url_data.keys() {
            let e = tld::extract(url);
            if !e.suffix.is_empty() {
                tlds.add(e.suffix);
            }
            if !e.domain.is_empty() {
                doms.add(e.domain);
            }
        }
        let top: Vec<(String, i64)> = tlds.most_common(Some(20));
        let mut insights = Map::new();
        for (t, _) in &top {
            let cat = if ["com", "net", "org"].contains(&t.as_str()) {
                "generic"
            } else if t.chars().count() == 2 {
                "country_code"
            } else if ["edu", "gov", "mil"].contains(&t.as_str()) {
                "sponsored"
            } else {
                "new_gtld"
            };
            insights.insert(t.clone(), cat.into());
        }
        let mut dist = Map::new();
        for (t, c) in &top {
            dist.insert(t.clone(), (*c).into());
        }
        obj([
            ("tld_distribution", Value::Object(dist)),
            ("domain_distribution", doms.most_common_obj(Some(20))),
            ("tld_insights", Value::Object(insights)),
        ])
    }

    fn estimate_domain_authority(&self) -> Value {
        let mut out = Map::new();
        for (domain, d) in &self.domains {
            let url_count = d.urls.len();
            let mut score = (url_count as f64 / 10.0).min(50.0);
            if url_count > 0 {
                score += (d.internal_links as f64 / url_count as f64 * 10.0).min(30.0);
            }
            score += ((d.subdomains.len() * 2) as f64).min(10.0);
            if let Some(avg) = d.avg_depth() {
                if (2.0..=4.0).contains(&avg) {
                    score += 10.0;
                }
            }
            out.insert(
                domain.clone(),
                obj([
                    ("estimated_authority", score.min(100.0).into()),
                    ("url_count", url_count.into()),
                    ("internal_links", d.internal_links.into()),
                    ("subdomains", d.subdomains.len().into()),
                ]),
            );
        }
        Value::Object(out)
    }

    fn build_subdomain_hierarchy(&self) -> Value {
        let mut h: IndexMap<String, IndexMap<String, Vec<String>>> = IndexMap::new();
        for (full, urls) in &self.subdomain_map {
            let parts: Vec<&str> = full.split('.').collect();
            if parts.len() >= 2 {
                let domain = parts[parts.len() - 2..].join(".");
                let sub = if parts.len() > 2 {
                    parts[..parts.len() - 2].join(".")
                } else {
                    "root".to_string()
                };
                h.entry(domain)
                    .or_default()
                    .entry(sub)
                    .or_default()
                    .extend(urls.iter().cloned());
            }
        }
        let mut out = Map::new();
        for (d, subs) in h {
            let mut m = Map::new();
            for (s, u) in subs {
                m.insert(s, u.into());
            }
            out.insert(d, Value::Object(m));
        }
        Value::Object(out)
    }

    fn assess_domain_health(&self) -> Value {
        let mut out = Map::new();
        for (domain, d) in &self.domains {
            let mut score: i64 = 100;
            let total = d.internal_links + d.external_total();
            let mut ratio = 0.0;
            if total > 0 {
                ratio = d.external_total() as f64 / total as f64;
                if ratio > 0.7 {
                    score -= 20;
                }
            }
            let mut density = 0.0;
            if !d.urls.is_empty() {
                density = d.internal_links as f64 / d.urls.len() as f64;
                if density < 1.0 {
                    score -= 15;
                }
            }
            if d.subdomains.len() > 10 {
                score -= 10;
            }
            let mut issues: Vec<&str> = vec![];
            if ratio > 0.7 {
                issues.push("High external dependency ratio");
            }
            if density < 1.0 {
                issues.push("Low internal linking");
            }
            if d.subdomains.len() > 10 {
                issues.push("High subdomain complexity");
            }
            out.insert(
                domain.clone(),
                obj([
                    ("health_score", score.max(0).into()),
                    ("url_count", d.urls.len().into()),
                    ("issues", issues.into()),
                ]),
            );
        }
        Value::Object(out)
    }
}

pub fn execute(data: &[Value]) -> Result<Value> {
    SubdomainAnalyzer::new().analyze(data)
}

pub fn format_summary(results: &Value) -> String {
    let mut s = String::from("Subdomain and domain analysis summary\n");
    let ov = &results["domain_overview"];
    s += &format!("Total Domains: {}\n", ov["total_domains"]);
    s += &format!("Total Subdomains: {}\n", ov["total_subdomains"]);
    let sd = &results["subdomain_analysis"];
    s += &format!("Unique Subdomains: {}\n", sd["total_unique_subdomains"]);
    if let Some(p) = sd["subdomain_purposes"].as_object() {
        s += "Purpose classification:\n";
        for (purpose, subs) in p.iter().take(5) {
            s += &format!(
                "{}: {} subdomains\n",
                purpose,
                subs.as_array().map_or(0, Vec::len)
            );
        }
    }
    let deps = &results["external_dependencies"];
    if let Some(c) = deps["critical_dependencies"]
        .as_array()
        .filter(|c| !c.is_empty())
    {
        s += &format!("Critical dependencies: {}\n", c.len());
        for dep in c.iter().take(3) {
            s += &format!(
                "{}: {} links\n",
                dep["domain"].as_str().unwrap_or(""),
                dep["total_links"]
            );
        }
    }
    s
}
