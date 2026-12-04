//! Port of `URLNormalizer` from `analysis/url_normalizer.py`: URL normalization,
//! SHA-256 hashing, and batch de-duplication with metadata merging.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::record::UrlRecord;
use crate::url;

/// Counters kept by [`UrlNormalizer`]. `fragments_removed` and `duplicates_merged`
/// accumulate across calls, the other three are reset on every batch, as in Python.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizationStats {
    pub total_input: usize,
    pub total_output: usize,
    pub fragments_removed: usize,
    pub duplicates_merged: usize,
    pub urls_cleaned: usize,
}

/// Stateful normalizer; holds running statistics like the Python class.
#[derive(Debug, Clone, Default)]
pub struct UrlNormalizer {
    stats: NormalizationStats,
}

impl UrlNormalizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current statistics (Python `get_stats`).
    pub fn stats(&self) -> &NormalizationStats {
        &self.stats
    }

    /// Normalize a batch, merging records whose normalized URLs are equal.
    ///
    /// Output order follows first appearance of each normalized URL.
    pub fn normalize_batch(
        &mut self,
        records: Vec<UrlRecord>,
        remove_fragments: bool,
        merge_metadata: bool,
    ) -> Vec<UrlRecord> {
        self.stats.total_input = records.len();

        let mut position: HashMap<String, usize> = HashMap::new();
        let mut groups: Vec<(String, Vec<UrlRecord>)> = Vec::new();
        for record in records {
            let normalized = normalize_url(&record.url, remove_fragments, false);
            match position.get(&normalized) {
                Some(&index) => groups[index].1.push(record),
                None => {
                    position.insert(normalized.clone(), groups.len());
                    groups.push((normalized, vec![record]));
                }
            }
        }

        let mut output = Vec::with_capacity(groups.len());
        for (normalized, items) in groups {
            let merged_fragment = url::parse(&normalized).fragment;
            let first_fragment = url::parse(&items[0].url).fragment;

            let merged = if items.len() == 1 {
                let mut single = items.into_iter().next().expect("group is non-empty");
                single.url = normalized.clone();
                single.url_hash = Some(url_hash(&normalized));
                single
            } else {
                self.stats.duplicates_merged += items.len() - 1;
                merge_duplicates(&normalized, &items, merge_metadata)
            };

            if merged_fragment != first_fragment {
                self.stats.fragments_removed += 1;
            }
            output.push(merged);
        }

        self.stats.total_output = output.len();
        self.stats.urls_cleaned = output.len();
        output
    }
}

/// Normalize a URL (Python `normalize_url`).
///
/// A missing scheme defaults to `https`; the scheme and host are lowercased; trailing
/// slashes are stripped from non-root paths; `;params` are dropped, as in Python.
pub fn normalize_url(input: &str, remove_fragment: bool, remove_query: bool) -> String {
    let parsed = url::parse(input);

    let scheme = if parsed.scheme.is_empty() {
        "https".to_string()
    } else {
        parsed.scheme.to_ascii_lowercase()
    };
    let netloc = parsed.netloc.to_lowercase();

    let mut path = parsed.path;
    if path != "/" && path.ends_with('/') {
        path = path.trim_end_matches('/').to_string();
    }

    let fragment = if remove_fragment {
        ""
    } else {
        parsed.fragment.as_str()
    };
    let query = if remove_query {
        ""
    } else {
        parsed.query.as_str()
    };

    url::unsplit(&scheme, &netloc, &path, query, fragment)
}

/// SHA-256 hex digest of `normalize_url(input, remove_fragment=true, remove_query=false)`
/// (Python `get_url_hash`).
pub fn url_hash(input: &str) -> String {
    let normalized = normalize_url(input, true, false);
    format!("{:x}", Sha256::digest(normalized.as_bytes()))
}

/// Index of the preferred entry. Ties keep the first entry, like Python's `max`.
fn best_index(duplicates: &[UrlRecord]) -> usize {
    let mut best = 0;
    let mut best_key = preference(&duplicates[0]);
    for (index, record) in duplicates.iter().enumerate().skip(1) {
        let key = preference(record);
        if key > best_key {
            best = index;
            best_key = key;
        }
    }
    best
}

fn preference(record: &UrlRecord) -> (bool, bool, usize, i64) {
    (
        record
            .content_type
            .as_deref()
            .is_some_and(|s| !s.is_empty()),
        record.title.as_deref().is_some_and(|s| !s.is_empty()),
        record.links.as_ref().map_or(0, Vec::len),
        -record.depth.unwrap_or(999),
    )
}

