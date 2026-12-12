//! Port of `analysis/analyzers/semantic_path_analyzer.py`.

use crate::pyurl::{parse_qs, unquote};
use crate::url_utilities::{get_path_depth, parse_url_components};
use crate::util::{get_str, obj, py_isdigit, Counter};
use anyhow::Result;
use indexmap::IndexMap;
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value};
use std::sync::OnceLock;

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "has", "he", "in", "is", "it",
    "its", "of", "on", "that", "the", "to", "was", "will", "with", "www", "com", "org", "net",
    "html", "htm", "php", "aspx", "jsp", "default", "index", "home", "main", "page", "pages",
    "site", "sites", "web",
];

const SEMANTIC_PATTERNS: &[(&str, &[&str])] = &[
    (
        "educational",
        &[
            "course",
            "class",
            "student",
            "faculty",
            "academic",
            "education",
            "school",
            "university",
            "college",
            "learning",
            "study",
            "degree",
            "program",
            "admission",
        ],
    ),
    (
        "commerce",
        &[
            "shop", "store", "buy", "cart", "checkout", "product", "price", "payment", "order",
            "purchase",
        ],
    ),
    (
        "content",
        &[
            "blog",
            "article",
            "post",
            "news",
            "story",
            "press",
            "release",
            "publication",
        ],
    ),
    (
        "user",
        &[
            "profile",
            "account",
            "user",
            "login",
            "register",
            "signup",
            "dashboard",
            "settings",
        ],
    ),
    (
        "information",
        &[
            "about",
            "info",
            "contact",
            "faq",
            "help",
            "support",
            "guide",
            "documentation",
        ],
    ),
    (
        "media",
        &[
            "image", "video", "gallery", "photo", "media", "download", "file",
        ],
    ),
    (
        "search",
        &["search", "find", "query", "results", "browse", "explore"],
    ),
    (
        "community",
        &[
            "forum",
            "community",
            "discussion",
            "comment",
            "social",
            "share",
        ],
    ),
    (
        "administrative",
        &[
            "admin",
            "manage",
            "dashboard",
            "control",
            "settings",
            "config",
        ],
    ),
    (
        "events",
        &[
            "event",
            "calendar",
            "schedule",
            "date",
            "conference",
            "meeting",
        ],
    ),
];

const ACTION_VERBS: &[(&str, &[&str])] = &[
    ("create", &["create", "new", "add", "insert", "post"]),
    (
        "read",
        &["view", "show", "display", "get", "fetch", "read", "list"],
    ),
    ("update", &["edit", "update", "modify", "change", "revise"]),
    ("delete", &["delete", "remove", "destroy", "cancel"]),
    ("search", &["search", "find", "query", "filter", "browse"]),
    (
        "auth",
        &["login", "logout", "signin", "signout", "register", "signup"],
    ),
];

fn re(p: &'static str, cell: &'static OnceLock<Regex>) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).unwrap())
}

fn re_split() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(r"[/\-_.]", &R)
}
fn re_words() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(r"[a-z]+|[A-Z][a-z]*", &R)
}
fn re_digits() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(r"\d+", &R)
}
fn re_uuid() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        RegexBuilder::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
            .case_insensitive(true)
            .build()
            .unwrap()
    })
}
fn re_date() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(r"\d{4}[-/]\d{2}[-/]\d{2}", &R)
}
fn re_ym() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(r"\d{4}/\d{2}", &R)
}
fn re_long() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        RegexBuilder::new(r"[a-z0-9]{20,}")
            .case_insensitive(true)
            .build()
            .unwrap()
    })
}

#[derive(Default)]
pub struct SemanticPathAnalyzer {
    urls: Vec<String>,
    token_frequency: Counter<String>,
    bigrams: Counter<Vec<String>>,
    trigrams: Counter<Vec<String>>,
    semantic_distribution: Counter<String>,
    action_distribution: Counter<String>,
    path_templates: Counter<String>,
}

pub fn tokenize_path(path: &str) -> Vec<String> {
    let lowered = path.to_lowercase();
    let tokens: Vec<&str> = re_split()
        .split(&lowered)
        .filter(|t| {
            !t.is_empty() && !STOP_WORDS.contains(t) && !py_isdigit(t) && t.chars().count() > 1
        })
        .collect();
    let mut expanded: Vec<String> = Vec::new();
    for token in tokens {
        let parts: Vec<&str> = re_words().find_iter(token).map(|m| m.as_str()).collect();
        if parts.is_empty() {
            expanded.push(token.to_string());
        } else {
            expanded.extend(parts.iter().map(|p| p.to_lowercase()));
        }
    }
    expanded
        .into_iter()
        .filter(|t| !STOP_WORDS.contains(&t.as_str()))
        .collect()
}

