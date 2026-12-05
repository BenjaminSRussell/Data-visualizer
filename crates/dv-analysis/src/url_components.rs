//! Port of `analysis/shared/url_components.py` (the parse-once component cache).

use crate::pyurl::{parse_qs, unquote, urlparse, UrlResult};
use crate::util::{obj, py_isalnum};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;

/// All components of one URL.
#[derive(Debug, Clone)]
pub struct Components {
    pub url: String,
    pub scheme: String,
    pub netloc: String,
    pub hostname: String,
    pub domain: String,
    pub subdomain: String,
    pub port: Option<u32>,
    pub path: String,
    pub path_normalized: String,
    pub depth: usize,
    pub segments: Vec<String>,
    pub extension: Option<String>,
    pub query: String,
    pub query_params: IndexMap<String, Vec<String>>,
    pub query_normalized: String,
    pub fragment: String,
    pub fragment_decoded: String,
    pub has_auth: bool,
    pub has_port: bool,
    pub has_query: bool,
    pub has_fragment: bool,
    pub url_length: usize,
    pub is_root: bool,
    pub is_file: bool,
    pub error: Option<String>,
}

impl Components {
    pub fn to_value(&self) -> Value {
        let mut qp = Map::new();
        for (k, v) in &self.query_params {
            qp.insert(k.clone(), v.clone().into());
        }
        let mut o = Map::new();
        let mut put = |k: &str, v: Value| {
            o.insert(k.to_string(), v);
        };
        put("url", self.url.clone().into());
        put("scheme", self.scheme.clone().into());
        put("netloc", self.netloc.clone().into());
        put("hostname", self.hostname.clone().into());
        put("domain", self.domain.clone().into());
        put("subdomain", self.subdomain.clone().into());
        put("port", self.port.into());
        put("path", self.path.clone().into());
        put("path_normalized", self.path_normalized.clone().into());
        put("depth", self.depth.into());
        put("segments", self.segments.clone().into());
        put("extension", self.extension.clone().into());
        put("query", self.query.clone().into());
        put("query_params", Value::Object(qp));
        put("query_normalized", self.query_normalized.clone().into());
        put("fragment", self.fragment.clone().into());
        put("fragment_decoded", self.fragment_decoded.clone().into());
        put("has_auth", self.has_auth.into());
        put("has_port", self.has_port.into());
        put("has_query", self.has_query.into());
        put("has_fragment", self.has_fragment.into());
        put("url_length", self.url_length.into());
        put("is_root", self.is_root.into());
        put("is_file", self.is_file.into());
        if let Some(e) = &self.error {
            put("error", e.clone().into());
        }
        Value::Object(o)
    }
}

const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "fbclid",
    "gclid",
    "msclkid",
    "_ga",
    "_gl",
    "mc_cid",
    "mc_eid",
    "ref",
    "source",
    "campaign",
    "ad_id",
    "ad_name",
];

#[derive(Default)]
pub struct URLComponentCache {
    cache: HashMap<String, Components>,
    parse_count: u64,
    cache_hits: u64,
}

fn extract_domain_parts(hostname: &str) -> (String, String) {
    if hostname.is_empty() {
        return (String::new(), String::new());
    }
    let parts: Vec<&str> = hostname.split('.').collect();
    if parts.len() >= 2 {
        let domain = parts[parts.len() - 2..].join(".");
        let sub = if parts.len() > 2 {
            parts[..parts.len() - 2].join(".")
        } else {
            String::new()
        };
        return (domain, sub);
    }
    (hostname.to_string(), String::new())
}

fn extract_extension(path: &str) -> Option<String> {
    if path.is_empty() || !path.contains('.') {
        return None;
    }
    let path = path
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("");
    let filename = path.rsplit('/').next().unwrap_or("");
    if filename.contains('.') {
        let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
        if py_isalnum(&ext) && ext.chars().count() <= 10 {
            return Some(ext);
        }
    }
    None
}

fn normalize_query(params: &IndexMap<String, Vec<String>>) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut items: Vec<(&String, &Vec<String>)> = params.iter().collect();
    items.sort_by(|a, b| a.0.cmp(b.0));
    let mut parts = Vec::new();
    for (k, vs) in items {
        for v in vs {
            parts.push(format!("{k}={v}"));
        }
    }
    parts.join("&")
}