fn merge_duplicates(normalized: &str, duplicates: &[UrlRecord], merge_metadata: bool) -> UrlRecord {
    let mut merged = duplicates[best_index(duplicates)].clone();
    merged.url = normalized.to_string();
    merged.url_hash = Some(url_hash(normalized));

    if merge_metadata {
        let fragments: BTreeSet<String> = duplicates
            .iter()
            .map(|d| url::parse(&d.url).fragment)
            .filter(|f| !f.is_empty())
            .collect();
        if !fragments.is_empty() {
            merged.fragments = Some(fragments.into_iter().collect());
        }

        let links: BTreeSet<String> = duplicates
            .iter()
            .flat_map(|d| d.links.iter().flatten())
            .cloned()
            .collect();
        merged.links = Some(links.into_iter().collect());

        let earliest = duplicates
            .iter()
            .filter_map(|d| d.discovered_at.as_deref())
            .filter(|s| !s.is_empty())
            .min();
        if let Some(earliest) = earliest {
            merged.discovered_at = Some(earliest.to_string());
        }

        merged.merged_count = Some(duplicates.len());
        merged.source_urls = Some(duplicates.iter().map(|d| d.url.clone()).collect());
    }

    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercases_host_strips_fragment_and_trailing_slash() {
        assert_eq!(
            normalize_url("HTTPS://Example.COM/a/b/#frag", true, false),
            "https://example.com/a/b"
        );
    }

    #[test]
    fn keeps_root_slash_and_fragment_when_asked() {
        assert_eq!(
            normalize_url("https://example.com/", true, false),
            "https://example.com/"
        );
        assert_eq!(
            normalize_url("https://example.com/a/?x=1#top", false, false),
            "https://example.com/a?x=1#top"
        );
    }

    #[test]
    fn removes_query_when_asked() {
        assert_eq!(
            normalize_url("https://e.com/a?b=1", true, true),
            "https://e.com/a"
        );
    }

    #[test]
    fn missing_scheme_defaults_to_https_with_python_compatible_output() {
        assert_eq!(
            normalize_url("example.com/x/", true, false),
            "https:example.com/x"
        );
    }

    #[test]
    fn hash_is_sha256_of_normalized_form() {
        let expected = format!("{:x}", Sha256::digest(b"https://example.com/a"));
        assert_eq!(url_hash("https://example.com/a/#f"), expected);
    }

    #[test]
    fn batch_merges_duplicates_and_keeps_first_appearance_order() {
        let mut first = UrlRecord::new("https://a.com/x#one");
        first.depth = Some(2);
        first.links = Some(vec!["l1".into(), "l2".into()]);
        first.discovered_at = Some("2026-01-03".into());

        let mut second = UrlRecord::new("https://a.com/x#two");
        second.content_type = Some("text/html".into());
        second.depth = Some(1);
        second.links = Some(vec!["l2".into(), "l3".into()]);
        second.discovered_at = Some("2026-01-01".into());

        let other = UrlRecord::new("https://b.com/y");

        let mut normalizer = UrlNormalizer::new();
        let out = normalizer.normalize_batch(vec![first, other, second], true, true);

        assert_eq!(out.len(), 2);
        assert_eq!(out[0].url, "https://a.com/x");
        assert_eq!(out[0].content_type.as_deref(), Some("text/html"));
        assert_eq!(out[0].discovered_at.as_deref(), Some("2026-01-01"));
        assert_eq!(
            out[0].links.as_deref(),
            Some(&["l1".to_string(), "l2".into(), "l3".into()][..])
        );
        assert_eq!(
            out[0].fragments.as_deref(),
            Some(&["one".to_string(), "two".into()][..])
        );
        assert_eq!(out[0].merged_count, Some(2));
        assert_eq!(out[1].url, "https://b.com/y");
        assert_eq!(normalizer.stats().total_input, 3);
        assert_eq!(normalizer.stats().total_output, 2);
        assert_eq!(normalizer.stats().duplicates_merged, 1);
        assert_eq!(normalizer.stats().fragments_removed, 1);
    }

    #[test]
    fn ties_keep_the_first_record() {
        let mut a = UrlRecord::new("https://t.com/a#f");
        a.title = Some("first".into());
        let mut b = UrlRecord::new("https://t.com/a#g");
        b.title = Some("second".into());

        let out = UrlNormalizer::new().normalize_batch(vec![a, b], true, false);
        assert_eq!(out[0].title.as_deref(), Some("first"));
        assert_eq!(out[0].merged_count, None);
    }
}
