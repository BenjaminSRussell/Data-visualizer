//! Port of `tldextract.extract` (ICANN suffixes only, bundled snapshot, no network).

use std::collections::HashMap;
use std::sync::OnceLock;

const SUFFIXES: &str = include_str!("../data/icann_suffixes.txt");

#[derive(Default)]
struct Trie {
    matches: HashMap<String, Trie>,
    end: bool,
}

fn trie() -> &'static Trie {
    static T: OnceLock<Trie> = OnceLock::new();
    T.get_or_init(|| {
        let mut root = Trie::default();
        for line in SUFFIXES.lines() {
            let mut node = &mut root;
            for label in line.split('.').rev() {
                node = node.matches.entry(label.to_string()).or_default();
            }
            node.end = true;
        }
        root
    })
}

/// `tldextract.ExtractResult` (the fields the analyzers use).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Extracted {
    pub subdomain: String,
    pub domain: String,
    pub suffix: String,
}

impl Extracted {
    /// `registered_domain` / `top_domain_under_public_suffix`.
    pub fn registered_domain(&self) -> String {
        if !self.suffix.is_empty() && !self.domain.is_empty() {
            format!("{}.{}", self.domain, self.suffix)
        } else {
            String::new()
        }
    }
    /// `fqdn`.
    pub fn fqdn(&self) -> String {
        if !self.suffix.is_empty() && !self.domain.is_empty() {
            [
                self.subdomain.as_str(),
                self.domain.as_str(),
                self.suffix.as_str(),
            ]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(".")
        } else {
            String::new()
        }
    }
}

fn decode_label(label: &str) -> String {
    let lowered = label.to_lowercase();
    if lowered.starts_with("xn--") {
        let (decoded, res) = idna::domain_to_unicode(&lowered);
        if res.is_ok() {
            return decoded;
        }
    }
    lowered
}

fn suffix_index(labels: &[&str]) -> Option<usize> {
    let mut node = trie();
    let n = labels.len();
    let mut suffix_idx = n;
    let mut label_idx = n;
    for label in labels.iter().rev() {
        let decoded = decode_label(label);
        if let Some(next) = node.matches.get(&decoded) {
            label_idx -= 1;
            node = next;
            if node.end {
                suffix_idx = label_idx;
            }
            continue;
        }
        if node.matches.contains_key("*") {
            let exception = node.matches.contains_key(&format!("!{decoded}"));
            return Some(if exception {
                label_idx
            } else {
                label_idx.saturating_sub(1)
            });
        }
        break;
    }
    if suffix_idx == n {
        None
    } else {
        Some(suffix_idx)
    }
}

fn host_from_authority(authority: &str) -> String {
    let after = authority.rsplit_once('@').map(|x| x.1).unwrap_or(authority);
    if after.starts_with('[') {
        if let Some((h, _)) = after.split_once(']') {
            return format!("{h}]");
        }
    }
    let host = after.split(':').next().unwrap_or("").trim();
    host.trim_end_matches(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
        .to_string()
}

fn schemeless(url: &str) -> &str {
    match url.find("//") {
        Some(0) => &url[2..],
        Some(i) if i >= 2 => {
            let before = &url[..i - 1];
            if url.as_bytes()[i - 1] == b':'
                && before
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            {
                &url[i + 2..]
            } else {
                url
            }
        }
        _ => url,
    }
}

/// `tldextract.extract(url)` (`lenient_netloc` + suffix lookup).
pub fn extract(url: &str) -> Extracted {
    let rest = schemeless(url);
    let authority = rest.split('/').next().unwrap_or("");
    let authority = authority.split('?').next().unwrap_or("");
    let authority = authority.split('#').next().unwrap_or("");
    let netloc = host_from_authority(authority);
    extract_netloc(&netloc)
}

fn looks_like_ip(s: &str) -> bool {
    if !s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars().all(|c| c.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
                && p.parse::<u32>().is_ok_and(|n| n <= 255)
        })
}

fn extract_netloc(netloc: &str) -> Extracted {
    let netloc: String = netloc
        .chars()
        .map(|c| {
            if matches!(c, '\u{3002}' | '\u{ff0e}' | '\u{ff61}') {
                '.'
            } else {
                c
            }
        })
        .collect();
    if netloc.len() >= 4
        && netloc.starts_with('[')
        && netloc.ends_with(']')
        && netloc[1..netloc.len() - 1]
            .parse::<std::net::Ipv6Addr>()
            .is_ok()
    {
        return Extracted {
            subdomain: String::new(),
            domain: netloc,
            suffix: String::new(),
        };
    }
    let labels: Vec<&str> = netloc.split('.').collect();
    match suffix_index(&labels) {
        None => {
            if labels.len() == 4 && looks_like_ip(&netloc) {
                return Extracted {
                    subdomain: String::new(),
                    domain: netloc,
                    suffix: String::new(),
                };
            }
            Extracted {
                subdomain: labels[..labels.len() - 1].join("."),
                domain: labels[labels.len() - 1].to_string(),
                suffix: String::new(),
            }
        }
        Some(idx) => Extracted {
            subdomain: if idx >= 2 {
                labels[..idx - 1].join(".")
            } else {
                String::new()
            },
            domain: if idx > 0 {
                labels[idx - 1].to_string()
            } else {
                String::new()
            },
            suffix: labels[idx..].join("."),
        },
    }
}
