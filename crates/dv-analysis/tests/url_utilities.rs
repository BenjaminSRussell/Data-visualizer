//! Port of tests/unit/test_url_utilities.py (plus the `sample_urls_*` fixtures of tests/conftest.py).
use dv_analysis::url_utilities::*;

fn levels(prefix: &str, n: usize) -> String {
    (0..n)
        .map(|i| format!("{prefix}{i}"))
        .collect::<Vec<_>>()
        .join("/")
}

fn sample_urls_normal() -> Vec<String> {
    [
        "https://example.com/",
        "https://example.com/about",
        "https://example.com/products",
        "https://example.com/blog/2023/post-1",
        "https://example.com/blog/2023/post-2",
        "https://example.com/blog/2024/post-1",
        "https://example.com/products/category/electronics",
        "https://example.com/products/category/books",
        "https://www.subdomain.example.com/page",
        "https://example.com/user/profile?id=123",
        "https://example.com/search?q=test&page=1",
        "https://example.com/page#section",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn sample_urls_pathological() -> Vec<(&'static str, Vec<String>)> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    vec![
        (
            "extreme_depth",
            vec![
                format!("https://example.com/{}", levels("level", 50)),
                format!("https://example.com/{}", levels("l", 100)),
            ],
        ),
        (
            "extreme_length",
            vec![
                format!("https://example.com/{}", "a".repeat(1000)),
                format!("https://example.com/path/{}", "x".repeat(10000)),
                format!(
                    "https://example.com/page?{}",
                    (0..500).map(|i| format!("param{i}=value{i}")).collect::<Vec<_>>().join("&")
                ),
            ],
        ),
        (
            "malformed_encoding",
            s(&[
                "https://example.com/%XX%YY/path",
                "https://example.com/%ZZ/page",
                "https://example.com/path%",
                "https://example.com/%2525/path",
            ]),
        ),
        (
            "recursive_params",
            s(&[
                "https://example.com/page?next=/page?next=/page",
                "https://example.com/redirect?url=https://example.com/redirect?url=https://example.com",
            ]),
        ),
        (
            "path_traversal",
            s(&[
                "https://example.com/../../../../etc/passwd",
                "https://example.com/..%2F..%2F..%2Fetc%2Fpasswd",
                "https://example.com/./././page",
                "https://example.com/dir/../../../etc/passwd",
            ]),
        ),
        (
            "mixed_encoding",
            s(&[
                "https://example.com/café/page",
                "https://example.com/日本語/ページ",
                "https://example.com/emoji//page",
                "https://example.com/𝕌𝕟𝕚𝕔𝕠𝕕𝕖/page",
                "https://example.com/Ωμέγα/page",
            ]),
        ),
        (
            "protocol_confusion",
            s(&[
                "javascript:alert(1)//https://example.com",
                "data:text/html,<script>alert(1)</script>",
                "file:///etc/passwd",
                "ftp://example.com/file",
            ]),
        ),
        (
            "punycode_domains",
            s(&[
                "https://xn--bcher-kva.example/page",
                "https://xn--e1afmkfd.xn--p1ai/page",
                "https://xn--bcher-kva.example/page#fragment",
            ]),
        ),
        (
            "fragment_bombs",
            vec![
                format!("https://example.com#{}", "A".repeat(10000)),
                format!("https://example.com/page#{}", levels("section", 1000)),
            ],
        ),
        (
            "special_characters",
            s(&[
                "https://example.com/\x00/page",
                "https://example.com/page\x01\x02\x03",
                "https://example.com/path with spaces",
                "https://example.com/path|with|pipes",
                "https://example.com/path<with>brackets",
            ]),
        ),
        (
            "edge_cases",
            s(&[
                "",
                "https://",
                "https:///path",
                "https://example.com//double//slash",
                "#fragment",
                "/#fragment",
                "https://example.com:99999/page",
                "https://example.com:0/page",
                "https://user:pass@example.com/page",
                "https://user:pass@example.com:8080/page",
            ]),
        ),
    ]
}

// ---- TestExtremeDepth ----

#[test]
fn depth_50_levels() {
    let url = format!("https://example.com/{}", levels("level", 50));
    assert_eq!(get_path_depth(&url).unwrap(), 50);
}

#[test]
fn depth_100_levels() {
    let url = format!("https://example.com/{}", levels("l", 100));
    assert_eq!(get_path_depth(&url).unwrap(), 100);
}

#[test]
fn depth_performance_regression() {
    // Linear-time check: compare 1000-deep with 100-deep over repeated runs.
    let mut times = vec![];
    for n in [100, 500, 1000] {
        let url = format!("https://example.com/{}", levels("l", n));
        let start = std::time::Instant::now();
        for _ in 0..100 {
            std::hint::black_box(get_path_depth(&url).unwrap());
        }
        times.push(start.elapsed().as_secs_f64() / 100.0);
    }
    let ratio = times[2] / times[0].max(1e-9);
    assert!(
        ratio < 40.0,
        "Performance regression detected: ratio={ratio}"
    );
}

#[test]
fn parse_components_extreme_depth() {
    let url = format!("https://example.com/{}", levels("level", 50));
    let c = parse_url_components(&url);
    assert_eq!(c.path_depth, 50);
    assert_eq!(c.path_segments.len(), 50);
    assert_eq!(c.scheme, "https");
    assert_eq!(c.netloc, "example.com");
}

#[test]
fn extract_path_segments_extreme_depth() {
    let url = format!("https://example.com/{}", levels("seg", 100));
    let s = extract_path_segments(&url).unwrap();
    assert_eq!(s.len(), 100);
    assert_eq!(s[0], "seg0");
    assert_eq!(s[99], "seg99");
}

// ---- TestExtremeLength ----

#[test]
fn length_1000_chars_path() {
    let c = parse_url_components(&format!("https://example.com/{}", "a".repeat(1000)));
    assert_eq!(c.scheme, "https");
    assert_eq!(c.path.len(), 1001);
}

#[test]
fn length_10000_chars_path() {
    let url = format!("https://example.com/path/{}", "x".repeat(10000));
    assert_eq!(get_path_length(&url).unwrap(), 10006);
}

#[test]
fn length_massive_query_string() {
    let q = (0..500)
        .map(|i| format!("param{i}=value{i}"))
        .collect::<Vec<_>>()
        .join("&");
    assert_eq!(
        get_query_param_count(&format!("https://example.com/page?{q}")).unwrap(),
        500
    );
}

#[test]
fn length_affects_depth_calculation() {
    let seg = "x".repeat(1000);
    let url = format!("https://example.com/{}", vec![seg; 5].join("/"));
    assert_eq!(get_path_depth(&url).unwrap(), 5);
}

#[test]
fn base_url_with_long_domain() {
    let url = format!("https://{}example.com/path", "subdomain.".repeat(20));
    let base = get_base_url(&url).unwrap();
    assert!(base.starts_with("https://"));
    assert!(base.contains("example.com"));
}

// ---- TestMalformedEncoding ----

#[test]
fn invalid_percent_encoding_xx() {
    let c = parse_url_components("https://example.com/%XX%YY/path");
    assert_eq!(c.scheme, "https");
}

#[test]
fn invalid_percent_encoding_zz() {
    assert!(get_path_depth("https://example.com/%ZZ/page").is_ok());
}

#[test]
fn incomplete_percent_encoding() {
    assert!(extract_path_segments("https://example.com/path%").is_ok());
}

#[test]
fn double_encoding() {
    assert!(parse_url_components("https://example.com/%2525/path").path_depth >= 1);
}

#[test]
fn fragment_with_invalid_encoding() {
    assert!(extract_fragment("https://example.com/page#%XX%YY").is_ok());
}

// ---- TestRecursiveParameters ----

#[test]
fn recursive_query_params() {
    assert!(get_query_param_count("https://example.com/page?next=/page?next=/page").unwrap() >= 1);
}

#[test]
fn nested_redirect_urls() {
    let c = parse_url_components(
        "https://example.com/redirect?url=https://example.com/redirect?url=https://example.com",
    );
    assert_eq!(c.scheme, "https");
    assert!(c.has_query);
}

#[test]
fn depth_not_fooled_by_query_params() {
    assert_eq!(
        get_path_depth("https://example.com/page?next=/a/b/c/d").unwrap(),
        1
    );
}

// ---- TestPathTraversal ----

#[test]
fn path_traversal_basic() {
    let c = parse_url_components("https://example.com/../../../../etc/passwd");
    assert_eq!(c.scheme, "https");
}

#[test]
fn path_traversal_encoded() {
    assert!(get_path_depth("https://example.com/..%2F..%2F..%2Fetc%2Fpasswd").is_ok());
}

#[test]
fn path_traversal_mixed_dots() {
    assert!(extract_path_segments("https://example.com/./././page").is_ok());
}

#[test]
fn path_traversal_depth_calculation() {
    assert!(get_path_depth("https://example.com/dir/../../../etc/passwd").is_ok());
}

// ---- TestMixedEncoding ----

#[test]
fn utf8_encoding_cafe() {
    assert!(parse_url_components("https://example.com/café/page").path_depth >= 1);
}

#[test]
fn japanese_characters() {
    assert_eq!(
        get_path_depth("https://example.com/日本語/ページ").unwrap(),
        2
    );
}

#[test]
fn double_slash_path_segments() {
    assert_eq!(
        extract_path_segments("https://example.com/emoji//page").unwrap(),
        vec!["emoji", "page"]
    );
}

#[test]
fn unicode_math_symbols() {
    assert_eq!(
        parse_url_components("https://example.com/𝕌𝕟𝕚𝕔𝕠𝕕𝕖/page").path_depth,
        2
    );
}

#[test]
fn greek_characters() {
    assert_eq!(get_path_depth("https://example.com/Ωμέγα/page").unwrap(), 2);
}

// ---- TestProtocolConfusion ----

#[test]
fn javascript_protocol() {
    assert_eq!(
        parse_url_components("javascript:alert(1)//https://example.com").scheme,
        "javascript"
    );
}

#[test]
fn data_protocol() {
    assert_eq!(
        parse_url_components("data:text/html,<script>alert(1)</script>").scheme,
        "data"
    );
}

#[test]
fn file_protocol() {
    assert_eq!(parse_url_components("file:///etc/passwd").scheme, "file");
}

#[test]
fn ftp_protocol() {
    assert!(get_base_url("ftp://example.com/file")
        .unwrap()
        .starts_with("ftp://"));
}

// ---- TestPunycodeDomains ----

#[test]
fn punycode_domain_basic() {
    let c = parse_url_components("https://xn--bcher-kva.example/page");
    assert_eq!(c.scheme, "https");
    assert!(c.netloc.contains("xn--bcher-kva"));
}

#[test]
fn punycode_domain_russian() {
    assert!(get_base_url("https://xn--e1afmkfd.xn--p1ai/page")
        .unwrap()
        .contains("xn--e1afmkfd"));
}

#[test]
fn punycode_with_fragment() {
    assert_eq!(
        extract_fragment("https://xn--bcher-kva.example/page#fragment")
            .unwrap()
            .as_deref(),
        Some("fragment")
    );
}

// ---- TestFragmentBombs ----

#[test]
fn fragment_10000_chars() {
    let f = extract_fragment(&format!("https://example.com#{}", "A".repeat(10000)))
        .unwrap()
        .unwrap();
    assert_eq!(f.len(), 10000);
}

#[test]
fn fragment_nested_paths() {
    let url = format!("https://example.com/page#{}", levels("section", 1000));
    let f = extract_fragment(&url).unwrap().unwrap();
    assert!(f.contains("section0"));
    assert!(f.contains("section999"));
}

#[test]
fn classify_fragment_with_massive_input() {
    let c = classify_fragment(&"A".repeat(10000));
    assert!(["anchor", "route", "other"].contains(&c));
}

// ---- TestSpecialCharacters ----

#[test]
fn null_byte_in_path() {
    let _ = parse_url_components("https://example.com/\x00/page");
}

#[test]
fn control_characters() {
    assert!(get_path_depth("https://example.com/page\x01\x02\x03").is_ok());
}

#[test]
fn spaces_in_path() {
    let s = extract_path_segments("https://example.com/path with spaces").unwrap();
    assert_eq!(s.len(), 1);
    assert!(s[0].contains("space"));
}

#[test]
fn pipes_in_path() {
    let _ = parse_url_components("https://example.com/path|with|pipes");
}

#[test]
fn brackets_in_path() {
    assert!(get_path_depth("https://example.com/path<with>brackets").is_ok());
}

// ---- TestEdgeCases ----

#[test]
fn empty_string() {
    assert_eq!(parse_url_components("").scheme, "");
}

#[test]
fn just_protocol() {
    assert_eq!(get_path_depth("https://").unwrap(), 0);
}

#[test]
fn triple_slash_path() {
    let _ = parse_url_components("https:///path");
}

#[test]
fn double_slash_in_path() {
    assert!(extract_path_segments("https://example.com//double//slash").is_ok());
}

#[test]
fn only_fragment() {
    let _ = parse_url_components("#fragment");
}

#[test]
fn slash_fragment() {
    assert_eq!(
        extract_fragment("/#fragment").unwrap().as_deref(),
        Some("fragment")
    );
}

#[test]
fn invalid_port_99999() {
    assert_eq!(
        parse_url_components("https://example.com:99999/page").port,
        None
    );
}

#[test]
fn port_zero() {
    assert_eq!(
        parse_url_components("https://example.com:0/page").port,
        Some(0)
    );
}

#[test]
fn credentials_in_url() {
    let c = parse_url_components("https://user:pass@example.com/page");
    assert_eq!(c.username.as_deref(), Some("user"));
    assert_eq!(c.password.as_deref(), Some("pass"));
    assert!(c.has_auth);
}

#[test]
fn credentials_with_port() {
    let c = parse_url_components("https://user:pass@example.com:8080/page");
    assert_eq!(c.username.as_deref(), Some("user"));
    assert_eq!(c.port, Some(8080));
}

// ---- TestFunctionIntegration ----

#[test]
fn is_same_domain_with_ports() {
    assert!(is_same_domain(
        "https://example.com:8080/page",
        "https://example.com:9090/other"
    ));
}

#[test]
fn is_internal_link_with_subdomains() {
    let source = "https://www.example.com/page";
    assert!(is_internal_link(source, "https://www.example.com/other"));
    assert!(!is_internal_link(
        source,
        "https://api.example.com/endpoint"
    ));
}

#[test]
fn resolve_link_with_pathological_source() {
    let source = format!("https://example.com/{}", levels("level", 50));
    let r = resolve_link("../page", &source, None).unwrap().unwrap();
    assert!(r.starts_with("https://example.com"));
}

#[test]
fn count_fragments_with_mixed_urls() {
    let mut urls = sample_urls_normal();
    let bombs = sample_urls_pathological()
        .into_iter()
        .find(|(k, _)| *k == "fragment_bombs")
        .unwrap()
        .1;
    urls.push(bombs[0].clone());
    let r = count_fragments(&urls).unwrap();
    assert!(r["total_urls"].as_i64().unwrap() > 0);
    assert!(r["urls_with_fragments"].as_i64().unwrap() >= 0);
    assert!(r["fragment_percentage"].as_f64().unwrap() >= 0.0);
}

#[test]
fn get_depth_distribution_with_extreme_depths() {
    let urls = vec![
        "https://example.com/a".to_string(),
        "https://example.com/a/b".to_string(),
        format!("https://example.com/{}", levels("l", 100)),
    ];
    let d = get_depth_distribution(&urls).unwrap();
    assert_eq!(d["min"].as_i64().unwrap(), 1);
    assert_eq!(d["max"].as_i64().unwrap(), 100);
    assert!(d["average"].as_f64().unwrap() > 1.0);
}

#[test]
fn extract_file_extension_path_traversal() {
    assert_eq!(
        extract_file_extension("https://example.com/../../../../etc/passwd.txt")
            .unwrap()
            .as_deref(),
        Some("txt")
    );
}

#[test]
fn extract_file_extension_multiple_dots() {
    assert_eq!(
        extract_file_extension("https://example.com/file.tar.gz")
            .unwrap()
            .as_deref(),
        Some("gz")
    );
}

// ---- TestStressBatch ----

#[test]
fn batch_1000_extreme_depth_urls() {
    let url = format!("https://example.com/{}", levels("l", 50));
    let depths: Vec<usize> = (0..1000).map(|_| get_path_depth(&url).unwrap()).collect();
    assert_eq!(depths.len(), 1000);
    assert!(depths.iter().all(|d| *d == 50));
}

#[test]
fn batch_mixed_pathological_urls() {
    let mut n = 0;
    for (_, urls) in sample_urls_pathological() {
        for u in urls {
            let _ = parse_url_components(&u);
            n += 1;
        }
    }
    assert!(n > 0);
}

// ---- TestKnownBugs ----

#[test]
fn query_param_count_with_ampersand_in_value() {
    assert_eq!(
        get_query_param_count("https://example.com/page?q=a%26b&other=value").unwrap(),
        2
    );
}

#[test]
fn fragment_route_classification() {
    assert_eq!(classify_fragment("/app/dashboard"), "route");
    assert_eq!(classify_fragment("#/app/dashboard"), "route");
    assert_eq!(classify_fragment("section-1"), "anchor");
    assert_eq!(classify_fragment("top"), "anchor");
}

#[test]
fn resolve_link_fragment_only() {
    assert_eq!(
        resolve_link("#section", "https://example.com/page", None).unwrap(),
        None
    );
}

#[test]
fn resolve_link_protocol_relative() {
    assert_eq!(
        resolve_link(
            "//cdn.example.com/resource",
            "https://example.com/page",
            None
        )
        .unwrap()
        .as_deref(),
        Some("https://cdn.example.com/resource")
    );
}
