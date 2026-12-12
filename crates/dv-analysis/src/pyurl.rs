//! Faithful re-implementation of the parts of Python 3.11 `urllib.parse` used by the
//! analysis package (`urlparse`, `urljoin`, `parse_qs`, `unquote`, ...). The `url` crate
//! follows the WHATWG spec and differs from `urllib` on relative/malformed input, so the
//! Python algorithms are ported directly.

use indexmap::IndexMap;
use std::fmt;
use std::net::IpAddr;

/// Equivalent of the `ValueError` raised by `urllib.parse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlError(pub String);

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UrlError {}

pub type UrlResult<T> = Result<T, UrlError>;

fn err<T>(msg: &str) -> UrlResult<T> {
    Err(UrlError(msg.to_string()))
}

const USES_RELATIVE: &[&str] = &[
    "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms",
    "prospero", "rtsp", "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
];
const USES_NETLOC: &[&str] = &[
    "", "ftp", "http", "gopher", "nntp", "telnet", "imap", "wais", "file", "mms", "https", "shttp",
    "snews", "prospero", "rtsp", "rtspu", "rsync", "svn", "svn+ssh", "sftp", "nfs", "git",
    "git+ssh", "ws", "wss",
];
const USES_PARAMS: &[&str] = &[
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtspu", "sip", "sips",
    "mms", "sftp", "tel",
];

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.'
}

/// `urllib.parse.ParseResult`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParseResult {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub params: String,
    pub query: String,
    pub fragment: String,
}

fn splitnetloc(url: &str, start: usize) -> (String, String) {
    let mut delim = url.len();
    for c in ['/', '?', '#'] {
        if let Some(i) = url[start..].find(c) {
            delim = delim.min(start + i);
        }
    }
    (url[start..delim].to_string(), url[delim..].to_string())
}

fn check_bracketed_host(host: &str) -> UrlResult<()> {
    if let Some(rest) = host.strip_prefix('v') {
        // r"\Av[a-fA-F0-9]+\..+\Z"
        let hex: usize = rest.chars().take_while(|c| c.is_ascii_hexdigit()).count();
        let after = &rest[hex..];
        if hex > 0 && after.starts_with('.') && after.len() > 1 {
            return Ok(());
        }
        return err("IPvFuture address is invalid");
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(_)) => Err(UrlError(format!("{host} is not a valid IPv6 address"))),
        Ok(IpAddr::V6(_)) => Ok(()),
        Err(_) => Err(UrlError(format!(
            "{} does not appear to be an IPv4 or IPv6 address",
            py_repr(host)
        ))),
    }
}

/// `urllib.parse.urlsplit` (3.11.4+ semantics), returning a result without `params`.
pub fn urlsplit(input: &str) -> UrlResult<ParseResult> {
    let mut url: String = input
        .trim_start_matches(|c: char| (c as u32) <= 0x20)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut scheme = String::new();
    let mut netloc = String::new();
    let mut query = String::new();
    let mut fragment = String::new();

    if let Some(i) = url.find(':') {
        let first = url.chars().next();
        if i > 0
            && first.is_some_and(|c| c.is_ascii_alphabetic())
            && url[..i].chars().all(is_scheme_char)
        {
            scheme = url[..i].to_ascii_lowercase();
            url = url[i + 1..].to_string();
        }
    }
    if url.starts_with("//") {
        let (n, rest) = splitnetloc(&url, 2);
        netloc = n;
        url = rest;
        if (netloc.contains('[') && !netloc.contains(']'))
            || (netloc.contains(']') && !netloc.contains('['))
        {
            return err("Invalid IPv6 URL");
        }
        if netloc.contains('[') && netloc.contains(']') {
            let after = netloc.split_once('[').map(|x| x.1).unwrap_or("");
            let bracketed = after.split_once(']').map(|x| x.0).unwrap_or(after);
            check_bracketed_host(bracketed)?;
        }
    }
    if let Some((u, f)) = url.split_once('#') {
        fragment = f.to_string();
        url = u.to_string();
    }
    if let Some((u, q)) = url.split_once('?') {
        query = q.to_string();
        url = u.to_string();
    }
    Ok(ParseResult {
        scheme,
        netloc,
        path: url,
        params: String::new(),
        query,
        fragment,
    })
}