pub fn extract_template(path: &str) -> String {
    let t = re_digits().replace_all(path, "{num}").into_owned();
    let t = re_uuid().replace_all(&t, "{uuid}").into_owned();
    let t = re_date().replace_all(&t, "{date}").into_owned();
    let t = re_ym().replace_all(&t, "{year-month}").into_owned();
    re_long().replace_all(&t, "{id}").into_owned()
}

fn grade(score: f64) -> &'static str {
    if score >= 90.0 {
        "A"
    } else if score >= 80.0 {
        "B"
    } else if score >= 70.0 {
        "C"
    } else if score >= 60.0 {
        "D"
    } else {
        "F"
    }
}

fn pct(count: i64, total: usize) -> Value {
    if total > 0 {
        Value::from(count as f64 / total as f64 * 100.0)
    } else {
        Value::from(0)
    }
}

impl SemanticPathAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn analyze(&mut self, data: &[Value]) -> Result<Value> {
        self.urls = data
            .iter()
            .map(|i| get_str(i, "url"))
            .filter(|u| !u.is_empty())
            .map(String::from)
            .collect();
        for item in data {
            self.process_url(item);
        }
        Ok(obj([
            ("vocabulary", self.analyze_vocabulary()),
            ("semantic_categories", self.categorize_semantically()),
            ("action_analysis", self.analyze_actions()),
            ("ngram_analysis", self.analyze_ngrams()),
            ("template_extraction", self.extract_templates()),
            ("parameter_analysis", self.analyze_parameters(data)),
            ("content_type_prediction", self.predict_content_types()),
            ("url_quality", self.assess_url_quality()?),
            ("seo_insights", self.generate_seo_insights()),
        ]))
    }

    fn process_url(&mut self, item: &Value) {
        let url = get_str(item, "url");
        if url.is_empty() {
            return;
        }
        let comps = parse_url_components(url);
        let path = unquote(&comps.path);
        let tokens = tokenize_path(&path);
        for t in &tokens {
            self.token_frequency.add(t.clone());
        }
        if tokens.len() >= 2 {
            for w in tokens.windows(2) {
                self.bigrams.add(w.to_vec());
            }
        }
        if tokens.len() >= 3 {
            for w in tokens.windows(3) {
                self.trigrams.add(w.to_vec());
            }
        }
        for (cat, kws) in SEMANTIC_PATTERNS {
            if tokens.iter().any(|t| kws.iter().any(|k| t.contains(k))) {
                self.semantic_distribution.add(cat.to_string());
            }
        }
        for (act, verbs) in ACTION_VERBS {
            if tokens.iter().any(|t| verbs.iter().any(|v| t.contains(v))) {
                self.action_distribution.add(act.to_string());
            }
        }
        self.path_templates.add(extract_template(&path));
    }

    fn analyze_vocabulary(&self) -> Value {
        let total = self.token_frequency.total();
        let unique = self.token_frequency.len();
        let ttr = if total > 0 {
            unique as f64 / total as f64
        } else {
            0.0
        };
        obj([
            ("total_tokens", total.into()),
            ("unique_tokens", unique.into()),
            ("type_token_ratio", ttr.into()),
            ("top_tokens", self.token_frequency.most_common_obj(Some(50))),
            (
                "vocabulary_diversity",
                (if ttr > 0.5 {
                    "high"
                } else if ttr > 0.3 {
                    "medium"
                } else {
                    "low"
                })
                .into(),
            ),
        ])
    }

    fn categorize_semantically(&self) -> Value {
        let mut m = Map::new();
        for (cat, count) in self.semantic_distribution.iter() {
            m.insert(
                cat.clone(),
                obj([
                    ("count", (*count).into()),
                    ("percentage", pct(*count, self.urls.len())),
                ]),
            );
        }
        if !self.semantic_distribution.is_empty() {
            // max() keeps the first maximal entry
            let mut best: Option<(&String, i64)> = None;
            for (k, v) in self.semantic_distribution.iter() {
                if best.is_none_or(|(_, bv)| *v > bv) {
                    best = Some((k, *v));
                }
            }
            let (k, v) = best.unwrap();
            m.insert(
                "dominant_category".into(),
                obj([("name", k.clone().into()), ("count", v.into())]),
            );
        }
        Value::Object(m)
    }

    fn analyze_actions(&self) -> Value {
        let total = self.action_distribution.total();
        let mut m = Map::new();
        for (a, c) in self.action_distribution.iter() {
            m.insert(
                a.clone(),
                obj([
                    ("count", (*c).into()),
                    (
                        "percentage",
                        if total > 0 {
                            Value::from(*c as f64 / total as f64 * 100.0)
                        } else {
                            0.into()
                        },
                    ),
                ]),
            );
        }
        let g = |k: &str| self.action_distribution.get(&k.to_string());
        m.insert(
            "crud_distribution".into(),
            obj([
                ("create", g("create").into()),
                ("read", g("read").into()),
                ("update", g("update").into()),
                ("delete", g("delete").into()),
            ]),
        );
        Value::Object(m)
    }

    fn analyze_ngrams(&self) -> Value {
        let top = |c: &Counter<Vec<String>>, n: usize| -> Value {
            c.most_common(Some(n))
                .into_iter()
                .map(|(k, v)| obj([(k.join(" ").as_str(), v.into())]))
                .collect::<Vec<_>>()
                .into()
        };
        obj([
            ("top_bigrams", top(&self.bigrams, 20)),
            ("top_trigrams", top(&self.trigrams, 15)),
            ("bigram_diversity", self.bigrams.len().into()),
            ("trigram_diversity", self.trigrams.len().into()),
        ])
    }

    fn extract_templates(&self) -> Value {
        let total = self.urls.len();
        let templates: Vec<Value> = self
            .path_templates
            .most_common(Some(30))
            .into_iter()
            .map(|(t, c)| {
                obj([
                    ("template", t.into()),
                    ("count", c.into()),
                    ("percentage", pct(c, total)),
                ])
            })
            .collect();
        let unique = self.path_templates.len();
        let div = if total > 0 {
            unique as f64 / total as f64
        } else {
            0.0
        };
        obj([
            ("top_templates", templates.into()),
            ("total_unique_templates", unique.into()),
            ("template_diversity", div.into()),
            (
                "diversity_level",
                (if div > 0.7 {
                    "high"
                } else if div > 0.3 {
                    "medium"
                } else {
                    "low"
                })
                .into(),
            ),
        ])
    }

    fn analyze_parameters(&self, data: &[Value]) -> Value {
        let mut names: Counter<String> = Counter::new();
        let mut values: IndexMap<String, Counter<String>> = IndexMap::new();
        let mut parameterized = 0usize;
        for item in data {
            let c = parse_url_components(get_str(item, "url"));
            if c.has_query {
                parameterized += 1;
                for (k, vs) in parse_qs(&c.query, false) {
                    names.add(k.clone());
                    for v in vs {
                        let v100: String = v.chars().take(100).collect();
                        values.entry(k.clone()).or_default().add(v100);
                    }
                }
            }
        }
        let mut common = Map::new();
        for (k, v) in values.iter().take(10) {
            common.insert(k.clone(), v.most_common_obj(Some(10)));
        }
        obj([
            ("total_parameterized_urls", parameterized.into()),
            ("top_parameter_names", names.most_common_obj(Some(20))),
            ("common_parameters", Value::Object(common)),
        ])
    }

    fn predict_content_types(&self) -> Value {
        let rules: [(&str, &[&str]); 8] = [
            ("API Endpoint", &["/api/", "/rest/", "/graphql"]),
            ("Blog/Article", &["/blog/", "/post/", "/article/", "/news/"]),
            ("Product Page", &["/product/", "/item/", "/shop/"]),
            ("User Profile", &["/user/", "/profile/", "/account/"]),
            ("Admin Page", &["/admin/", "/dashboard/", "/manage/"]),
            ("Search Results", &["/search", "/results", "/find"]),
            ("Category/Archive", &["/category/", "/tag/", "/archive/"]),
            ("Information Page", &["/about", "/contact", "/faq", "/help"]),
        ];
        let mut preds: Counter<String> = Counter::new();
        for url in &self.urls {
            let lower = url.to_lowercase();
            let mut label = "General Content";
            for (name, pats) in &rules {
                if pats.iter().any(|p| lower.contains(p)) {
                    label = name;
                    break;
                }
            }
            preds.add(label.to_string());
        }
        let total = self.urls.len();
        let mut m = Map::new();
        for (k, c) in preds.iter() {
            m.insert(
                k.clone(),
                obj([("count", (*c).into()), ("percentage", pct(*c, total))]),
            );
        }
        Value::Object(m)
    }

    fn assess_url_quality(&self) -> Result<Value> {
        let (mut too_long, mut too_short, mut optimal_len) = (0i64, 0i64, 0i64);
        let (mut nums, mut unders, mut upper) = (0i64, 0i64, 0i64);
        let (mut too_deep, mut optimal_depth, mut kw) = (0i64, 0i64, 0i64);
        for url in &self.urls {
            let n = url.chars().count();
            let comps = parse_url_components(url);
            let path = &comps.path;
            if n > 100 {
                too_long += 1;
            } else if n < 20 {
                too_short += 1;
            } else {
                optimal_len += 1;
            }
            if re_digits().is_match(path) {
                nums += 1;
            }
            if path.contains('_') {
                unders += 1;
            }
            if path.chars().any(|c| c.is_ascii_uppercase()) {
                upper += 1;
            }
            let depth = get_path_depth(url)?;
            if depth > 5 {
                too_deep += 1;
            } else if (2..=4).contains(&depth) {
                optimal_depth += 1;
            }
            if tokenize_path(path).len() >= 2 {
                kw += 1;
            }
        }
        let total = self.urls.len();
        let score = if total > 0 {
            let t = total as f64;
            (optimal_len as f64 / t) * 30.0
                + (optimal_depth as f64 / t) * 30.0
                + (kw as f64 / t) * 40.0
        } else {
            0.0
        };
        Ok(obj([
            (
                "metrics",
                obj([
                    ("too_long", too_long.into()),
                    ("too_short", too_short.into()),
                    ("optimal_length", optimal_len.into()),
                    ("has_numbers", nums.into()),
                    ("has_underscores", unders.into()),
                    ("has_uppercase", upper.into()),
                    ("too_deep", too_deep.into()),
                    ("optimal_depth", optimal_depth.into()),
                    ("keyword_rich", kw.into()),
                ]),
            ),
            ("quality_score", score.into()),
            ("quality_grade", grade(score).into()),
        ]))
    }

    fn generate_seo_insights(&self) -> Value {
        let mut recs: Vec<String> = vec![];
        let mut issues: Vec<String> = vec![];
        let mut strengths: Vec<String> = vec![];
        let top = self.token_frequency.most_common(Some(10));
        if let Some((k, c)) = top.first() {
            strengths.push(format!("Top keyword: '{k}' appears {c} times"));
        }
        let avg = if self.urls.is_empty() {
            0.0
        } else {
            self.urls.iter().map(|u| u.chars().count()).sum::<usize>() as f64
                / self.urls.len() as f64
        };
        if avg > 100.0 {
            issues.push("URLs are too long on average. Recommend shortening.".into());
            recs.push("Keep URLs under 100 characters for better SEO".into());
        }
        if let Some((_, c)) = top.first() {
            if (*c as f64) > self.urls.len() as f64 * 0.5 {
                issues.push("Possible keyword stuffing detected".into());
            }
        }
        let div = if self.urls.is_empty() {
            0.0
        } else {
            self.path_templates.len() as f64 / self.urls.len() as f64
        };
        if div < 0.1 {
            issues.push("Low URL diversity - too many similar URLs".into());
        } else {
            strengths.push("Good URL diversity".into());
        }
        obj([
            ("recommendations", recs.into()),
            ("issues", issues.into()),
            ("strengths", strengths.into()),
        ])
    }
}

