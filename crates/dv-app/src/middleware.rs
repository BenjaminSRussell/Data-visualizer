//! Auth (#27), CORS and trusted-host middleware, mirroring `app/auth.py` and the Starlette stack
//! configured in `app/main.py` (TrustedHost -> GZip -> CORS -> Auth -> routes).

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;

use crate::app::Shared;
use crate::http::{json_response, plain_response};

fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Decide whether a request is authorised (pure function so it can be unit-tested).
pub fn is_authorized(
    auth_disabled: bool,
    token: Option<&str>,
    path: &str,
    authorization: &str,
    x_api_token: &str,
) -> bool {
    let Some(expected) = token else { return true };
    if auth_disabled {
        return true;
    }
    // Only the health probes are open. A suffix match would also open any dataset table or static
    // file named "health" (for example /api/datasets/health).
    if matches!(path.trim_end_matches('/'), "/health" | "/api/health") {
        return true;
    }
    let bearer_ok = authorization.to_lowercase().starts_with("bearer ")
        && authorization
            .split_once(' ')
            .map(|(_, t)| ct_eq(t, expected))
            .unwrap_or(false);
    bearer_ok || ct_eq(x_api_token, expected)
}

pub async fn auth_mw(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let get = |n: &str| {
        h.get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let ok = is_authorized(
        st.settings.auth_disabled,
        st.settings.ui_auth_token.as_deref(),
        req.uri().path(),
        &get("authorization"),
        &get("x-api-token"),
    );
    if !ok {
        return json_response(StatusCode::UNAUTHORIZED, &json!({"detail": "Unauthorized"}));
    }
    next.run(req).await
}

// ------------------------------------------------------------------------------- trusted host

pub fn host_allowed(allowed: &[String], host_header: &str) -> bool {
    if allowed.len() == 1 && allowed[0] == "*" {
        return true;
    }
    let host = host_header.split(':').next().unwrap_or("");
    allowed
        .iter()
        .any(|p| host == p || (p.starts_with('*') && host.ends_with(&p[1..])))
}

pub async fn trusted_host_mw(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .or_else(|| req.uri().authority().map(|a| a.to_string()))
        .unwrap_or_default();
    if !host_allowed(&st.settings.trusted_hosts, &host) {
        return plain_response(StatusCode::BAD_REQUEST, "Invalid host header");
    }
    next.run(req).await
}

// ------------------------------------------------------------------------------------- CORS

const ALLOW_METHODS: [&str; 5] = ["GET", "POST", "PUT", "DELETE", "OPTIONS"];

fn hv(s: &str) -> HeaderValue {
    HeaderValue::from_str(s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn append_vary(headers: &mut HeaderMap, v: &str) {
    let cur = headers
        .get(header::VARY)
        .and_then(|x| x.to_str().ok())
        .map(String::from);
    headers.insert(
        header::VARY,
        hv(&match cur {
            Some(c) if !c.is_empty() => format!("{c}, {v}"),
            _ => v.to_string(),
        }),
    );
}

pub async fn cors_mw(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let Some(origin) = origin else {
        return next.run(req).await;
    };
    let allowed = st.settings.cors_origins.contains(&origin);

    let acr_method = req
        .headers()
        .get("access-control-request-method")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    if req.method() == Method::OPTIONS {
        if let Some(method) = acr_method {
            let mut r = Response::new(axum::body::Body::empty());
            let h = r.headers_mut();
            h.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                hv(&ALLOW_METHODS.join(", ")),
            );
            h.insert(header::ACCESS_CONTROL_MAX_AGE, hv("600"));
            h.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, hv("true"));
            append_vary(h, "Origin");
            let mut failures = Vec::new();
            if allowed {
                h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, hv(&origin));
            } else {
                failures.push("origin");
            }
            if !ALLOW_METHODS.contains(&method.as_str()) {
                failures.push("method");
            }
            if let Some(rh) = req.headers().get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
                h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, rh.clone());
            }
            let (status, body) = if failures.is_empty() {
                (StatusCode::OK, "OK".to_string())
            } else {
                let msg: Vec<String> = failures
                    .iter()
                    .map(|f| format!("Disallowed CORS {f}"))
                    .collect();
                (StatusCode::BAD_REQUEST, msg.join(", "))
            };
            h.insert(header::CONTENT_TYPE, hv("text/plain; charset=utf-8"));
            *r.status_mut() = status;
            *r.body_mut() = axum::body::Body::from(body);
            return r;
        }
    }

    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, hv("true"));
    if allowed {
        h.insert(
            HeaderName::from_static("access-control-allow-origin"),
            hv(&origin),
        );
        append_vary(h, "Origin");
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_rules() {
        // no token configured => everything passes (matches app/auth.py)
        assert!(is_authorized(false, None, "/api/stats", "", ""));
        assert!(is_authorized(true, Some("t"), "/api/stats", "", ""));
        assert!(!is_authorized(false, Some("t"), "/api/stats", "", ""));
        assert!(is_authorized(false, Some("t"), "/api/health", "", ""));
        assert!(is_authorized(false, Some("t"), "/health", "", ""));
        assert!(is_authorized(false, Some("t"), "/api/health/", "", ""));
        // A table or file that merely ends in "health" is not a health probe.
        assert!(!is_authorized(
            false,
            Some("t"),
            "/api/datasets/health",
            "",
            ""
        ));
        assert!(!is_authorized(false, Some("t"), "/static/x/health", "", ""));
        assert!(!is_authorized(false, Some("t"), "/x/api/health", "", ""));
        assert!(is_authorized(
            false,
            Some("t"),
            "/api/stats",
            "Bearer t",
            ""
        ));
        assert!(is_authorized(
            false,
            Some("t"),
            "/api/stats",
            "bearer t",
            ""
        ));
        assert!(!is_authorized(
            false,
            Some("t"),
            "/api/stats",
            "Bearer x",
            ""
        ));
        assert!(!is_authorized(
            false,
            Some("t"),
            "/api/stats",
            "Basic t",
            ""
        ));
        assert!(is_authorized(false, Some("t"), "/api/stats", "", "t"));
        assert!(!is_authorized(false, Some("t"), "/api/stats", "", "x"));
    }

    #[test]
    fn trusted_hosts() {
        let a = vec!["localhost".to_string(), "127.0.0.1".to_string()];
        assert!(host_allowed(&a, "localhost:8000"));
        assert!(host_allowed(&a, "127.0.0.1"));
        assert!(!host_allowed(&a, "evil.example"));
        assert!(!host_allowed(&a, ""));
        assert!(host_allowed(&["*".to_string()], "anything"));
        assert!(host_allowed(
            &["*.example.com".to_string()],
            "a.example.com"
        ));
    }
}
