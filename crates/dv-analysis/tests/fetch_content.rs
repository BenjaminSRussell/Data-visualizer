//! Parity of `fetch_content::execute` against goldens produced by the ORIGINAL Python
//! `analysis/fetch_content.py` (parity/analysis/gen_fetch_golden.py) with no live network:
//! a local TcpListener server replays parity/analysis/http_fixtures/scenarios.json, the same
//! file the Python run was served from.

use dv_analysis::fetch_content::execute;
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Shared {
    spec: Value,
    base: String,
    hits: Mutex<HashMap<String, usize>>,
}

fn handle(mut s: TcpStream, sh: Arc<Shared>) {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut req_headers = HashMap::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.trim_end().split_once(':') {
            req_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let hit = {
        let mut m = sh.hits.lock().unwrap();
        let e = m.entry(target.clone()).or_insert(0);
        *e += 1;
        *e - 1
    };
    let mut cfg = sh.spec["routes"]
        .get(target.split('?').next().unwrap())
        .cloned()
        .unwrap_or_else(
            || json!({"status":404,"headers":{"Content-Type":"text/plain"},"body":"not found"}),
        );
    if let Some(seq) = cfg.as_object_mut().unwrap().remove("sequence") {
        let seq = seq.as_array().unwrap();
        let over = seq[hit.min(seq.len() - 1)].as_object().unwrap().clone();
        cfg.as_object_mut().unwrap().extend(over);
    }
    if let Some(ms) = cfg["delay_ms"].as_u64() {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let mut headers: Vec<(String, String)> = cfg["headers"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().replace("{BASE}", &sh.base)))
                .collect()
        })
        .unwrap_or_default();
    let body: Vec<u8> = if let Some(names) = cfg["echo_headers"].as_array() {
        let mut names: Vec<&str> = names.iter().map(|n| n.as_str().unwrap()).collect();
        names.sort();
        let items: Vec<String> = names
            .iter()
            .map(|n| {
                let v = req_headers
                    .get(*n)
                    .map_or("null".to_string(), |v| serde_json::to_string(v).unwrap());
                format!("{}:{}", serde_json::to_string(n).unwrap(), v)
            })
            .collect();
        headers.push(("Content-Type".into(), "application/json".into()));
        format!("{{{}}}", items.join(",")).into_bytes()
    } else if let Some(f) = cfg["body_file"].as_str() {
        std::fs::read(root().join("parity/analysis/http_fixtures").join(f)).unwrap()
    } else if cfg["body_repeat"].is_object() {
        let t = cfg["body_repeat"]["text"].as_str().unwrap();
        t.repeat(cfg["body_repeat"]["times"].as_u64().unwrap() as usize)
            .into_bytes()
    } else {
        cfg["body"].as_str().unwrap_or("").as_bytes().to_vec()
    };
    let status = cfg["status"].as_u64().unwrap_or(200);
    let mut head = format!("HTTP/1.1 {status} X\r\n");
    for (k, v) in &headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += &format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    // The client may have timed out and gone away; ignore write errors.
    let _ = s
        .write_all(head.as_bytes())
        .and_then(|_| s.write_all(&body));
}

#[test]
fn fetch_content_matches_python_goldens() {
    let spec: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("parity/analysis/http_fixtures/scenarios.json"))
            .unwrap(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let sh = Arc::new(Shared {
        spec: spec.clone(),
        base: base.clone(),
        hits: Mutex::new(HashMap::new()),
    });
    let sh2 = sh.clone();
    std::thread::spawn(move || {
        for c in listener.incoming().flatten() {
            let sh = sh2.clone();
            std::thread::spawn(move || handle(c, sh));
        }
    });

    let mut failures = Vec::new();
    let cases = spec["cases"].as_array().unwrap();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let path = case["path"].as_str().unwrap();
        let gold: Value = serde_json::from_str(
            &std::fs::read_to_string(
                root().join(format!("parity/analysis/golden/fetch_{name}.json")),
            )
            .unwrap(),
        )
        .unwrap();
        // Omitted args use the project defaults (30 s, 3 attempts), as the Python defaults do.
        let timeout = case["timeout"].as_f64().unwrap_or(30.0);
        let retries = case["max_retries"].as_i64().unwrap_or(3);
        let hdrs: Option<IndexMap<String, String>> = case["headers"].as_object().map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                .collect()
        });
        let res = execute(&format!("{base}{path}"), timeout, retries, hdrs.as_ref()).unwrap();
        let result: Value = serde_json::from_str(
            &serde_json::to_string(&res)
                .unwrap()
                .replace(&base, "{BASE}"),
        )
        .unwrap();
        let key = if path.is_empty() { "/" } else { path };
        let hits = *sh.hits.lock().unwrap().get(key).unwrap_or(&0);
        let got = json!({"case": name, "args": gold["args"], "result": result, "hits": hits});
        let ok = got == gold;
        println!(
            "fetch_content {name:<26} {}",
            if ok { "pass" } else { "FAIL" }
        );
        if !ok {
            println!("  rust:   {}", trunc(&got));
            println!("  python: {}", trunc(&gold));
            failures.push(name.to_string());
        }
    }
    assert!(failures.is_empty(), "parity failures: {failures:?}");
}

fn trunc(v: &Value) -> String {
    let s = v.to_string();
    s.chars().take(600).collect()
}
