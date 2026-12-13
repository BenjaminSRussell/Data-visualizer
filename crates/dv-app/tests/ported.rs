//! Ports of the Python tests (tests/unit/test_dataset_csv_export.py, test_dataset_filters.py [unit
//! tests in src/datasets.rs], tests/test_zero_remaining_25_31.py, tests/test_auth_bind_defaults_48.py
//! [src/config.rs + the binary test below]) plus behaviour tests for caching, refresh and webhooks.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;

use common::{app_with, repo_root};
use dv_app::db::{apply_migrations, Dialect};
use serde_json::json;

// ---------------------------------------------------------------- test_dataset_csv_export.py

async fn app_with_probe_table() -> common::TestApp {
    let app = app_with(false, &[]).await;
    app.state
        .db
        .exec_script(
            "CREATE TABLE csv_probe (id INTEGER PRIMARY KEY, url TEXT);\
         INSERT INTO csv_probe VALUES (1, 'https://a.example/'), (2, 'https://b.example/');",
        )
        .await
        .unwrap();
    app
}

#[tokio::test]
async fn csv_export_known_dataset_header_and_rows() {
    let app = app_with_probe_table().await;
    let r = app.get("/api/datasets/csv_probe.csv").await;
    assert_eq!(r.status, 200);
    assert!(r.header("content-type").contains("text/csv"));
    assert!(r.header("content-disposition").contains("attachment"));
    assert_eq!(
        r.header("content-disposition"),
        "attachment; filename=\"csv_probe.csv\""
    );
    let text = r.text();
    let body: Vec<&str> = text.trim().lines().collect();
    assert_eq!(body[0], "id,url");
    assert!(body[1].contains("https://a.example/"));
    assert_eq!(body.len(), 3);
}

#[tokio::test]
async fn csv_export_unknown_404() {
    let app = app_with_probe_table().await;
    let r = app.get("/api/datasets/nope.csv").await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json()["detail"], "Dataset 'nope' not found");
}

#[tokio::test]
async fn csv_export_validates_limit() {
    let app = app_with_probe_table().await;
    assert_eq!(
        app.get("/api/datasets/csv_probe.csv?limit=0").await.status,
        422
    );
    assert_eq!(
        app.get("/api/datasets/csv_probe.csv?limit=50001")
            .await
            .status,
        422
    );
    let one = app
        .get("/api/datasets/csv_probe.csv?limit=1&offset=1")
        .await;
    assert_eq!(one.text(), "id,url\r\n2,https://b.example/\r\n");
}

// ------------------------------------------------------------ test_zero_remaining_25_31.py

#[test]
fn migrations_exist() {
    let dir = repo_root().join("database/migrations");
    if !dir.exists() {
        return; // Python tree already removed; crate copies are checked below
    }
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".sql"))
        .collect();
    names.sort();
    assert!(names.iter().any(|n| n.starts_with("0001")));
    assert!(names.iter().any(|n| std::fs::read_to_string(dir.join(n))
        .unwrap()
        .contains("dataset_registry")));
}

#[test]
fn embedded_migrations_match_originals() {
    let orig = repo_root().join("database/migrations");
    for (name, sql) in dv_app::db::migrations(Dialect::Postgres) {
        if let Ok(o) = std::fs::read_to_string(orig.join(name)) {
            assert_eq!(&o, sql, "{name} drifted from database/migrations");
        }
    }
    assert!(dv_app::db::migrations(Dialect::Sqlite)
        .iter()
        .any(|(_, s)| s.contains("dataset_registry")));
}

#[test]
fn embedded_templates_match_originals() {
    let orig = repo_root().join("app/templates");
    if !orig.exists() {
        return;
    }
    for t in [
        "base", "index", "datasets", "urls", "patterns", "domains", "sessions",
    ] {
        let a = std::fs::read(orig.join(format!("{t}.html"))).unwrap();
        let b = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("templates/{t}.html")),
        )
        .unwrap();
        assert_eq!(a, b, "{t}.html drifted from app/templates");
    }
}

#[test]
fn env_example_documents_options() {
    let p = repo_root().join(".env.example");
    if !p.exists() {
        return;
    }
    let text = std::fs::read_to_string(p).unwrap();
    assert!(
        text.contains("REDIS_URL")
            && text.contains("UI_AUTH_TOKEN")
            && text.contains("FRESHNESS_WEBHOOK")
    );
}

// ---------------------------------------------------------------------------- migrations

#[tokio::test]
async fn migrations_are_idempotent() {
    let app = app_with(false, &[]).await;
    // app_with already applied them once
    assert!(apply_migrations(&app.state.db).await.unwrap().is_empty());
    let rows = app.get("/api/datasets/schema_migrations").await.json();
    assert_eq!(rows["total_count"], 2);
}

