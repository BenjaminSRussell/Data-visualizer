//! Port of `analysis/analyzers/url_component_parser.py`.

use crate::pyurl::{parse_qs, unquote};
use crate::url_utilities::{
    classify_fragment, extract_file_extension, get_path_depth, parse_url_components,
};
use crate::util::{get_str, obj, Counter};
use anyhow::Result;
use indexmap::IndexMap;
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value};
use std::sync::OnceLock;

fn re(cell: &'static OnceLock<Regex>, p: &str, ci: bool) -> &'static Regex {
    cell.get_or_init(|| RegexBuilder::new(p).case_insensitive(ci).build().unwrap())
}

#[derive(Default)]
struct Pattern {
    has_auth: bool,
    has_port: bool,
    has_query: bool,
    has_fragment: bool,
    path_segments: usize,
    scheme: String,
}

#[derive(Default)]
pub struct URLComponentParser {
    schemes: Counter<String>,
    auth_users: Counter<String>,
    hosts: Counter<String>,
    ports: Counter<i64>,
    paths: Vec<String>,
    path_segments: Counter<String>,
    path_depths: Counter<i64>,
    file_extensions: Counter<String>,
    query_params: IndexMap<String, Counter<String>>,
    fragments: Counter<String>,
    encoded: Vec<(String, i64, Vec<String>, bool)>, // (type, count, examples, has_examples)
    special_chars: Counter<String>,
    url_patterns: Vec<Pattern>,
}

/// Python `most_common(1)[0]` as a JSON `[key, count]` pair (or null).
fn top1(c: &Counter<String>) -> Value {
    c.most_common(Some(1))
        .into_iter()
        .next()
        .map_or(Value::Null, |(k, v)| {
            Value::from(vec![Value::from(k), Value::from(v)])
        })
}

impl URLComponentParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn analyze(&mut self, data: &[Value]) -> Result<Value> {
        for item in data {
            let url = get_str(item, "url");
            if !url.is_empty() {
                self.parse_url_components(url);
            }
        }
        Ok(obj([
            ("scheme_analysis", self.analyze_schemes()),
            ("authentication", self.analyze_auth()),
            ("host_analysis", self.analyze_hosts()),
            ("port_analysis", self.analyze_ports()),
            ("path_analysis", self.analyze_paths()),
            ("extension_analysis", self.analyze_extensions()),
            ("parameter_analysis", self.analyze_parameters()),
            ("fragment_analysis", self.analyze_fragments()),
            ("encoding_analysis", self.analyze_encoding()),
            ("special_character_analysis", self.analyze_special_chars()),
            ("url_structure_patterns", self.identify_structure_patterns()),
            ("data_extraction", self.extract_embedded_data()),
        ]))
    }

    fn parse_url_components(&mut self, url: &str) {
        // Python swallows any exception here (state recorded so far is kept).
        let _ = self.parse_inner(url);
    }

    fn parse_inner(&mut self, url: &str) -> crate::pyurl::UrlResult<()> {
        let c = parse_url_components(url);
        self.schemes.add(c.scheme.clone());
        if let Some(u) = c.username.as_ref().filter(|u| !u.is_empty()) {
            self.auth_users.add(u.clone());
        }
        if let Some(h) = c.hostname.as_ref().filter(|h| !h.is_empty()) {
            self.hosts.add(h.to_lowercase());
        }
        if let Some(p) = c.port.filter(|p| *p != 0) {
            self.ports.add(p as i64);
        }
        if !c.path.is_empty() {
            self.analyze_path_component(&c.path)?;
        }
        if !c.query.is_empty() {
            for (k, vs) in parse_qs(&c.query, true) {
                for v in vs {
                    self.query_params.entry(k.clone()).or_default().add(v);
                }
            }
        }
        if !c.fragment.is_empty() {
            self.fragments.add(unquote(&c.fragment));
        }
        self.detect_encoding(url);
        self.count_special_chars(url);
        self.url_patterns.push(Pattern {
            has_auth: c.has_auth,
            has_port: c.has_port,
            has_query: c.has_query,
            has_fragment: c.has_fragment,
            path_segments: c.path_depth,
            scheme: c.scheme,
        });
        Ok(())
    }

    fn analyze_path_component(&mut self, path: &str) -> crate::pyurl::UrlResult<()> {
        self.paths.push(path.to_string());
        let depth = get_path_depth(path)? as i64;
        self.path_depths.add(depth);
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            self.path_segments.add(seg.to_string());
        }
        if let Some(ext) = extract_file_extension(path)? {
            self.file_extensions.add(ext);
        }
        Ok(())
    }

    fn detect_encoding(&mut self, url: &str) {
        static PCT: OnceLock<Regex> = OnceLock::new();
        static B64: OnceLock<Regex> = OnceLock::new();
        if url.contains('%') {
            let m: Vec<String> = re(&PCT, r"%[0-9A-Fa-f]{2}", false)
                .find_iter(url)
                .map(|m| m.as_str().to_string())
                .collect();
            if !m.is_empty() {
                let n = m.len() as i64;
                self.encoded
                    .push(("percent".into(), n, m.into_iter().take(5).collect(), true));
            }
        }
        let m: Vec<String> = re(&B64, r"[A-Za-z0-9+/]{20,}={0,2}", false)
            .find_iter(url)
            .map(|m| m.as_str().to_string())
            .collect();
        if !m.is_empty() {
            let n = m.len() as i64;
            self.encoded.push((
                "base64_candidate".into(),
                n,
                m.into_iter().take(3).collect(),
                true,
            ));
        }
        if url.to_lowercase().contains("xn--") {
            self.encoded.push(("punycode".into(), 1, vec![], false));
        }
    }

    fn count_special_chars(&mut self, url: &str) {
        const SPECIAL: &str = "!@#$%^&*()[]{}|\\:;\"'<>?~`";
        for ch in url.chars() {
            if SPECIAL.contains(ch) {
                self.special_chars.add(ch.to_string());
            }
        }
    }

    fn analyze_schemes(&self) -> Value {
        let s = &self.schemes;
        obj([
            ("total_schemes", s.len().into()),
            ("scheme_distribution", s.to_obj()),
            ("most_common", top1(s)),
            ("insecure_count", s.get(&"http".to_string()).into()),
            ("secure_count", s.get(&"https".to_string()).into()),
            (
                "security_ratio",
                (s.get(&"https".to_string()) as f64 / s.total().max(1) as f64).into(),
            ),
        ])
    }

    fn analyze_auth(&self) -> Value {
        let a = &self.auth_users;
        obj([
            ("urls_with_auth", a.total().into()),
            ("unique_usernames", a.len().into()),
            ("usernames", a.most_common_obj(Some(20))),
            ("security_concern", (a.total() > 0).into()),
        ])
    }

    fn analyze_hosts(&self) -> Value {
        static IP: OnceLock<Regex> = OnceLock::new();
        static LH: OnceLock<Regex> = OnceLock::new();
        let ip = re(&IP, r"^\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}$", false);
        let lh = re(&LH, r"^(localhost|127\.0\.0\.1|::1)$", false);
        let (mut ips, mut local, mut domains) = (Vec::new(), 0usize, 0usize);
        for (h, _) in self.hosts.iter() {
            if ip.is_match(h) {
                ips.push(h.clone());
            } else if lh.is_match(h) {
                local += 1;
            } else {
                domains += 1;
            }
        }
        obj([
            ("total_unique_hosts", self.hosts.len().into()),
            ("host_distribution", self.hosts.most_common_obj(Some(20))),
            ("ip_addresses", ips.into()),
            ("localhost_count", local.into()),
            ("domain_count", domains.into()),
            ("most_common_host", top1(&self.hosts)),
        ])
    }

    fn analyze_ports(&self) -> Value {
        let known = |p: i64| match p {
            80 => "HTTP",
            443 => "HTTPS",
            8080 => "HTTP Alternate",
            8443 => "HTTPS Alternate",
            3000 | 5000 | 8000 => "Development Server",
            _ => "Custom/Unknown",
        };
        let mut dist = Map::new();
        let mut purposes = Map::new();
        for (p, c) in self.ports.iter() {
            dist.insert(p.to_string(), (*c).into());
            purposes.insert(
                p.to_string(),
                obj([("count", (*c).into()), ("purpose", known(*p).into())]),
            );
        }
        let non_std: Vec<i64> = self
            .ports
            .iter()
            .map(|(p, _)| *p)
            .filter(|p| *p != 80 && *p != 443)
            .collect();
        obj([
            ("urls_with_explicit_port", self.ports.total().into()),
            ("unique_ports", self.ports.len().into()),
            ("port_distribution", Value::Object(dist)),
            ("port_purposes", Value::Object(purposes)),
            ("non_standard_ports", non_std.into()),
        ])
    }

    fn analyze_paths(&self) -> Value {
        let n = self.paths.len();
        let empty = self
            .paths
            .iter()
            .filter(|p| p.is_empty() || *p == "/")
            .count();
        let trailing = self.paths.iter().filter(|p| p.ends_with('/')).count();
        let avg_len = if n > 0 {
            self.paths.iter().map(|p| p.chars().count()).sum::<usize>() as f64 / n as f64
        } else {
            0.0
        };
        let depths = &self.path_depths;
        let avg_depth = if depths.is_empty() {
            Value::from(0)
        } else {
            Value::from(
                depths.iter().map(|(d, c)| d * c).sum::<i64>() as f64 / depths.total() as f64,
            )
        };
        let mut dd = Map::new();
        for (d, c) in depths.iter() {
            dd.insert(d.to_string(), (*c).into());
        }
        obj([
            ("total_paths", n.into()),
            ("empty_paths", empty.into()),
            ("avg_path_length", avg_len.into()),
            ("trailing_slash_count", trailing.into()),
            (
                "trailing_slash_percent",
                if n > 0 {
                    Value::from(trailing as f64 / n as f64 * 100.0)
                } else {
                    0.into()
                },
            ),
            ("depth_distribution", Value::Object(dd)),
            ("avg_depth", avg_depth),
            (
                "max_depth",
                depths.iter().map(|(d, _)| *d).max().unwrap_or(0).into(),
            ),
            (
                "top_path_segments",
                self.path_segments.most_common_obj(Some(30)),
            ),
            ("unique_segments", self.path_segments.len().into()),
        ])
    }

    fn analyze_extensions(&self) -> Value {
        let cats: [(&str, &[&str]); 10] = [
            (
                "web",
                &["html", "htm", "php", "asp", "aspx", "jsp", "xhtml"],
            ),
            ("style", &["css", "scss", "sass", "less"]),
            ("script", &["js", "ts", "jsx", "tsx", "mjs"]),
            ("document", &["pdf", "doc", "docx", "txt", "rtf", "odt"]),
            (
                "image",
                &["jpg", "jpeg", "png", "gif", "svg", "webp", "ico"],
            ),
            ("video", &["mp4", "avi", "mov", "wmv", "flv", "webm"]),
            ("audio", &["mp3", "wav", "ogg", "flac", "aac"]),
            ("archive", &["zip", "rar", "tar", "gz", "7z"]),
            ("data", &["json", "xml", "csv", "yaml", "yml"]),
            ("font", &["ttf", "woff", "woff2", "eot", "otf"]),
        ];
        let mut categorized: IndexMap<String, Vec<Value>> = IndexMap::new();
        for (ext, count) in self.file_extensions.iter() {
            let cat = cats
                .iter()
                .find(|(_, l)| l.contains(&ext.as_str()))
                .map_or("other", |(c, _)| c);
            categorized.entry(cat.to_string()).or_default().push(obj([
                ("extension", ext.clone().into()),
                ("count", (*count).into()),
            ]));
        }
        let mut cm = Map::new();
        for (k, v) in categorized {
            cm.insert(k, v.into());
        }
        obj([
            ("total_with_extension", self.file_extensions.total().into()),
            ("unique_extensions", self.file_extensions.len().into()),
            (
                "extension_distribution",
                self.file_extensions.most_common_obj(Some(20)),
            ),
            ("categorized_extensions", Value::Object(cm)),
            ("most_common", top1(&self.file_extensions)),
        ])
    }

    fn analyze_parameters(&self) -> Value {
        let mut stats: Vec<(String, Value, i64)> = Vec::new();
        for (name, values) in &self.query_params {
            let occ = values.total();
            stats.push((
                name.clone(),
                obj([
                    ("occurrences", occ.into()),
                    ("unique_values", values.len().into()),
                    ("most_common_value", top1(values)),
                    (
                        "sample_values",
                        values
                            .iter()
                            .map(|(k, _)| k.clone())
                            .take(10)
                            .collect::<Vec<_>>()
                            .into(),
                    ),
                ]),
                occ,
            ));
        }
        stats.sort_by_key(|a| std::cmp::Reverse(a.2));
        let mut ps = Map::new();
        for (k, v, _) in stats.iter().take(30) {
            ps.insert(k.clone(), v.clone());
        }
        obj([
            ("total_unique_parameters", self.query_params.len().into()),
            ("parameter_statistics", Value::Object(ps)),
            (
                "parameters_by_frequency",
                stats
                    .iter()
                    .take(20)
                    .map(|s| s.0.clone())
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ])
    }

    fn analyze_fragments(&self) -> Value {
        let (mut anchors, mut routes, mut other) = (0, 0, 0);
        for (f, _) in self.fragments.iter() {
            match classify_fragment(f) {
                "anchor" => anchors += 1,
                "route" => routes += 1,
                _ => other += 1,
            }
        }
        obj([
            ("total_urls_with_fragments", self.fragments.total().into()),
            ("unique_fragments", self.fragments.len().into()),
            (
                "fragment_distribution",
                self.fragments.most_common_obj(Some(20)),
            ),
            ("anchor_links", anchors.into()),
            ("client_side_routes", routes.into()),
            ("other_fragments", other.into()),
            (
                "top_fragments",
                self.fragments
                    .iter()
                    .map(|(k, _)| k.clone())
                    .take(20)
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ])
    }

    fn analyze_encoding(&self) -> Value {
        let mut summary: IndexMap<String, i64> = IndexMap::new();
        let mut examples: IndexMap<String, Vec<String>> = IndexMap::new();
        for (t, count, ex, has_ex) in &self.encoded {
            *summary.entry(t.clone()).or_insert(0) += count;
            if *has_ex {
                examples
                    .entry(t.clone())
                    .or_default()
                    .extend(ex.iter().take(3).cloned());
            }
        }
        let mut cm = Map::new();
        for (k, v) in &summary {
            cm.insert(k.clone(), (*v).into());
        }
        let mut em = Map::new();
        for (k, v) in examples {
            em.insert(k, v.into());
        }
        obj([
            (
                "encoding_types_found",
                summary.keys().cloned().collect::<Vec<_>>().into(),
            ),
            ("encoding_counts", Value::Object(cm)),
            ("examples", Value::Object(em)),
        ])
    }

    fn analyze_special_chars(&self) -> Value {
        let c = &self.special_chars;
        obj([
            ("total_special_chars", c.total().into()),
            ("unique_special_chars", c.len().into()),
            ("character_distribution", c.most_common_obj(None)),
            (
                "unusual_chars",
                c.iter()
                    .map(|(k, _)| k.clone())
                    .filter(|k| "<>\"|{}[]\\".contains(k.as_str()))
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ])
    }

    fn identify_structure_patterns(&self) -> Value {
        let mut types: Counter<String> = Counter::new();
        for p in &self.url_patterns {
            let mut parts: Vec<String> = Vec::new();
            if p.has_auth {
                parts.push("AUTH".into());
            }
            parts.push("HOST".into());
            if p.has_port {
                parts.push("PORT".into());
            }
            parts.push(format!("PATH[{}]", p.path_segments));
            if p.has_query {
                parts.push("QUERY".into());
            }
            if p.has_fragment {
                parts.push("FRAGMENT".into());
            }
            types.add(format!("{}://{}", p.scheme, parts.join("/")));
        }
        let cnt = |f: fn(&Pattern) -> bool| self.url_patterns.iter().filter(|p| f(p)).count();
        obj([
            ("total_structure_patterns", types.len().into()),
            ("top_structures", types.most_common_obj(Some(20))),
            ("urls_with_auth", cnt(|p| p.has_auth).into()),
            ("urls_with_port", cnt(|p| p.has_port).into()),
            ("urls_with_query", cnt(|p| p.has_query).into()),
            ("urls_with_fragment", cnt(|p| p.has_fragment).into()),
        ])
    }

    fn extract_embedded_data(&self) -> Value {
        static UUID: OnceLock<Regex> = OnceLock::new();
        static D1: OnceLock<Regex> = OnceLock::new();
        static D2: OnceLock<Regex> = OnceLock::new();
        static D3: OnceLock<Regex> = OnceLock::new();
        static ID: OnceLock<Regex> = OnceLock::new();
        let uuid = re(
            &UUID,
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            true,
        );
        let dates = [
            re(&D1, r"\d{4}-\d{2}-\d{2}", false),
            re(&D2, r"\d{4}/\d{2}/\d{2}", false),
            re(&D3, r"\d{2}-\d{2}-\d{4}", false),
        ];
        let id = re(&ID, r"\b\d{6,}\b", false);
        let mut uuids: Vec<String> = Vec::new();
        let mut dcount: Counter<String> = Counter::new();
        let mut ids: Counter<String> = Counter::new();
        for path in &self.paths {
            uuids.extend(uuid.find_iter(path).map(|m| m.as_str().to_string()));
            for d in &dates {
                for m in d.find_iter(path) {
                    dcount.add(m.as_str().to_string());
                }
            }
            for m in id.find_iter(path) {
                ids.add(m.as_str().to_string());
            }
        }
        let unique: std::collections::HashSet<&String> = uuids.iter().collect();
        obj([
            ("uuid_count", uuids.len().into()),
            ("unique_uuids", unique.len().into()),
            ("date_count", dcount.total().into()),
            ("unique_dates", dcount.len().into()),
            ("top_dates", dcount.most_common_obj(Some(10))),
            ("numeric_id_count", ids.total().into()),
            ("top_ids", ids.most_common_obj(Some(10))),
        ])
    }
}

pub fn execute(data: &[Value]) -> Result<Value> {
    URLComponentParser::new().analyze(data)
}

pub fn format_summary(results: &Value) -> String {
    let mut s = String::from("URL component analysis summary\nSchemes:\n");
    let sc = &results["scheme_analysis"];
    s += &format!(
        "Security ratio (HTTPS): {:.2}%\n",
        sc["security_ratio"].as_f64().unwrap_or(0.0) * 100.0
    );
    s += &format!("Distribution: {}\n", sc["scheme_distribution"]);
    let e = &results["extension_analysis"];
    s += &format!(
        "File extensions:\nUnique extensions: {}\n",
        e["unique_extensions"]
    );
    if let Some(mc) = e["most_common"].as_array() {
        s += &format!(
            "Most common: {} ({} times)\n",
            mc[0].as_str().unwrap_or(""),
            mc[1]
        );
    }
    let p = &results["parameter_analysis"];
    s += &format!(
        "Query parameters:\nUnique parameters: {}\n",
        p["total_unique_parameters"]
    );
    s
}
