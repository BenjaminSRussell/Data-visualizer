//! Port of `analysis/utils/url_utilities.py`.

use crate::pyurl::{unquote, urljoin, urlparse, UrlResult};
use crate::util::{obj, py_isalnum, Counter};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// Result of `parse_url_components`.
#[derive(Debug, Clone, PartialEq)]
pub struct UrlComponents {
    pub scheme: String,
    pub netloc: String,
    pub hostname: Option<String>,
    pub port: Option<u32>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub path: String,
    pub path_segments: Vec<String>,
    pub path_depth: usize,
    pub query: String,
    pub fragment: String,
    pub has_auth: bool,
    pub has_port: bool,
    pub has_query: bool,
    pub has_fragment: bool,
}

impl UrlComponents {
    fn empty() -> Self {
        Self {
            scheme: String::new(),
            netloc: String::new(),
            hostname: None,
            port: None,
            username: None,
            password: None,
            path: String::new(),
            path_segments: vec![],
            path_depth: 0,
            query: String::new(),
            fragment: String::new(),
            has_auth: false,
            has_port: false,
            has_query: false,
            has_fragment: false,
        }
    }

    pub fn to_value(&self) -> Value {
        obj([
            ("scheme", self.scheme.clone().into()),
            ("netloc", self.netloc.clone().into()),
            ("hostname", self.hostname.clone().into()),
            ("port", self.port.into()),
            ("username", self.username.clone().into()),
            ("password", self.password.clone().into()),
            ("path", self.path.clone().into()),
            ("path_segments", self.path_segments.clone().into()),
            ("path_depth", self.path_depth.into()),
            ("query", self.query.clone().into()),
            ("fragment", self.fragment.clone().into()),
            ("has_auth", self.has_auth.into()),
            ("has_port", self.has_port.into()),
            ("has_query", self.has_query.into()),
            ("has_fragment", self.has_fragment.into()),
        ])
    }
}

pub fn split_segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// `parse_url_components`: never fails; invalid URLs yield the empty structure.
pub fn parse_url_components(url: &str) -> UrlComponents {
    let build = || -> UrlResult<UrlComponents> {
        let p = urlparse(url)?;
        let port = p.port()?;
        let segs = split_segments(&p.path);
        let username = p.username();
        Ok(UrlComponents {
            scheme: p.scheme.clone(),
            netloc: p.netloc.clone(),
            hostname: p.hostname(),
            port,
            has_auth: username.as_deref().is_some_and(|u| !u.is_empty()),
            username,
            password: p.password(),
            path: p.path.clone(),
            path_depth: segs.len(),
            path_segments: segs,
            has_port: port.is_some_and(|x| x != 0),
            has_query: !p.query.is_empty(),
            has_fragment: !p.fragment.is_empty(),
            query: p.query,
            fragment: p.fragment,
        })
    };
    build().unwrap_or_else(|_| UrlComponents::empty())
}

pub fn get_path_depth(url_or_path: &str) -> UrlResult<usize> {
    let path = if url_or_path.contains("://") {
        urlparse(url_or_path)?.path
    } else {
        url_or_path.to_string()
    };
    Ok(path.split('/').filter(|s| !s.is_empty()).count())
}

pub fn get_base_url(url: &str) -> UrlResult<String> {
    let p = urlparse(url)?;
    Ok(format!("{}://{}", p.scheme, p.netloc))
}

pub fn is_same_domain(url1: &str, url2: &str) -> bool {
    if url1.is_empty() || url2.is_empty() {
        return false;
    }
    let host = |u: &str| urlparse(u).map(|p| p.hostname().unwrap_or_default().to_lowercase());
    match (host(url1), host(url2)) {
        (Ok(a), Ok(b)) => !a.is_empty() && a == b,
        _ => false,
    }
}

pub fn is_internal_link(source_url: &str, target_url: &str) -> bool {
    is_same_domain(source_url, target_url)
}

