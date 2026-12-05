//! HTML pages rendered with minijinja from the original Jinja2 templates (`templates/*.html`).

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Map, Value};

use crate::app::{AppState, Shared, ROUTES};
use crate::http::{html_response, json_response};

const TEMPLATES: [(&str, &str); 7] = [
    ("base.html", include_str!("../templates/base.html")),
    ("index.html", include_str!("../templates/index.html")),
    ("datasets.html", include_str!("../templates/datasets.html")),
    ("urls.html", include_str!("../templates/urls.html")),
    ("patterns.html", include_str!("../templates/patterns.html")),
    ("domains.html", include_str!("../templates/domains.html")),
    ("sessions.html", include_str!("../templates/sessions.html")),
];

pub fn environment() -> minijinja::Environment<'static> {
    let mut env = minijinja::Environment::new();
    for (name, src) in TEMPLATES {
        env.add_template(name, src)
            .expect("embedded template compiles");
    }
    env
}

pub fn render(st: &AppState, name: &str) -> Option<String> {
    let tpl = st.templates.get_template(name).ok()?;
    match tpl.render(minijinja::context! {}) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::error!("Template rendering error: {e}");
            None
        }
    }
}

fn page(st: &AppState, template: &str, error_html: &str) -> Response {
    match render(st, template) {
        Some(html) => html_response(StatusCode::OK, html),
        None => html_response(StatusCode::INTERNAL_SERVER_ERROR, error_html.to_string()),
    }
}

pub async fn index(State(st): State<Shared>) -> Response {
    page(
        &st,
        "index.html",
        "<h1>Data Visualizer</h1><p>Dashboard loading error. Please check logs.</p>",
    )
}

pub async fn datasets_explorer(State(st): State<Shared>) -> Response {
    page(
        &st,
        "datasets.html",
        "<h1>Error loading dataset explorer</h1>",
    )
}

pub async fn url_explorer(State(st): State<Shared>) -> Response {
    page(&st, "urls.html", "<h1>Error loading URL explorer</h1>")
}

pub async fn patterns_page(State(st): State<Shared>) -> Response {
    page(&st, "patterns.html", "<h1>Error loading patterns page</h1>")
}

pub async fn domains_page(State(st): State<Shared>) -> Response {
    page(&st, "domains.html", "<h1>Error loading domains page</h1>")
}

pub async fn sessions_page(State(st): State<Shared>) -> Response {
    page(&st, "sessions.html", "<h1>Error loading sessions page</h1>")
}

fn docs_html(title: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{title}</title></head>\n\
         <body><h1>{title}</h1><p>OpenAPI description: <a href=\"/openapi.json\">/openapi.json</a></p></body></html>\n"
    )
}

pub async fn docs(State(st): State<Shared>) -> Response {
    html_response(
        StatusCode::OK,
        docs_html(&format!("{} - Docs", st.settings.app_name)),
    )
}

pub async fn redoc(State(st): State<Shared>) -> Response {
    html_response(
        StatusCode::OK,
        docs_html(&format!("{} - ReDoc", st.settings.app_name)),
    )
}

/// Minimal OpenAPI 3.1 document generated from the route table.
pub async fn openapi(State(st): State<Shared>) -> Response {
    let mut paths = Map::new();
    for (method, path) in ROUTES {
        if matches!(*path, "/docs" | "/redoc" | "/openapi.json") {
            continue;
        }
        let entry = paths.entry(path.to_string()).or_insert_with(|| json!({}));
        entry[method.to_lowercase()] =
            json!({"responses": {"200": {"description": "Successful Response"}}});
    }
    let doc: Value = json!({
        "openapi": "3.1.0",
        "info": {
            "title": st.settings.app_name,
            "description": st.settings.app_description,
            "version": st.settings.app_version,
        },
        "paths": paths,
    });
    json_response(StatusCode::OK, &doc)
}