fn parse(url: &str) -> UrlResult<Components> {
    let p = urlparse(url)?;
    let hostname = p.hostname().unwrap_or_default();
    let port = p.port()?;
    let (domain, subdomain) = extract_domain_parts(&hostname);
    let path_normalized = p.path.trim_end_matches('/').to_string();
    let segments: Vec<String> = p
        .path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let depth = segments.len();
    let extension = extract_extension(&p.path);
    let query_params = if p.query.is_empty() {
        IndexMap::new()
    } else {
        parse_qs(&p.query, true)
    };
    let query_normalized = normalize_query(&query_params);
    let fragment_decoded = if p.fragment.is_empty() {
        String::new()
    } else {
        unquote(&p.fragment)
    };
    Ok(Components {
        url: url.to_string(),
        scheme: p.scheme.clone(),
        netloc: p.netloc.clone(),
        hostname,
        domain,
        subdomain,
        port,
        is_root: depth == 0 || p.path == "/" || p.path.is_empty(),
        is_file: extension.is_some(),
        path: p.path.clone(),
        path_normalized,
        depth,
        segments,
        extension,
        has_auth: p.username().is_some_and(|u| !u.is_empty()),
        has_port: port.is_some_and(|x| x != 0),
        has_query: !p.query.is_empty(),
        has_fragment: !p.fragment.is_empty(),
        query: p.query.clone(),
        query_params,
        query_normalized,
        fragment: p.fragment.clone(),
        fragment_decoded,
        url_length: url.chars().count(),
        error: None,
    })
}

fn fallback(url: &str, error: String) -> Components {
    Components {
        url: url.to_string(),
        scheme: String::new(),
        netloc: String::new(),
        hostname: String::new(),
        domain: String::new(),
        subdomain: String::new(),
        port: None,
        path: String::new(),
        path_normalized: String::new(),
        depth: 0,
        segments: vec![],
        extension: None,
        query: String::new(),
        query_params: IndexMap::new(),
        query_normalized: String::new(),
        fragment: String::new(),
        fragment_decoded: String::new(),
        has_auth: false,
        has_port: false,
        has_query: false,
        has_fragment: false,
        url_length: url.chars().count(),
        is_root: true,
        is_file: false,
        error: Some(error),
    }
}

impl URLComponentCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_components(&mut self, url: &str) -> Components {
        if let Some(c) = self.cache.get(url) {
            self.cache_hits += 1;
            return c.clone();
        }
        self.parse_count += 1;
        let c = parse(url).unwrap_or_else(|e| fallback(url, e.0));
        self.cache.insert(url.to_string(), c.clone());
        c
    }

    pub fn get_normalized_url(
        &mut self,
        url: &str,
        remove_fragment: bool,
        remove_tracking: bool,
    ) -> String {
        let c = self.get_components(url);
        let mut n = format!("{}://{}", c.scheme, c.netloc);
        if !c.path_normalized.is_empty() {
            n.push_str(&c.path_normalized);
        } else {
            n.push('/');
        }
        if c.has_query {
            if remove_tracking {
                let filtered: IndexMap<String, Vec<String>> = c
                    .query_params
                    .iter()
                    .filter(|(k, _)| !TRACKING_PARAMS.contains(&k.to_lowercase().as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if !filtered.is_empty() {
                    n.push('?');
                    n.push_str(&normalize_query(&filtered));
                }
            } else {
                n.push('?');
                n.push_str(&c.query_normalized);
            }
        }
        if !remove_fragment && c.has_fragment {
            n.push('#');
            n.push_str(&c.fragment);
        }
        n
    }

    pub fn get_cache_stats(&self) -> Value {
        let total = self.parse_count + self.cache_hits;
        let hit = if total > 0 {
            self.cache_hits as f64 / total as f64 * 100.0
        } else {
            0.0
        };
        obj([
            ("cache_size", self.cache.len().into()),
            ("parse_count", self.parse_count.into()),
            ("cache_hits", self.cache_hits.into()),
            ("total_requests", total.into()),
            ("hit_rate_percent", hit.into()),
        ])
    }

    pub fn bulk_parse(&mut self, urls: &[String]) {
        for u in urls {
            if !self.cache.contains_key(u) {
                self.get_components(u);
            }
        }
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.parse_count = 0;
        self.cache_hits = 0;
    }
}

thread_local! {
    static GLOBAL: RefCell<URLComponentCache> = RefCell::new(URLComponentCache::new());
}

/// Run a closure against the thread-local global cache (`get_url_cache()`).
pub fn with_url_cache<R>(f: impl FnOnce(&mut URLComponentCache) -> R) -> R {
    GLOBAL.with(|c| f(&mut c.borrow_mut()))
}

pub fn get_components(url: &str) -> Components {
    with_url_cache(|c| c.get_components(url))
}

pub fn get_normalized_url(url: &str, remove_fragment: bool, remove_tracking: bool) -> String {
    with_url_cache(|c| c.get_normalized_url(url, remove_fragment, remove_tracking))
}

pub fn bulk_parse_urls(urls: &[String]) {
    with_url_cache(|c| c.bulk_parse(urls))
}

pub fn get_cache_stats() -> Value {
    with_url_cache(|c| c.get_cache_stats())
}