pub fn resolve_link(
    link: &str,
    source_url: &str,
    base_url: Option<&str>,
) -> UrlResult<Option<String>> {
    if link.is_empty() || link.starts_with('#') {
        return Ok(None);
    }
    if link.starts_with("//") {
        return Ok(Some(format!("https:{link}")));
    }
    if link.starts_with('/') {
        let base = match base_url {
            Some(b) => b.to_string(),
            None => get_base_url(source_url)?,
        };
        return Ok(Some(urljoin(&base, link)?));
    }
    if link.starts_with("http") {
        return Ok(Some(link.to_string()));
    }
    Ok(Some(urljoin(source_url, link)?))
}

pub fn extract_fragment(url: &str) -> UrlResult<Option<String>> {
    let p = urlparse(url)?;
    Ok(if p.fragment.is_empty() {
        None
    } else {
        Some(unquote(&p.fragment))
    })
}

pub fn count_fragments(urls: &[String]) -> UrlResult<Value> {
    let mut counter: Counter<String> = Counter::new();
    let mut with = 0i64;
    for u in urls {
        if let Some(f) = extract_fragment(u)? {
            with += 1;
            counter.add(f);
        }
    }
    Ok(obj([
        ("total_urls", urls.len().into()),
        ("urls_with_fragments", with.into()),
        ("unique_fragments", counter.len().into()),
        ("fragment_distribution", counter.to_obj()),
        (
            "fragment_percentage",
            if urls.is_empty() {
                Value::from(0)
            } else {
                Value::from(with as f64 / urls.len() as f64 * 100.0)
            },
        ),
    ]))
}

fn re_anchor() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[a-zA-Z][\w-]*$").unwrap())
}
fn re_route() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^(/|#/)").unwrap())
}

pub fn classify_fragment(fragment: &str) -> &'static str {
    // Python `$` also matches before a trailing newline; mirror that for the anchor test.
    let frag = fragment
        .strip_suffix('\n')
        .filter(|f| re_anchor().is_match(f));
    if re_anchor().is_match(fragment) || frag.is_some() {
        "anchor"
    } else if re_route().is_match(fragment) {
        "route"
    } else {
        "other"
    }
}

pub fn extract_file_extension(url_or_path: &str) -> UrlResult<Option<String>> {
    let path = if url_or_path.contains("://") {
        urlparse(url_or_path)?.path
    } else {
        url_or_path.to_string()
    };
    let path = path
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("");
    if path.contains('.') {
        let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
        if py_isalnum(&ext) && ext.chars().count() <= 10 {
            return Ok(Some(ext));
        }
    }
    Ok(None)
}

pub fn get_depth_distribution(urls: &[String]) -> UrlResult<Value> {
    let mut depths = Vec::new();
    for u in urls {
        depths.push(get_path_depth(u)? as i64);
    }
    let mut counter: Counter<i64> = Counter::new();
    for d in &depths {
        counter.add(*d);
    }
    let total = depths.len();
    let avg = if total > 0 {
        depths.iter().sum::<i64>() as f64 / total as f64
    } else {
        0.0
    };
    let mut keys: Vec<(i64, i64)> = counter.iter().map(|(k, v)| (*k, *v)).collect();
    keys.sort();
    let mut dist = Map::new();
    for (k, v) in keys {
        dist.insert(k.to_string(), v.into());
    }
    Ok(obj([
        ("distribution", Value::Object(dist)),
        ("average", avg.into()),
        ("max", depths.iter().max().copied().unwrap_or(0).into()),
        ("min", depths.iter().min().copied().unwrap_or(0).into()),
        ("total_urls", total.into()),
    ]))
}

pub fn extract_path_segments(url: &str) -> UrlResult<Vec<String>> {
    Ok(split_segments(&urlparse(url)?.path))
}

pub fn get_query_param_count(url: &str) -> UrlResult<usize> {
    let p = urlparse(url)?;
    Ok(if p.query.is_empty() {
        0
    } else {
        p.query.split('&').count()
    })
}

pub fn get_path_length(url: &str) -> UrlResult<usize> {
    Ok(urlparse(url)?.path.chars().count())
}