// ------------------------------------------------------------------------ dataset registry

#[tokio::test]
async fn dataset_list_is_cached_until_refresh() {
    let app = app_with(false, &[]).await;
    let before = app.get("/api/datasets").await.json();
    app.state
        .db
        .exec_script("CREATE TABLE late_table (id INTEGER PRIMARY KEY, v TEXT);")
        .await
        .unwrap();
    let names = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|d| d["table_name"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(!names(&before).contains(&"late_table".to_string()));
    assert!(!names(&app.get("/api/datasets").await.json()).contains(&"late_table".to_string()));
    let after = app.get("/api/datasets?refresh=true").await.json();
    assert!(names(&after).contains(&"late_table".to_string()));
    // dynamic datasets come first, predefined ones last
    let all = names(&after);
    assert_eq!(all.last().unwrap(), "urls"); // status_codes_distribution is backed by urls
    let r = app.get("/api/datasets/late_table").await.json();
    assert_eq!(r["total_count"], 0);
    assert_eq!(r["has_more"], false);
}

#[tokio::test]
async fn cache_counts_misses_without_redis() {
    let app = app_with(true, &[]).await;
    app.get("/api/datasets/urls").await;
    app.get("/api/datasets/urls").await;
    let h = app.get("/api/health").await.json();
    assert_eq!(h["details"]["cache"], json!({"hits": 0, "misses": 2}));
    assert_eq!(h["details"]["redis_configured"], false);
}

#[tokio::test]
async fn pagination_has_more_and_cap() {
    let app = app_with(true, &[]).await;
    let r = app.get("/api/datasets/urls?limit=3&offset=0").await.json();
    assert_eq!(r["total_count"], 7);
    assert_eq!(r["has_more"], true);
    assert_eq!(r["data"].as_array().unwrap().len(), 3);
    let r = app.get("/api/datasets/urls?limit=3&offset=6").await.json();
    assert_eq!(r["has_more"], false);
    assert_eq!(r["data"].as_array().unwrap().len(), 1);
}

// ------------------------------------------------------------------------------- auth/host

#[tokio::test]
async fn auth_gate_with_token() {
    let app = app_with(true, &[("UI_AUTH_TOKEN", "tok")]).await;
    assert_eq!(app.get("/api/stats").await.status, 401);
    assert_eq!(app.get("/api/health").await.status, 200);
    let ok = app
        .send(
            "GET",
            "/api/stats",
            &[("authorization".into(), "Bearer tok".into())],
            None,
        )
        .await;
    assert_eq!(ok.status, 200);
    let bad = app.get("/api/stats").await;
    assert_eq!(bad.json(), json!({"detail": "Unauthorized"}));
}

#[tokio::test]
async fn auth_disabled_and_unset_token_pass() {
    let a = app_with(true, &[("UI_AUTH_TOKEN", "tok"), ("AUTH_DISABLED", "true")]).await;
    assert_eq!(a.get("/api/stats").await.status, 200);
    let b = app_with(true, &[]).await;
    assert_eq!(b.get("/api/stats").await.status, 200);
}

#[tokio::test]
async fn trusted_hosts_env_wildcard() {
    let a = app_with(true, &[]).await;
    let r = a
        .send(
            "GET",
            "/api/health",
            &[("host".into(), "other.example".into())],
            None,
        )
        .await;
    assert_eq!(
        (r.status.as_u16(), r.text().as_str()),
        (400, "Invalid host header")
    );
    let b = app_with(true, &[("TRUSTED_HOSTS", "*")]).await;
    let r = b
        .send(
            "GET",
            "/api/health",
            &[("host".into(), "other.example".into())],
            None,
        )
        .await;
    assert_eq!(r.status, 200);
}

#[test]
fn binary_refuses_public_bind_without_auth() {
    // #48: a non-loopback HOST + AUTH_DISABLED=true must exit 2 before touching the database.
    // 192.0.2.1 is TEST-NET-1 (never local): if the guard broke, bind would fail instead of
    // listening on every interface.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dv-app"))
        .arg("serve")
        .env("HOST", "192.0.2.1")
        .env("AUTH_DISABLED", "true")
        .env("DATABASE_URL", "sqlite://")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("Refusing to bind"));
}

#[test]
fn binary_refuses_public_bind_without_a_token() {
    // Review M1: a non-loopback HOST (TEST-NET-1 here) with UI_AUTH_TOKEN unset leaves the API open, so
    // it must exit 2 too.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dv-app"))
        .arg("serve")
        .env("HOST", "192.0.2.1")
        .env_remove("UI_AUTH_TOKEN")
        .env_remove("AUTH_DISABLED")
        .env("DATABASE_URL", "sqlite://")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains("UI_AUTH_TOKEN unset"), "stderr: {stderr}");
}

