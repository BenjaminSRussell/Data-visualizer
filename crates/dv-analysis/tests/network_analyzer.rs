//! Port of tests/unit/test_network_analyzer.py (with the graph fixtures of tests/conftest.py).
use dv_analysis::analyzers::network_analyzer::NetworkAnalyzer;
use serde_json::{json, Value};

const E: &str = "https://example.com";

fn node(url: &str, depth: i64, links: &[&str]) -> Value {
    json!({"url": url, "depth": depth, "links": links})
}

fn u(path: &str) -> String {
    format!("{E}/{path}")
}

fn simple() -> Vec<Value> {
    vec![
        node(&u("A"), 0, &[&u("B"), &u("D")]),
        node(&u("B"), 1, &[&u("C")]),
        node(&u("C"), 2, &[]),
        node(&u("D"), 1, &[&u("C")]),
    ]
}

fn known_metrics() -> Vec<Value> {
    vec![
        node(&u("A"), 0, &[&u("B"), &u("C")]),
        node(&u("B"), 0, &[&u("A"), &u("D")]),
        node(&u("C"), 1, &[&u("A"), &u("D")]),
        node(&u("D"), 1, &[&u("B"), &u("C")]),
    ]
}

fn complex() -> Vec<Value> {
    let mut urls = vec![];
    let blog: Vec<String> = (1..=8).map(|i| u(&format!("blog/post-{i}"))).collect();
    for (i, url) in blog.iter().enumerate() {
        let mut links = vec![];
        if i < blog.len() - 1 {
            links.push(blog[i + 1].clone());
        }
        links.push(format!("{E}/"));
        if i % 3 == 0 {
            links.push(u(&format!("products/item-{i}")));
        }
        urls.push(json!({"url": url, "depth": 2, "links": links}));
    }
    let products: Vec<String> = (1..=7).map(|i| u(&format!("products/item-{i}"))).collect();
    for (i, url) in products.iter().enumerate() {
        let mut links = vec![u("products")];
        if i < products.len() - 1 {
            links.push(products[i + 1].clone());
        }
        urls.push(json!({"url": url, "depth": 2, "links": links}));
    }
    let about = [
        u("about"),
        u("about/team"),
        u("about/contact"),
        u("about/history"),
        u("about/careers"),
    ];
    for (i, url) in about.iter().enumerate() {
        let mut links = vec![format!("{E}/")];
        if i > 0 {
            links.push(about[0].clone());
        }
        urls.push(json!({"url": url, "depth": if i == 0 { 1 } else { 2 }, "links": links}));
    }
    urls.push(json!({"url": format!("{E}/"), "depth": 0,
        "links": [u("blog/post-1"), u("products"), u("about")]}));
    urls.push(json!({"url": u("products"), "depth": 1, "links": &products[..3]}));
    urls
}