pub fn execute(data: &[Value]) -> Result<Value> {
    SemanticPathAnalyzer::new().analyze(data)
}

pub fn format_summary(results: &Value) -> String {
    let mut s = String::from("Semantic path analysis summary\n");
    let v = &results["vocabulary"];
    s += &format!(
        "Total Tokens: {}\nUnique Tokens: {}\n",
        v["total_tokens"], v["unique_tokens"]
    );
    s += &format!(
        "Diversity: {}\n",
        v["vocabulary_diversity"]
            .as_str()
            .unwrap_or("")
            .to_uppercase()
    );
    if let Some(d) = results["semantic_categories"].get("dominant_category") {
        s += &format!(
            "Dominant Category: {} ({} pages)\n",
            d["name"].as_str().unwrap_or("").to_uppercase(),
            d["count"]
        );
    }
    s += "Top content types:\n";
    if let Some(c) = results["content_type_prediction"].as_object() {
        let mut items: Vec<(&String, &Value)> = c.iter().collect();
        items.sort_by(|a, b| b.1["count"].as_i64().cmp(&a.1["count"].as_i64()));
        for (k, d) in items.into_iter().take(3) {
            s += &format!("{}: {:.1}%\n", k, d["percentage"].as_f64().unwrap_or(0.0));
        }
    }
    let q = &results["url_quality"];
    s += &format!(
        "URL Quality Score: {:.1}/100 (Grade: {})\n",
        q["quality_score"].as_f64().unwrap_or(0.0),
        q["quality_grade"].as_str().unwrap_or("")
    );
    s
}
