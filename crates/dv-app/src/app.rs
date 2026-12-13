//! Application state, router assembly and fallbacks (port of `app/main.py`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;
use tower_http::compression::predicate::SizeAbove;
use tower_http::compression::CompressionLayer;

use crate::cache::Cache;
use crate::config::Settings;
use crate::datasets::DatasetRegistry;
use crate::db::{apply_migrations, test_connection, Db, DbError};
use crate::http::json_response;
use crate::{api, middleware, ui};

pub struct AppState {
    pub settings: Settings,
    pub db: Db,
    pub cache: Arc<Cache>,
    pub datasets: DatasetRegistry,
    pub templates: minijinja::Environment<'static>,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(settings: Settings, db: Db) -> Shared {
        let cache = Cache::new(settings.redis_url.clone(), settings.redis_ttl_seconds);
        Arc::new(AppState {
            settings,
            db,
            cache,
            datasets: DatasetRegistry::default(),
            templates: ui::environment(),
        })
    }

    /// Connect to `settings.database_url`.
    pub async fn connect(settings: Settings) -> Result<Shared, DbError> {
        let db = Db::connect(
            &settings.database_url,
            settings.db_pool_size,
            Duration::from_secs(settings.db_pool_timeout_secs),
        )
        .await?;
        Ok(Self::new(settings, db))
    }
}

/// Startup work from the FastAPI lifespan: connection test + migrations.
pub async fn startup(st: &Shared) {
    if test_connection(&st.db, 3).await {
        tracing::info!("[OK] Database connection successful");
    } else {
        tracing::error!("[FAIL] Database connection failed; check DATABASE_URL");
    }
    match apply_migrations(&st.db).await {
        Ok(_) => tracing::info!("[OK] Migrations applied"),
        Err(e) => tracing::warn!("[WARN] Migrations: {e}"),
    }
}

/// `(method, path pattern)` of every route; `{x}` matches one non-empty segment.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/"),
    ("GET", "/datasets-explorer"),
    ("GET", "/url-explorer"),
    ("GET", "/patterns"),
    ("GET", "/domains"),
    ("GET", "/sessions"),
    ("GET", "/docs"),
    ("GET", "/redoc"),
    ("GET", "/openapi.json"),
    ("GET", "/api/"),
    ("GET", "/api/health"),
    ("GET", "/api/datasets"),
    ("GET", "/api/datasets/{name}"),
    ("GET", "/api/stats"),
    ("GET", "/api/urls"),
    ("GET", "/api/urls/{id}"),
    ("GET", "/api/domains"),
    ("GET", "/api/pattern-types"),
    ("GET", "/api/patterns"),
    ("GET", "/api/sessions"),
    ("GET", "/api/registry"),
    ("POST", "/api/registry/register"),
    ("GET", "/api/dashboards"),
    ("POST", "/api/dashboards"),
    ("GET", "/api/saved-queries"),
    ("POST", "/api/saved-queries"),
    ("POST", "/api/saved-queries/{id}/run"),
    ("POST", "/api/freshness/check"),
];

pub fn route_matches(method: &str, path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    ROUTES.iter().any(|(m, pat)| {
        let method_ok = *m == method || (*m == "GET" && method == "HEAD");
        let psegs: Vec<&str> = pat.split('/').collect();
        method_ok
            && psegs.len() == segs.len()
            && psegs
                .iter()
                .zip(&segs)
                .all(|(p, s)| (p.starts_with('{') && !s.is_empty()) || p == s)
    })
}

pub fn not_found(st: &AppState, path: &str) -> Response {
    if path.starts_with("/api/") {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({"error": "Endpoint not found", "path": path}),
        );
    }
    match ui::render(st, "index.html") {
        Some(html) => crate::http::html_response(StatusCode::NOT_FOUND, html),
        None => json_response(StatusCode::NOT_FOUND, &json!({"error": "Page not found"})),
    }
}

async fn fallback(State(st): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    // Starlette `redirect_slashes`
    if path != "/" {
        let alt = if path.ends_with('/') {
            path.trim_end_matches('/').to_string()
        } else {
            format!("{path}/")
        };
        if route_matches(req.method().as_str(), &alt) {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("localhost");
            let q = req
                .uri()
                .query()
                .map(|q| format!("?{q}"))
                .unwrap_or_default();
            let mut r = Response::new(axum::body::Body::empty());
            *r.status_mut() = StatusCode::TEMPORARY_REDIRECT;
            if let Ok(v) = HeaderValue::from_str(&format!("http://{host}{alt}{q}")) {
                r.headers_mut().insert(header::LOCATION, v);
            }
            return r;
        }
    }
    not_found(&st, &path)
}

async fn method_not_allowed() -> Response {
    json_response(
        StatusCode::METHOD_NOT_ALLOWED,
        &json!({"detail": "Method Not Allowed"}),
    )
}