fn splitparams(url: &str) -> (String, String) {
    let i = if let Some(slash) = url.rfind('/') {
        url[slash..].find(';').map(|p| p + slash)
    } else {
        url.find(';')
    };
    match i {
        Some(i) => (url[..i].to_string(), url[i + 1..].to_string()),
        None => (url.to_string(), String::new()),
    }
}

/// `urllib.parse.urlparse`.
pub fn urlparse(url: &str) -> UrlResult<ParseResult> {
    urlparse_with_scheme(url, "")
}

fn urlparse_with_scheme(url: &str, default_scheme: &str) -> UrlResult<ParseResult> {
    let mut r = urlsplit(url)?;
    if r.scheme.is_empty() {
        r.scheme = default_scheme.to_string();
    }
    if USES_PARAMS.contains(&r.scheme.as_str()) && r.path.contains(';') {
        let (p, params) = splitparams(&r.path);
        r.path = p;
        r.params = params;
    }
    Ok(r)
}

/// `urllib.parse.urlunparse`.
pub fn urlunparse(r: &ParseResult) -> String {
    let mut url = r.path.clone();
    if !r.params.is_empty() {
        url = format!("{url};{}", r.params);
    }
    let scheme = r.scheme.as_str();
    if !r.netloc.is_empty()
        || (!scheme.is_empty() && USES_NETLOC.contains(&scheme) && !url.starts_with("//"))
    {
        if !url.is_empty() && !url.starts_with('/') {
            url = format!("/{url}");
        }
        url = format!("//{}{}", r.netloc, url);
    }
    if !scheme.is_empty() {
        url = format!("{scheme}:{url}");
    }
    if !r.query.is_empty() {
        url = format!("{url}?{}", r.query);
    }
    if !r.fragment.is_empty() {
        url = format!("{url}#{}", r.fragment);
    }
    url
}

impl ParseResult {
    fn hostinfo(&self) -> (String, Option<String>) {
        let hostinfo = self
            .netloc
            .rsplit_once('@')
            .map(|x| x.1)
            .unwrap_or(&self.netloc);
        let (hostname, port) = if let Some((_, bracketed)) = hostinfo.split_once('[') {
            let (h, rest) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            let port = rest.split_once(':').map(|x| x.1).unwrap_or("");
            (h.to_string(), port.to_string())
        } else {
            match hostinfo.split_once(':') {
                Some((h, p)) => (h.to_string(), p.to_string()),
                None => (hostinfo.to_string(), String::new()),
            }
        };
        (hostname, if port.is_empty() { None } else { Some(port) })
    }

    /// `ParseResult.hostname` (lower-cased, `None` when empty).
    pub fn hostname(&self) -> Option<String> {
        let (hostname, _) = self.hostinfo();
        if hostname.is_empty() {
            return None;
        }
        Some(match hostname.split_once('%') {
            Some((h, z)) => format!("{}%{}", py_lower(h), z),
            None => py_lower(&hostname),
        })
    }

    /// `ParseResult.port`; `Err` mirrors the `ValueError` Python raises.
    pub fn port(&self) -> UrlResult<Option<u32>> {
        let (_, port) = self.hostinfo();
        match port {
            None => Ok(None),
            Some(p) => {
                if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
                    match p.parse::<u64>() {
                        Ok(n) if n <= 65535 => Ok(Some(n as u32)),
                        _ => err("Port out of range 0-65535"),
                    }
                } else {
                    Err(UrlError(format!(
                        "Port could not be cast to integer value as {}",
                        py_repr(&p)
                    )))
                }
            }
        }
    }

    pub fn username(&self) -> Option<String> {
        let (userinfo, _) = self.netloc.rsplit_once('@')?;
        Some(
            userinfo
                .split_once(':')
                .map(|x| x.0)
                .unwrap_or(userinfo)
                .to_string(),
        )
    }

    pub fn password(&self) -> Option<String> {
        let (userinfo, _) = self.netloc.rsplit_once('@')?;
        userinfo.split_once(':').map(|x| x.1.to_string())
    }
}

