//! Port of `analysis/fetch_content.py` (httpx retry/timeout fetch).
//!
//! Semantics mirrored from the original:
//! * redirects are followed manually (max 20, like httpx); relative `Location` is resolved,
//! * `>= 400` is retried up to `max_retries` times and the last response is returned with
//!   `error = "HTTP <code>"`,
//! * timeouts give `Timeout after <timeout>s` (Python float repr), other transport failures
//!   `Request error: <msg>` (the message text is library specific and not parity-checked),
//! * `content` is the body decoded per the `charset` of `Content-Type` (utf-8 default, invalid
//!   bytes replaced), `final_url` is the URL after redirects.
//!
//! Not supported: Content-Encoding decompression (gzip/deflate/br) and HTTP proxies from env.

use anyhow::{anyhow, Result};
use indexmap::IndexMap;
use serde::Serialize;
use std::io::Read;
use std::time::Duration;
use url::Url;

pub const USER_AGENT: &str = "Mozilla/5.0 (compatible; SitemapAnalyzer/1.0)";
const MAX_REDIRECTS: usize = 20;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FetchResult {
    pub content: Option<String>,
    pub status_code: Option<u16>,
    pub content_type: Option<String>,
    pub final_url: String,
    pub error: Option<String>,
}

enum Failure {
    Timeout,
    Request(String),
}

struct Fetched {
    content: String,
    status: u16,
    content_type: String,
    final_url: String,
}

/// Python `repr(float)` for the values a timeout can take.
fn py_float(x: f64) -> String {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{x:.1}")
    } else {
        format!("{x}")
    }
}

fn is_timeout(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    )
}

fn classify(e: ureq::Error) -> Failure {
    if let ureq::Error::Transport(t) = &e {
        let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(t);
        while let Some(s) = src {
            if let Some(io) = s.downcast_ref::<std::io::Error>() {
                if is_timeout(io) {
                    return Failure::Timeout;
                }
            }
            src = s.source();
        }
    }
    Failure::Request(e.to_string())
}

fn charset_of(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| v.trim().trim_matches('"').to_ascii_lowercase())
    })
}

fn decode(bytes: &[u8], content_type: &str) -> String {
    match charset_of(content_type).as_deref() {
        Some("latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" | "l1") => {
            bytes.iter().map(|&b| b as char).collect()
        }
        Some("ascii" | "us-ascii") => bytes
            .iter()
            .map(|&b| if b < 0x80 { b as char } else { '\u{FFFD}' })
            .collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// httpx keeps an empty path for an origin-only URL that was not redirected
/// (`http://host:1` stays `http://host:1`), whereas `url::Url` always serialises `/`.
fn display_url(original: &str, current: &Url, redirects: usize) -> String {
    let s = current.to_string();
    let authority_and_path = original
        .split_once("://")
        .map_or("", |(_, rest)| rest.split(['?', '#']).next().unwrap_or(""));
    if redirects == 0
        && !authority_and_path.contains('/')
        && current.query().is_none()
        && current.fragment().is_none()
    {
        return s.strip_suffix('/').unwrap_or(&s).to_string();
    }
    s
}

fn fetch_once(
    agent: &ureq::Agent,
    url: &str,
    headers: &IndexMap<String, String>,
) -> Result<Fetched, Failure> {
    let mut current = Url::parse(url).map_err(|e| Failure::Request(e.to_string()))?;
    let mut history = 0usize;
    loop {
        if history > MAX_REDIRECTS {
            return Err(Failure::Request(
                "Exceeded maximum allowed redirects.".into(),
            ));
        }
        let mut req = agent.get(current.as_str());
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(classify(e)),
        };
        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = resp.header("location") {
                current = current
                    .join(loc)
                    .map_err(|e| Failure::Request(e.to_string()))?;
                history += 1;
                continue;
            }
        }
        let content_type = resp.header("content-type").unwrap_or("").to_string();
        let mut body = Vec::new();
        resp.into_reader().read_to_end(&mut body).map_err(|e| {
            if is_timeout(&e) {
                Failure::Timeout
            } else {
                Failure::Request(e.to_string())
            }
        })?;
        return Ok(Fetched {
            content: decode(&body, &content_type),
            status,
            content_type,
            final_url: display_url(url, &current, history),
        });
    }
}

/// `analysis.fetch_content.execute` (blocking).
pub fn execute(
    url: &str,
    timeout: f64,
    max_retries: i64,
    headers: Option<&IndexMap<String, String>>,
) -> Result<FetchResult> {
    if !(timeout.is_finite() && timeout > 0.0) {
        return Err(anyhow!("timeout must be a positive number"));
    }
    let mut hdrs = IndexMap::new();
    hdrs.insert("User-Agent".to_string(), USER_AGENT.to_string());
    if let Some(h) = headers {
        hdrs.extend(h.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let d = Duration::from_secs_f64(timeout);
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(d)
        .timeout_read(d)
        .timeout_write(d)
        .build();
    let mut result = FetchResult {
        content: None,
        status_code: None,
        content_type: None,
        final_url: url.to_string(),
        error: None,
    };
    for _ in 0..max_retries.max(0) {
        match fetch_once(&agent, url, &hdrs) {
            Ok(f) => {
                result.content = Some(f.content);
                result.status_code = Some(f.status);
                result.content_type = Some(f.content_type);
                result.final_url = f.final_url;
                if f.status >= 400 {
                    result.error = Some(format!("HTTP {}", f.status));
                } else {
                    return Ok(result);
                }
            }
            Err(Failure::Timeout) => {
                result.error = Some(format!("Timeout after {}s", py_float(timeout)));
            }
            Err(Failure::Request(m)) => result.error = Some(format!("Request error: {m}")),
        }
    }
    Ok(result)
}
