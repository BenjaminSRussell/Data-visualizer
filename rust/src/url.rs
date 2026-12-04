//! Split and join URLs the way CPython's `urllib.parse` does for the
//! `urlparse` / `urlunparse` calls made by `analysis/url_normalizer.py`.
//!
//! Only the behaviour the normalizer depends on is ported. CPython's IPv6
//! bracket validation and NFKC netloc checks are not reproduced.

/// Schemes for which `urlparse` splits `;params` off the last path segment.
const USES_PARAMS: &[&str] = &[
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu",
    "sip", "sips", "mms", "sftp", "tel",
];

/// Schemes that receive a `//` authority prefix when they have no netloc.
const USES_NETLOC: &[&str] = &[
    "",
    "ftp",
    "http",
    "gopher",
    "nntp",
    "telnet",
    "imap",
    "wais",
    "file",
    "mms",
    "https",
    "shttp",
    "snews",
    "prospero",
    "rtsp",
    "rtsps",
    "rtspu",
    "rsync",
    "svn",
    "svn+ssh",
    "sftp",
    "nfs",
    "git",
    "git+ssh",
    "ws",
    "wss",
    "itms-services",
];

/// The six components returned by `urlparse`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedUrl {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub params: String,
    pub query: String,
    pub fragment: String,
}

/// Equivalent of `urllib.parse.urlparse(url)` with an empty default scheme.
pub fn parse(url: &str) -> ParsedUrl {
    let lstripped = url.trim_start_matches(|c: char| c <= ' ');
    let cleaned: String = lstripped
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = cleaned.as_str();

    let mut scheme = String::new();
    if let Some(colon) = rest.find(':') {
        let candidate = &rest[..colon];
        if is_scheme(candidate) {
            scheme = candidate.to_ascii_lowercase();
            rest = &rest[colon + 1..];
        }
    }

    let mut netloc = "";
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        netloc = &after[..end];
        rest = &after[end..];
    }

    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));

    let (path, params) = if USES_PARAMS.contains(&scheme.as_str()) && path.contains(';') {
        split_params(path)
    } else {
        (path, "")
    };

    ParsedUrl {
        scheme,
        netloc: netloc.to_string(),
        path: path.to_string(),
        params: params.to_string(),
        query: query.to_string(),
        fragment: fragment.to_string(),
    }
}

/// Join the components the way `urlunparse` does when params are empty.
///
/// The normalizer always passes empty params, so `params` has no argument here.
pub fn unsplit(scheme: &str, netloc: &str, path: &str, query: &str, fragment: &str) -> String {
    let mut url = if !netloc.is_empty() {
        let body = if !path.is_empty() && !path.starts_with('/') {
            format!("/{path}")
        } else {
            path.to_string()
        };
        format!("//{netloc}{body}")
    } else if path.starts_with("//")
        || (!scheme.is_empty()
            && USES_NETLOC.contains(&scheme)
            && (path.is_empty() || path.starts_with('/')))
    {
        format!("//{path}")
    } else {
        path.to_string()
    };

    if !scheme.is_empty() {
        url = format!("{scheme}:{url}");
    }
    if !query.is_empty() {
        url.push('?');
        url.push_str(query);
    }
    if !fragment.is_empty() {
        url.push('#');
        url.push_str(fragment);
    }
    url
}

fn is_scheme(candidate: &str) -> bool {
    matches!(candidate.chars().next(), Some(c) if c.is_ascii_alphabetic())
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Mirror of CPython's `_splitparams`: only a `;` after the last `/` counts.
fn split_params(url: &str) -> (&str, &str) {
    let index = match url.rfind('/') {
        Some(slash) => url[slash..].find(';').map(|i| slash + i),
        None => url.find(';'),
    };
    match index {
        Some(i) => (&url[..i], &url[i + 1..]),
        None => (url, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_components_and_lowercases_scheme_only() {
        let p = parse("HTTP://Host:80/a;p?q=1#f");
        assert_eq!(p.scheme, "http");
        assert_eq!(p.netloc, "Host:80");
        assert_eq!(p.path, "/a");
        assert_eq!(p.params, "p");
        assert_eq!(p.query, "q=1");
        assert_eq!(p.fragment, "f");
    }

    #[test]
    fn scheme_less_input_has_no_netloc() {
        let p = parse("example.com/x");
        assert_eq!(p.scheme, "");
        assert_eq!(p.netloc, "");
        assert_eq!(p.path, "example.com/x");
    }

    #[test]
    fn opaque_scheme_keeps_path_and_no_params_split() {
        let p = parse("mailto:a@b.com?subject=hi#x");
        assert_eq!(p.scheme, "mailto");
        assert_eq!(p.path, "a@b.com");
        assert_eq!(p.query, "subject=hi");
        assert_eq!(p.fragment, "x");
    }

    #[test]
    fn semicolon_before_last_slash_is_not_params() {
        let p = parse("https://x.com/a.b;p=1/c");
        assert_eq!(p.path, "/a.b;p=1/c");
        assert_eq!(p.params, "");
    }

    #[test]
    fn leading_whitespace_and_control_characters_are_removed() {
        let p = parse("\thttps://ex\nample.com/tab\r/");
        assert_eq!(p.netloc, "example.com");
        assert_eq!(p.path, "/tab/");
    }

    #[test]
    fn unsplit_adds_authority_only_for_netloc_schemes() {
        assert_eq!(unsplit("https", "", "/a", "", ""), "https:///a");
        assert_eq!(unsplit("https", "", "a", "", ""), "https:a");
        assert_eq!(unsplit("mailto", "", "a@b.com", "", ""), "mailto:a@b.com");
        assert_eq!(
            unsplit("https", "h.com", "/p", "q=1", "f"),
            "https://h.com/p?q=1#f"
        );
    }
}