// ---------------------------------------------------------------------------- static files

/// Review H1: `/static/<absolute path>` must not read outside STATIC_DIR. On
/// Windows `/static/C:/...` used to pass the check and `join` returned the
/// absolute path; on any OS a symlink or `..` must not escape either.
#[tokio::test]
async fn static_files_stay_inside_static_dir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("static");
    std::fs::create_dir_all(root.join("css")).unwrap();
    std::fs::write(root.join("css/site.css"), "body{}").unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, "do not serve").unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let app = app_with(false, &[("STATIC_DIR", root_s.as_str())]).await;

    let ok = app.get("/static/css/site.css").await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.text(), "body{}");

    let abs = secret.to_string_lossy().replace('\\', "/");
    let mut attacks = vec![
        format!("/static/{abs}"),
        format!("/static//{}", abs.trim_start_matches('/')),
        "/static/../secret.txt".to_string(),
        "/static/./css/site.css".to_string(),
        "/static/css%2F..%2F..%2Fsecret.txt".to_string(),
    ];
    if let Some((drive, rest)) = abs.split_once(':') {
        // Windows: drive-absolute and drive-relative forms.
        attacks.push(format!("/static/{drive}:{rest}"));
        attacks.push(format!("/static/{drive}:{}", rest.trim_start_matches('/')));
    }
    for uri in &attacks {
        let r = app.get(uri).await;
        assert_eq!(r.status, 404, "{uri} must be refused");
        assert!(!r.text().contains("do not serve"), "{uri} leaked the file");
    }
}

// ---------------------------------------------------------------------------- freshness

#[tokio::test]
async fn freshness_webhook_fires_once_per_open_window() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut bodies = Vec::new();
        listener.set_nonblocking(false).unwrap();
        for _ in 0..1 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 8192];
            let mut got = 0;
            loop {
                let n = s.read(&mut buf[got..]).unwrap();
                got += n;
                let text = String::from_utf8_lossy(&buf[..got]).to_string();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len = text
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if got >= i + 4 + len {
                        bodies.push(text[i + 4..].to_string());
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
        }
        bodies
    });
    let url = format!("http://127.0.0.1:{port}/hook");
    let app = app_with(true, &[("FRESHNESS_WEBHOOK", &url)]).await;
    let first = app.send("POST", "/api/freshness/check", &[], None).await;
    assert_eq!(first.json(), json!({"fired": ["old_ds"]}));
    let second = app.send("POST", "/api/freshness/check", &[], None).await;
    assert_eq!(second.json(), json!({"fired": []}));
    let bodies = server.join().unwrap();
    assert_eq!(bodies.len(), 1);
    let payload: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(payload["text"], "Dataset old_ds is stale");
    assert_eq!(payload["dataset"]["freshness"], "stale");
}

#[tokio::test]
async fn webhook_failure_is_ignored() {
    // nothing listens on port 1
    let app = app_with(true, &[("FRESHNESS_WEBHOOK", "http://127.0.0.1:1/x")]).await;
    let r = app.send("POST", "/api/freshness/check", &[], None).await;
    assert_eq!(r.json(), json!({"fired": ["old_ds"]}));
}

// ----------------------------------------------------------------------------- misc routes

#[tokio::test]
async fn unknown_routes_and_static() {
    let app = app_with(false, &[]).await;
    let r = app.get("/api/nope").await;
    assert_eq!(r.status, 404);
    assert_eq!(
        r.json(),
        json!({"error": "Endpoint not found", "path": "/api/nope"})
    );
    let page = app.get("/nope").await;
    assert_eq!(page.status, 404);
    assert!(page.text().contains("<html"));
    assert_eq!(app.get("/static/../Cargo.toml").await.status, 404);
    let r = app.send("PUT", "/api/stats", &[], None).await;
    assert_eq!(r.status, 405);
    assert_eq!(r.json(), json!({"detail": "Method Not Allowed"}));
}

#[tokio::test]
async fn saved_query_runs_empty_result_columns() {
    let app = app_with(true, &[]).await;
    let c = app
        .send(
            "POST",
            "/api/saved-queries",
            &[("content-type".into(), "application/json".into())],
            Some(br#"{"name":"none","sql":"SELECT id, url FROM urls WHERE id < 0"}"#.to_vec()),
        )
        .await;
    let id = c.json()["id"].as_i64().unwrap();
    let r = app
        .send("POST", &format!("/api/saved-queries/{id}/run"), &[], None)
        .await;
    assert_eq!(r.json(), json!({"columns": ["id", "url"], "rows": []}));
}
