//! Replays parity/app/requests.json against the Rust app on a seeded SQLite DB and compares with
//! the golden responses recorded from the original Python app (parity/app/gen_golden.py).
//!
//! Set DV_PARITY_WRITE=1 to also write parity/app/RESULTS.md (request x pass/fail table).

mod common;

use common::{app_with, repo_root, Reply};
use serde_json::{json, Value};

const KEEP_HEADERS: [&str; 6] = [
    "content-type",
    "content-disposition",
    "access-control-allow-origin",
    "access-control-allow-credentials",
    "access-control-max-age",
    "access-control-allow-methods",
];

// ------------------------------------------------------------------ normalisation (mirrors gen_golden.py)

fn is_ts(s: &str) -> Option<(String, bool)> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let digit = |i: usize| b[i].is_ascii_digit();
    let ok = (0..4).all(digit)
        && b[4] == b'-'
        && digit(5)
        && digit(6)
        && b[7] == b'-'
        && digit(8)
        && digit(9)
        && (b[10] == b'T' || b[10] == b' ')
        && digit(11)
        && digit(12)
        && b[13] == b':'
        && digit(14)
        && digit(15)
        && b[16] == b':'
        && digit(17)
        && digit(18);
    if !ok {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        let n = r.chars().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return None;
        }
        rest = &r[n..];
    }
    if !(rest.is_empty() || rest == "+00:00" || rest == "Z") {
        return None;
    }
    let year: i32 = s[..4].parse().ok()?;
    Some((
        format!("{}T{}", &s[..10], &s[11..19]),
        (2025..=2100).contains(&year),
    ))
}

fn norm_value(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| {
                    let x = match (k.as_str(), x) {
                        ("layout_json", Value::String(s)) => {
                            serde_json::from_str(s).unwrap_or(x.clone())
                        }
                        _ => x.clone(),
                    };
                    (k.clone(), norm_value(&x))
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(norm_value).collect()),
        Value::String(s) => match is_ts(s) {
            Some((_, true)) => json!("<NOW>"),
            Some((canon, false)) => json!(canon),
            None => v.clone(),
        },
        other => other.clone(),
    }
}

fn norm_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .split('\n')
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Structural equality where all numbers compare as f64 (Python 100 vs 100.0).
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, p)| y.get(k).map(|q| json_eq(p, q)).unwrap_or(false))
        }
        _ => a == b,
    }
}

fn norm_header(name: &str, v: &str) -> String {
    match name {
        "content-type" => v.replace(' ', "").to_lowercase(),
        _ => v.to_string(),
    }
}

fn recorded_headers(r: &Reply) -> serde_json::Map<String, Value> {
    KEEP_HEADERS
        .iter()
        .filter(|h| r.headers.contains_key(**h))
        .map(|h| (h.to_string(), json!(norm_header(h, &r.header(h)))))
        .collect()
}

// ------------------------------------------------------------------------------- request replay

