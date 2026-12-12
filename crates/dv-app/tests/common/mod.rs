#![allow(dead_code)]
//! Shared helpers: seeded temp SQLite database + in-process router.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use dv_app::config::Settings;
use dv_app::db::{apply_migrations, Db};
use dv_app::{build_router, AppState, Shared};
use tower::ServiceExt;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

pub struct TestApp {
    pub state: Shared,
    pub router: Router,
    _dir: Option<tempfile::TempDir>,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
    pub fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
}

/// Create a migrated SQLite DB (optionally seeded) and an app using the given env overrides.
pub async fn app_with(seed: bool, env: &[(&str, &str)]) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let url = format!("sqlite:///{}", path.to_string_lossy().replace('\\', "/"));
    let db = Db::connect(&url, 4, std::time::Duration::from_secs(10))
        .await
        .unwrap();
    apply_migrations(&db).await.unwrap();
    if seed {
        let sql = std::fs::read_to_string(repo_root().join("parity/app/seed.sql")).unwrap();
        db.exec_script(&sql).await.unwrap();
    }
    let mut pairs: Vec<(String, String)> = vec![("DATABASE_URL".into(), url)];
    pairs.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let lookup = |k: &str| {
        pairs
            .iter()
            .rev()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
    };
    let settings = Settings::from_lookup(&lookup).unwrap();
    let mut app = app_from_db(db, settings);
    app._dir = Some(dir);
    app
}

/// Wrap an already prepared database (e.g. PostgreSQL) into a router.
pub fn app_from_db(db: Db, settings: Settings) -> TestApp {
    let state = AppState::new(settings, db);
    let router = build_router(state.clone());
    TestApp {
        state,
        router,
        _dir: None,
    }
}

impl TestApp {
    /// Send one request (no redirect following).
    pub async fn send(
        &self,
        method: &str,
        uri: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Reply {
        let mut b = Request::builder().method(method).uri(uri);
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
            b = b.header(header::HOST, "localhost");
        }
        for (k, v) in headers {
            b = b.header(k.as_str(), v.as_str());
        }
        let req = b.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let (parts, body) = resp.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: bytes.to_vec(),
        }
    }

    pub async fn get(&self, uri: &str) -> Reply {
        self.send("GET", uri, &[], None).await
    }
}