/// The file `rel` names under `root`, or `None` when `rel` could reach outside
/// it. Only plain names are allowed: no `..`, `.`, root, or Windows drive or
/// UNC prefix (on Windows `root.join("C:/x")` is `C:/x`, so `/static/C:/...`
/// would read any file). The result is canonicalized and must stay under the
/// canonical root, which also stops symlinks pointing out of it.
pub(crate) async fn resolve_static(
    root: &std::path::Path,
    rel: &str,
) -> Option<std::path::PathBuf> {
    use std::path::{Component, PathBuf};
    if rel.split('/').any(|s| s.is_empty() || s.contains('\\')) {
        return None;
    }
    let mut clean = PathBuf::new();
    for c in std::path::Path::new(rel).components() {
        match c {
            Component::Normal(part) => clean.push(part),
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    let root = tokio::fs::canonicalize(root).await.ok()?;
    let full = tokio::fs::canonicalize(root.join(&clean)).await.ok()?;
    full.starts_with(&root).then_some(full)
}

async fn static_file(State(st): State<Shared>, Path(rel): Path<String>) -> Response {
    if let Some(full) = resolve_static(&st.settings.static_dir, &rel).await {
        if let Ok(bytes) = tokio::fs::read(&full).await {
            let mime = mime_guess::from_path(&full).first_or_octet_stream();
            let mut r = Response::new(axum::body::Body::from(bytes));
            if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
                r.headers_mut().insert(header::CONTENT_TYPE, v);
            }
            return r;
        }
    }
    not_found(&st, &format!("/static/{rel}"))
}

pub fn build_router(state: Shared) -> Router {
    let mut r = Router::new()
        .route("/", get(ui::index))
        .route("/datasets-explorer", get(ui::datasets_explorer))
        .route("/url-explorer", get(ui::url_explorer))
        .route("/patterns", get(ui::patterns_page))
        .route("/domains", get(ui::domains_page))
        .route("/sessions", get(ui::sessions_page))
        .route("/docs", get(ui::docs))
        .route("/redoc", get(ui::redoc))
        .route("/openapi.json", get(ui::openapi))
        .route("/static/{*path}", get(static_file))
        .route("/api/", get(api::root))
        .route("/api/health", get(api::health))
        .route("/api/datasets", get(api::list_datasets))
        .route("/api/datasets/{name}", get(api::dataset_or_csv))
        .route("/api/stats", get(api::stats))
        .route("/api/urls", get(api::list_urls))
        .route("/api/urls/{id}", get(api::url_details))
        .route("/api/domains", get(api::list_domains))
        .route("/api/pattern-types", get(api::pattern_types))
        .route("/api/patterns", get(api::list_patterns))
        .route("/api/sessions", get(api::list_sessions))
        .route("/api/registry", get(api::list_registry))
        .route("/api/registry/register", post(api::register_dataset))
        .route(
            "/api/dashboards",
            get(api::list_dashboards).post(api::save_dashboard),
        )
        .route(
            "/api/saved-queries",
            get(api::list_saved_queries).post(api::create_saved_query),
        )
        .route("/api/saved-queries/{id}/run", post(api::run_saved_query))
        .route("/api/freshness/check", post(api::freshness_check))
        .fallback(fallback)
        .method_not_allowed_fallback(method_not_allowed);

    r = r.layer(from_fn_with_state(state.clone(), middleware::auth_mw));
    r = r.layer(from_fn_with_state(state.clone(), middleware::cors_mw));
    r = r.layer(
        CompressionLayer::new()
            .gzip(true)
            .compress_when(SizeAbove::new(1000)),
    );
    r = r.layer(from_fn_with_state(
        state.clone(),
        middleware::trusted_host_mw,
    ));
    r.with_state(state)
}

/// Serve until Ctrl-C.
pub async fn serve(state: Shared) -> anyhow::Result<()> {
    let addr = format!("{}:{}", state.settings.host.trim(), state.settings.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Server ready at: http://{addr}");
    let app = build_router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    tracing::info!("Data Visualizer - Shutting Down");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_table_has_26_python_routes() {
        // 19 API route patterns + the csv variant + 6 UI pages = 26 handlers in the Python app
        // (docs, redoc and openapi are framework-provided there).
        assert_eq!(ROUTES.len() - 3 + 1, 26);
    }

    #[test]
    fn matching() {
        assert!(route_matches("GET", "/api/urls/5"));
        assert!(route_matches("POST", "/api/saved-queries/9/run"));
        assert!(!route_matches("GET", "/api/saved-queries/9/run"));
        assert!(route_matches("HEAD", "/api/health"));
        assert!(!route_matches("GET", "/api/health/"));
        assert!(route_matches("GET", "/api/"));
    }
}