async fn replay(app: &common::TestApp, rq: &Value) -> Reply {
    if let Some(secs) = rq.get("sleep").and_then(Value::as_f64) {
        tokio::time::sleep(std::time::Duration::from_secs_f64(secs)).await;
    }
    let method = rq["method"].as_str().unwrap_or("GET");
    let mut headers: Vec<(String, String)> = rq["headers"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let body = if let Some(j) = rq.get("json") {
        headers.push(("content-type".into(), "application/json".into()));
        Some(serde_json::to_vec(j).unwrap())
    } else {
        rq.get("body")
            .and_then(Value::as_str)
            .map(|s| s.as_bytes().to_vec())
    };
    let mut uri = rq["path"].as_str().unwrap().to_string();
    let mut reply = app.send(method, &uri, &headers, body.clone()).await;
    // httpx/TestClient follows redirects
    for _ in 0..3 {
        if reply.status.as_u16() != 307 {
            break;
        }
        let loc = reply.header("location");
        uri = loc
            .split_once("://")
            .and_then(|(_, r)| r.find('/').map(|i| r[i..].to_string()))
            .unwrap_or(loc);
        reply = app.send(method, &uri, &headers, body.clone()).await;
    }
    reply
}

fn body_of(reply: &Reply) -> Value {
    let ct = reply.header("content-type");
    if ct.contains("json") {
        norm_value(&reply.json())
    } else {
        Value::String(norm_text(&reply.text()))
    }
}

#[tokio::test]
async fn golden_parity() {
    let dir = repo_root().join("parity/app");
    let scenarios: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("requests.json")).unwrap()).unwrap();
    let diverge: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("divergences.json")).unwrap())
            .unwrap();
    let mut table = String::from(
        "| scenario | request | method path | golden status | result |\n|---|---|---|---|---|\n",
    );
    let (mut pass, mut diverged, mut fail) = (0, 0, Vec::new());

    for sc in &scenarios {
        let name = sc["name"].as_str().unwrap();
        let golden: Vec<Value> = serde_json::from_str(
            &std::fs::read_to_string(dir.join("golden").join(format!("{name}.json"))).unwrap(),
        )
        .unwrap();
        let env = &sc["env"];
        let mut pairs: Vec<(&str, String)> = vec![];
        if let Some(t) = env["UI_AUTH_TOKEN"].as_str() {
            pairs.push(("UI_AUTH_TOKEN", t.to_string()));
        }
        if env["AUTH_DISABLED"].as_bool() == Some(true) {
            pairs.push(("AUTH_DISABLED", "true".to_string()));
        }
        let env_refs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let app = app_with(true, &env_refs).await;

        for (rq, gold) in sc["requests"].as_array().unwrap().iter().zip(&golden) {
            let id = rq["id"].as_str().unwrap();
            assert_eq!(
                gold["id"], rq["id"],
                "golden out of sync with requests.json; rerun gen_golden.py"
            );
            let reply = replay(&app, rq).await;
            let status = reply.status.as_u16() as i64;
            let mut problems = Vec::new();
            let mut tag = "PASS";

            if let Some(d) = diverge.get(id) {
                tag = "DIVERGE (intended)";
                if status != d["status"].as_i64().unwrap() {
                    problems.push(format!("status {status} != override {}", d["status"]));
                }
                if !json_eq(&body_of(&reply), &d["body"]) {
                    problems.push(format!(
                        "body {} != override {}",
                        body_of(&reply),
                        d["body"]
                    ));
                }
            } else {
                if status != gold["status"].as_i64().unwrap() {
                    problems.push(format!("status {status} != golden {}", gold["status"]));
                }
                if rq["status_only"].as_bool() != Some(true) {
                    let got_h = Value::Object(recorded_headers(&reply));
                    if !json_eq(&got_h, &gold["headers"]) {
                        problems.push(format!("headers {got_h} != golden {}", gold["headers"]));
                    }
                    if rq["skip_body"].as_bool() != Some(true) {
                        let got = body_of(&reply);
                        if !json_eq(&got, &gold["body"]) {
                            problems
                                .push(format!("body\n  got:    {got}\n  golden: {}", gold["body"]));
                        }
                    }
                }
            }
            let result = if problems.is_empty() {
                if tag == "PASS" {
                    pass += 1;
                } else {
                    diverged += 1;
                }
                tag.to_string()
            } else {
                fail.push(format!("[{name}] {id}: {}", problems.join("; ")));
                "FAIL".to_string()
            };
            table.push_str(&format!(
                "| {name} | {id} | {} {} | {} | {result} |\n",
                rq["method"].as_str().unwrap(),
                rq["path"].as_str().unwrap(),
                gold["status"]
            ));
        }
    }
    table.push_str(&format!(
        "\nTotal: {} pass, {} intended divergence, {} fail\n",
        pass,
        diverged,
        fail.len()
    ));
    println!("{table}");
    if std::env::var("DV_PARITY_WRITE").is_ok() {
        std::fs::write(dir.join("RESULTS.md"), &table).unwrap();
    }
    assert!(fail.is_empty(), "parity failures:\n{}", fail.join("\n"));
}