/// Python `repr(str)` for the common cases (single quotes unless the string contains one).
pub fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `str.lower()` (Unicode aware).
pub fn py_lower(s: &str) -> String {
    s.to_lowercase()
}

/// `urllib.parse.urljoin`.
pub fn urljoin(base: &str, url: &str) -> UrlResult<String> {
    if base.is_empty() {
        return Ok(url.to_string());
    }
    if url.is_empty() {
        return Ok(base.to_string());
    }
    let b = urlparse(base)?;
    let mut u = urlparse_with_scheme(url, &b.scheme)?;
    if u.scheme != b.scheme || !USES_RELATIVE.contains(&u.scheme.as_str()) {
        return Ok(url.to_string());
    }
    if USES_NETLOC.contains(&u.scheme.as_str()) {
        if !u.netloc.is_empty() {
            return Ok(urlunparse(&u));
        }
        u.netloc = b.netloc.clone();
    }
    if u.path.is_empty() && u.params.is_empty() {
        u.path = b.path.clone();
        u.params = b.params.clone();
        if u.query.is_empty() {
            u.query = b.query.clone();
        }
        return Ok(urlunparse(&u));
    }
    let mut base_parts: Vec<&str> = b.path.split('/').collect();
    if base_parts.last().is_some_and(|l| !l.is_empty()) {
        base_parts.pop();
    }
    let segments: Vec<String> = if u.path.starts_with('/') {
        u.path.split('/').map(String::from).collect()
    } else {
        let mut segs: Vec<String> = base_parts.iter().map(|s| s.to_string()).collect();
        segs.extend(u.path.split('/').map(String::from));
        // segments[1:-1] = filter(None, segments[1:-1])
        if segs.len() > 2 {
            let last = segs.pop().unwrap();
            let first = segs.remove(0);
            let mut out = vec![first];
            out.extend(segs.into_iter().filter(|s| !s.is_empty()));
            out.push(last);
            out
        } else {
            segs
        }
    };
    let mut resolved: Vec<&str> = Vec::new();
    for seg in &segments {
        match seg.as_str() {
            ".." => {
                resolved.pop();
            }
            "." => {}
            s => resolved.push(s),
        }
    }
    if matches!(segments.last().map(String::as_str), Some(".") | Some("..")) {
        resolved.push("");
    }
    let joined = resolved.join("/");
    u.path = if joined.is_empty() {
        "/".to_string()
    } else {
        joined
    };
    Ok(urlunparse(&u))
}

/// `urllib.parse.unquote` (utf-8, errors="replace").
pub fn unquote(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `urllib.parse.parse_qs(qs, keep_blank_values=...)`, preserving first-seen key order.
pub fn parse_qs(qs: &str, keep_blank_values: bool) -> IndexMap<String, Vec<String>> {
    let mut out: IndexMap<String, Vec<String>> = IndexMap::new();
    for name_value in qs.split('&') {
        if name_value.is_empty() {
            continue;
        }
        let (name, value) = match name_value.split_once('=') {
            Some((n, v)) => (n, v),
            None => {
                if keep_blank_values {
                    (name_value, "")
                } else {
                    continue;
                }
            }
        };
        if !value.is_empty() || keep_blank_values {
            let n = unquote(&name.replace('+', " "));
            let v = unquote(&value.replace('+', " "));
            out.entry(n).or_default().push(v);
        }
    }
    out
}