fn analyze(data: &[Value]) -> (NetworkAnalyzer, Value) {
    let mut a = NetworkAnalyzer::new();
    let r = a.analyze(data).unwrap();
    (a, r)
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn abc_chain() -> Vec<Value> {
    vec![
        node(&u("A"), 0, &[&u("B")]),
        node(&u("B"), 1, &[&u("C")]),
        node(&u("C"), 2, &[]),
    ]
}

// ---- TestGraphInvariants ----

#[test]
fn sum_in_degrees_equals_sum_out_degrees() {
    let (_, r) = analyze(&simple());
    let m = &r["network_metrics"];
    let total_in = f(&m["average_in_degree"]) * f(&m["nodes"]);
    let total_out = f(&m["average_out_degree"]) * f(&m["nodes"]);
    assert!(
        (total_in - total_out).abs() < 0.01,
        "{total_in} != {total_out}"
    );
}

#[test]
fn edge_count_consistency() {
    let (_, r) = analyze(&simple());
    let m = &r["network_metrics"];
    let expected = f(&m["average_out_degree"]) * f(&m["nodes"]);
    assert!((expected - f(&m["edges"])).abs() < 0.01);
}

#[test]
fn density_bounds() {
    let (_, r) = analyze(&simple());
    let d = f(&r["network_metrics"]["density"]);
    assert!((0.0..=1.0).contains(&d), "{d}");
}

#[test]
fn density_calculation_correctness() {
    let (_, r) = analyze(&known_metrics());
    let m = &r["network_metrics"];
    let (edges, nodes) = (f(&m["edges"]), f(&m["nodes"]));
    let expected = edges / (nodes * (nodes - 1.0));
    assert!((f(&m["density"]) - expected).abs() < 0.01);
}

#[test]
fn reciprocity_bounds() {
    let (_, r) = analyze(&simple());
    let x = f(&r["network_metrics"]["reciprocity"]);
    assert!((0.0..=1.0).contains(&x), "{x}");
}

#[test]
fn reciprocity_perfect_bidirectional() {
    let (_, r) = analyze(&known_metrics());
    assert!((f(&r["network_metrics"]["reciprocity"]) - 1.0).abs() < 0.01);
}

#[test]
fn reciprocity_no_bidirectional() {
    let (_, r) = analyze(&abc_chain());
    assert!(f(&r["network_metrics"]["reciprocity"]).abs() < 0.01);
}

// ---- TestTransitivity ----

#[test]
fn triangle_paths_detected() {
    let mut a = NetworkAnalyzer::new();
    a.build_network(&abc_chain()).unwrap();
    assert!(a.graph[&u("A")].contains(&u("B")));
    assert!(a.graph[&u("B")].contains(&u("C")));
    assert!(a.reverse_graph[&u("B")].contains(&u("A")));
    assert!(a.reverse_graph[&u("C")].contains(&u("B")));
}

#[test]
fn betweenness_credits_intermediary() {
    let (_, r) = analyze(&abc_chain());
    let top = r["centrality"]["top_by_betweenness"].as_array().unwrap();
    let b: Vec<&Value> = top.iter().filter(|i| i["url"] == u("B").as_str()).collect();
    assert!(!b.is_empty());
    assert!(f(&b[0]["betweenness"]) > 0.0);
}

#[test]
fn cycle_creates_strong_connectivity() {
    let data = vec![
        node(&u("A"), 0, &[&u("B")]),
        node(&u("B"), 1, &[&u("C")]),
        node(&u("C"), 2, &[&u("A")]),
    ];
    let mut a = NetworkAnalyzer::new();
    a.build_network(&data).unwrap();
    for x in ["A", "B", "C"] {
        assert!(!a.graph[&u(x)].is_empty(), "{x} has no outgoing edges");
        assert!(
            !a.reverse_graph[&u(x)].is_empty(),
            "{x} has no incoming edges"
        );
    }
}

// ---- TestBidirectionalityConsistency ----

#[test]
fn bidirectional_link_both_directions() {
    let data = vec![node(&u("A"), 0, &[&u("B")]), node(&u("B"), 1, &[])];
    let mut a = NetworkAnalyzer::new();
    a.build_network(&data).unwrap();
    assert!(a.graph[&u("A")].contains(&u("B")));
    assert!(a.reverse_graph[&u("B")].contains(&u("A")));
}

#[test]
fn in_degree_matches_reverse_graph() {
    let (a, r) = analyze(&simple());
    for item in r["centrality"]["top_by_in_degree"].as_array().unwrap() {
        let url = item["url"].as_str().unwrap();
        let actual = a.reverse_graph.get(url).map_or(0, |s| s.len());
        assert_eq!(
            item["in_degree"].as_u64().unwrap() as usize,
            actual,
            "{url}"
        );
    }
}

#[test]
fn out_degree_matches_graph() {
    let (a, r) = analyze(&simple());
    for item in r["centrality"]["top_by_out_degree"].as_array().unwrap() {
        let url = item["url"].as_str().unwrap();
        let actual = a.graph.get(url).map_or(0, |s| s.len());
        assert_eq!(
            item["out_degree"].as_u64().unwrap() as usize,
            actual,
            "{url}"
        );
    }
}

// ---- TestOrphanDetection ----

fn orphans(a: &NetworkAnalyzer) -> Vec<String> {
    a.url_data
        .keys()
        .filter(|url| a.reverse_graph.get(*url).map_or(0, |s| s.len()) == 0)
        .cloned()
        .collect()
}

#[test]
fn identify_true_orphans() {
    let data = vec![
        node(&u("orphan1"), 0, &[]),
        node(&u("orphan2"), 0, &[]),
        node(&u("connected"), 0, &[&u("target")]),
        node(&u("target"), 1, &[]),
    ];
    let mut a = NetworkAnalyzer::new();
    a.build_network(&data).unwrap();
    let o = orphans(&a);
    assert!(o.contains(&u("orphan1")));
    assert!(o.contains(&u("orphan2")));
    assert!(o.contains(&u("connected")));
    assert!(!o.contains(&u("target")));
}

#[test]
fn no_false_positive_orphans() {
    let data = vec![node(&u("A"), 0, &[&u("B")]), node(&u("B"), 1, &[])];
    let mut a = NetworkAnalyzer::new();
    a.build_network(&data).unwrap();
    assert_eq!(a.reverse_graph.get(&u("B")).map_or(0, |s| s.len()), 1);
}

#[test]
fn orphan_count_with_complex_graph() {
    let mut a = NetworkAnalyzer::new();
    a.build_network(&complex()).unwrap();
    let _ = orphans(&a); // Python asserts len(orphans) >= 0 (always true)
}

// ---- TestHITSAlgorithm ----

#[test]
fn hits_authority_hub_scores_exist() {
    let (_, r) = analyze(&simple());
    let h = &r["authority_hub_analysis"];
    assert!(!h["top_authorities"].as_array().unwrap().is_empty());
    assert!(!h["top_hubs"].as_array().unwrap().is_empty());
}

#[test]
fn hits_scores_normalized() {
    let (_, r) = analyze(&simple());
    let h = &r["authority_hub_analysis"];
    let max = |key: &str, field: &str| {
        h[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| f(&i[field]))
            .fold(f64::MIN, f64::max)
    };
    assert!((max("top_authorities", "authority_score") - 1.0).abs() < 0.01);
    assert!((max("top_hubs", "hub_score") - 1.0).abs() < 0.01);
}

#[test]
fn hits_hub_links_to_authorities() {
    let data = vec![
        node(&u("A"), 0, &[&u("B"), &u("C"), &u("D")]),
        node(&u("B"), 1, &[]),
        node(&u("C"), 1, &[]),
        node(&u("D"), 1, &[]),
    ];
    let (_, r) = analyze(&data);
    let h = &r["authority_hub_analysis"];
    assert_eq!(h["top_hubs"][0]["url"], u("A").as_str());
    let auth: Vec<&str> = h["top_authorities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["url"].as_str().unwrap())
        .collect();
    for x in ["B", "C", "D"] {
        assert!(auth.contains(&u(x).as_str()), "{x}");
    }
}

#[test]
fn hits_single_iteration_warning() {
    let (_, r) = analyze(&simple());
    let h = &r["authority_hub_analysis"];
    assert!(!h["top_authorities"].as_array().unwrap().is_empty());
    assert!(!h["top_hubs"].as_array().unwrap().is_empty());
}

// ---- TestCommunityDetection ----

#[test]
fn communities_detected() {
    let (_, r) = analyze(&complex());
    assert!(
        r["community_detection"]["total_communities"]
            .as_i64()
            .unwrap()
            >= 3
    );
}

fn community_names(r: &Value) -> Vec<String> {
    r["community_detection"]["top_communities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["community"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn community_path_prefix_grouping() {
    let data = vec![
        node(&u("blog/post-1"), 2, &[]),
        node(&u("blog/post-2"), 2, &[]),
        node(&u("products/item-1"), 2, &[]),
    ];
    let (_, r) = analyze(&data);
    let names = community_names(&r);
    assert!(names.contains(&"blog".to_string()));
    assert!(names.contains(&"products".to_string()));
}

#[test]
fn community_detection_naive_limitation() {
    let data = vec![
        node(&u("blog/tech/article-1"), 3, &[]),
        node(&u("blog/cooking/recipe-1"), 3, &[]),
        node(&u("products/electronics/phone"), 3, &[]),
    ];
    let (_, r) = analyze(&data);
    let blog = r["community_detection"]["top_communities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["community"] == "blog")
        .unwrap();
    assert_eq!(blog["size"].as_i64().unwrap(), 2);
}

// ---- TestClusteringCoefficient ----

#[test]
fn clustering_coefficient_bounds() {
    let (_, r) = analyze(&simple());
    let c = f(&r["clustering"]["global_clustering_coefficient"]);
    assert!((0.0..=1.0).contains(&c), "{c}");
}

#[test]
fn clustering_coefficient_complete_graph() {
    let data = vec![
        node(&u("A"), 0, &[&u("B"), &u("C")]),
        node(&u("B"), 0, &[&u("A"), &u("C")]),
        node(&u("C"), 0, &[&u("A"), &u("B")]),
    ];
    let (_, r) = analyze(&data);
    assert!((f(&r["clustering"]["global_clustering_coefficient"]) - 1.0).abs() < 0.01);
}

#[test]
fn clustering_coefficient_tree() {
    let data = vec![
        node(&u("A"), 0, &[&u("B"), &u("C")]),
        node(&u("B"), 1, &[]),
        node(&u("C"), 1, &[]),
    ];
    let (_, r) = analyze(&data);
    assert_eq!(f(&r["clustering"]["global_clustering_coefficient"]), 0.0);
}

// ---- TestBottleneckDetection ----

fn bottleneck_urls(r: &Value) -> Vec<String> {
    r["bottlenecks"]["examples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["url"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn bottleneck_detected() {
    let mut data = vec![
        node(&u("A"), 0, &[&u("B")]),
        node(
            &u("B"),
            1,
            &[&u("C"), &u("D"), &u("E"), &u("F"), &u("G"), &u("H")],
        ),
    ];
    for x in ["C", "D", "E", "F", "G", "H"] {
        data.push(node(&u(x), 2, &[]));
    }
    let (_, r) = analyze(&data);
    assert!(r["bottlenecks"]["count"].as_i64().unwrap() > 0);
    assert!(bottleneck_urls(&r).contains(&u("B")));
}

#[test]
fn no_false_bottlenecks() {
    let data = vec![
        node(&u("A"), 0, &[&u("C")]),
        node(&u("B"), 0, &[&u("C")]),
        node(&u("C"), 1, &[&u("D"), &u("E"), &u("F")]),
        node(&u("D"), 2, &[]),
        node(&u("E"), 2, &[]),
        node(&u("F"), 2, &[]),
    ];
    let (_, r) = analyze(&data);
    assert!(!bottleneck_urls(&r).contains(&u("C")));
}

// ---- TestLinkPatterns ----

#[test]
fn self_links_detected() {
    let (_, r) = analyze(&[node(&u("A"), 0, &[&u("A")])]);
    assert!(r["link_patterns"]["self_links"].as_i64().unwrap() > 0);
}

#[test]
fn fragment_links_detected() {
    let (_, r) = analyze(&[node(&u("A"), 0, &["#section"])]);
    assert!(r["link_patterns"]["fragment_links"].as_i64().unwrap() > 0);
}

#[test]
fn sibling_links_detected() {
    let data = vec![node(&u("A"), 1, &[&u("B")]), node(&u("B"), 1, &[])];
    let (_, r) = analyze(&data);
    assert!(r["link_patterns"]["sibling_links"].as_i64().unwrap() > 0);
}

#[test]
fn cross_depth_distribution() {
    let data = vec![
        node(&u("A"), 0, &[&u("B"), &u("C")]),
        node(&u("B"), 1, &[]),
        node(&u("C"), 2, &[]),
    ];
    let (_, r) = analyze(&data);
    let cd = &r["link_patterns"]["cross_depth_distribution"];
    // JSON object keys are strings; Python's int keys 1 and 2 become "1" and "2".
    assert!(cd.get("1").is_some());
    assert!(cd.get("2").is_some());
}

// ---- TestRealWorldScenarios ----

#[test]
fn blog_website_structure() {
    let b = |p: &str| format!("https://blog.example.com/{p}");
    let data = vec![
        node(&b(""), 0, &[&b("tech"), &b("cooking")]),
        node(&b("tech"), 1, &[&b("tech/post-1"), &b("tech/post-2")]),
        node(&b("cooking"), 1, &[&b("cooking/recipe-1")]),
        node(&b("tech/post-1"), 2, &[]),
        node(&b("tech/post-2"), 2, &[]),
        node(&b("cooking/recipe-1"), 2, &[]),
    ];
    let (_, r) = analyze(&data);
    assert!(
        r["community_detection"]["total_communities"]
            .as_i64()
            .unwrap()
            >= 2
    );
}

#[test]
fn ecommerce_website_structure() {
    let s = |p: &str| format!("https://shop.example.com/{p}");
    let data = vec![
        node(&s(""), 0, &[&s("electronics"), &s("books")]),
        node(
            &s("electronics"),
            1,
            &[&s("electronics/phone-1"), &s("electronics/laptop-1")],
        ),
        node(&s("books"), 1, &[&s("books/book-1")]),
        node(
            &s("electronics/phone-1"),
            2,
            &[&s("electronics/phone-1/reviews")],
        ),
        node(&s("electronics/laptop-1"), 2, &[]),
        node(&s("books/book-1"), 2, &[]),
        node(&s("electronics/phone-1/reviews"), 3, &[]),
    ];
    let (_, r) = analyze(&data);
    assert_eq!(r["network_metrics"]["nodes"].as_i64().unwrap(), 7);
}

// ---- TestPerformance ----

#[test]
fn large_graph_1000_nodes() {
    let page = |i: usize| format!("{E}/page-{}", i % 1000);
    let data: Vec<Value> = (0..1000)
        .map(|i| json!({"url": page(i), "depth": i % 10, "links": [page(i + 1), page(i + 2), page(i + 3)]}))
        .collect();
    let start = std::time::Instant::now();
    let (_, r) = analyze(&data);
    let elapsed = start.elapsed().as_secs_f64();
    assert!(elapsed < 5.0, "Analysis took {elapsed}s, should be <5s");
    assert_eq!(r["network_metrics"]["nodes"].as_i64().unwrap(), 1000);
}

#[test]
fn dense_graph_performance() {
    let n = 100;
    let data: Vec<Value> = (0..n)
        .map(|i| {
            let links: Vec<String> = (1..=20)
                .map(|j| format!("{E}/page-{}", (i + j) % n))
                .collect();
            json!({"url": format!("{E}/page-{i}"), "depth": 0, "links": links})
        })
        .collect();
    let start = std::time::Instant::now();
    let (_, r) = analyze(&data);
    let elapsed = start.elapsed().as_secs_f64();
    assert!(elapsed < 2.0, "Dense graph analysis took {elapsed}s");
    assert_eq!(r["network_metrics"]["edges"].as_i64().unwrap(), 2000);
}
