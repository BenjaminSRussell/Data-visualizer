//! Response helpers, error type and FastAPI/pydantic-style request validation.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};

pub fn json_response(status: StatusCode, body: &Value) -> Response {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"null".to_vec());
    let mut r = Response::new(axum::body::Body::from(bytes));
    *r.status_mut() = status;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

pub fn text_response(status: StatusCode, content_type: &'static str, body: String) -> Response {
    let mut r = Response::new(axum::body::Body::from(body));
    *r.status_mut() = status;
    r.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    r
}

pub fn html_response(status: StatusCode, body: String) -> Response {
    text_response(status, "text/html; charset=utf-8", body)
}

pub fn plain_response(status: StatusCode, body: &str) -> Response {
    text_response(status, "text/plain; charset=utf-8", body.to_string())
}

#[derive(Debug)]
pub enum ApiError {
    /// `HTTPException(status_code, detail)` -> `{"detail": ...}`
    Http(StatusCode, String),
    /// Request validation failure -> 422 `{"detail": [..]}`
    Validation(Vec<Value>),
    /// Unhandled failure -> 500 `{"error": "Internal server error occurred"}`
    Internal(String),
}

impl ApiError {
    pub fn new(status: u16, detail: &str) -> ApiError {
        ApiError::Http(
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            detail.into(),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::Http(s, d) => json_response(s, &json!({"detail": d})),
            ApiError::Validation(errs) => {
                json_response(StatusCode::UNPROCESSABLE_ENTITY, &json!({"detail": errs}))
            }
            ApiError::Internal(msg) => {
                tracing::error!("Internal server error: {msg}");
                json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &json!({"error": "Internal server error occurred"}),
                )
            }
        }
    }
}

pub type ApiResult = Result<Response, ApiError>;

// ------------------------------------------------------------------ query validation

/// Collects pydantic-style validation errors for query/path parameters.
pub struct Params {
    pairs: Vec<(String, String)>,
    pub errors: Vec<Value>,
}

fn err(kind: &str, loc: Value, msg: &str, input: Value, ctx: Option<Value>) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), json!(kind));
    m.insert("loc".into(), loc);
    m.insert("msg".into(), json!(msg));
    m.insert("input".into(), input);
    if let Some(c) = ctx {
        m.insert("ctx".into(), c);
    }
    Value::Object(m)
}

/// Bounds of an integer parameter.
#[derive(Default, Clone, Copy)]
pub struct IntBounds {
    pub gt: Option<i64>,
    pub ge: Option<i64>,
    pub le: Option<i64>,
}

fn parse_int(raw: &str) -> Option<i128> {
    let t = raw.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty()
        || !t
            .chars()
            .enumerate()
            .all(|(i, c)| c.is_ascii_digit() || (i == 0 && c == '-'))
    {
        return None;
    }
    t.parse::<i128>().ok()
}

/// Validate an already-extracted raw integer. Pushes an error and returns `None` on failure.
pub fn check_int(errors: &mut Vec<Value>, loc: Value, raw: &str, b: IntBounds) -> Option<i64> {
    let Some(n) = parse_int(raw) else {
        errors.push(err(
            "int_parsing",
            loc,
            "Input should be a valid integer, unable to parse string as an integer",
            json!(raw),
            None,
        ));
        return None;
    };
    let fail =
        |kind: &str, msg: String, ctx: Value| err(kind, loc.clone(), &msg, json!(raw), Some(ctx));
    if let Some(gt) = b.gt {
        if n <= gt as i128 {
            errors.push(fail(
                "greater_than",
                format!("Input should be greater than {gt}"),
                json!({"gt": gt}),
            ));
            return None;
        }
    }
    if let Some(ge) = b.ge {
        if n < ge as i128 {
            errors.push(fail(
                "greater_than_equal",
                format!("Input should be greater than or equal to {ge}"),
                json!({"ge": ge}),
            ));
            return None;
        }
    }
    if let Some(le) = b.le {
        if n > le as i128 {
            errors.push(fail(
                "less_than_equal",
                format!("Input should be less than or equal to {le}"),
                json!({"le": le}),
            ));
            return None;
        }
    }
    i64::try_from(n).ok()
}

impl Params {
    pub fn new(raw_query: Option<&str>) -> Params {
        let pairs = serde_urlencoded::from_str::<Vec<(String, String)>>(raw_query.unwrap_or(""))
            .unwrap_or_default();
        Params {
            pairs,
            errors: Vec::new(),
        }
    }

    /// Last value wins (FastAPI scalar query parameters).
    fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn int(&mut self, name: &str, default: i64, b: IntBounds) -> i64 {
        match self.get(name).map(String::from) {
            None => default,
            Some(raw) => {
                check_int(&mut self.errors, json!(["query", name]), &raw, b).unwrap_or(default)
            }
        }
    }

    pub fn opt_int(&mut self, name: &str, b: IntBounds) -> Option<i64> {
        let raw = self.get(name).map(String::from)?;
        check_int(&mut self.errors, json!(["query", name]), &raw, b)
    }

    pub fn opt_str(&mut self, name: &str, max_len: usize) -> Option<String> {
        let raw = self.get(name)?.to_string();
        if raw.chars().count() > max_len {
            self.errors.push(err(
                "string_too_long",
                json!(["query", name]),
                &format!("String should have at most {max_len} characters"),
                json!(raw),
                Some(json!({"max_length": max_len})),
            ));
            return None;
        }
        Some(raw)
    }

    pub fn boolean(&mut self, name: &str, default: bool) -> bool {
        let Some(raw) = self.get(name).map(String::from) else {
            return default;
        };
        match raw.trim().to_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "y" | "on" => true,
            "0" | "false" | "f" | "no" | "n" | "off" => false,
            _ => {
                self.errors.push(err(
                    "bool_parsing",
                    json!(["query", name]),
                    "Input should be a valid boolean, unable to interpret input",
                    json!(raw),
                    None,
                ));
                default
            }
        }
    }

    pub fn finish(self) -> Result<(), ApiError> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.errors))
        }
    }
}

// ------------------------------------------------------------------ body validation

pub fn body_missing() -> ApiError {
    ApiError::Validation(vec![err(
        "missing",
        json!(["body"]),
        "Field required",
        Value::Null,
        None,
    )])
}

/// Parse a JSON request body the way FastAPI does (422 on empty/invalid).
pub fn parse_body(bytes: &[u8]) -> Result<Value, ApiError> {
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Err(body_missing());
    }
    serde_json::from_slice::<Value>(bytes).map_err(|e| {
        ApiError::Validation(vec![err(
            "json_invalid",
            json!(["body", e.column().saturating_sub(1)]),
            "JSON decode error",
            json!({}),
            Some(json!({"error": e.to_string()})),
        )])
    })
}

#[derive(Clone, Copy, PartialEq)]
pub enum FieldKind {
    Str,
    Dict,
}

pub struct FieldSpec {
    pub name: &'static str,
    pub kind: FieldKind,
    /// `None` => required
    pub default: Option<Value>,
}

/// Validate a pydantic-like model body: returns the field map with defaults filled in.
pub fn validate_model(body: &Value, fields: &[FieldSpec]) -> Result<Map<String, Value>, ApiError> {
    let Value::Object(obj) = body else {
        return Err(ApiError::Validation(vec![err(
            "model_attributes_type",
            json!(["body"]),
            "Input should be a valid dictionary or object to extract fields from",
            body.clone(),
            None,
        )]));
    };
    let mut out = Map::new();
    let mut errors = Vec::new();
    for f in fields {
        match obj.get(f.name) {
            None => match &f.default {
                Some(d) => {
                    out.insert(f.name.into(), d.clone());
                }
                None => errors.push(err(
                    "missing",
                    json!(["body", f.name]),
                    "Field required",
                    body.clone(),
                    None,
                )),
            },
            Some(v) => {
                let ok = match f.kind {
                    FieldKind::Str => v.is_string(),
                    FieldKind::Dict => v.is_object(),
                };
                if ok {
                    out.insert(f.name.into(), v.clone());
                } else {
                    let (kind, msg) = match f.kind {
                        FieldKind::Str => ("string_type", "Input should be a valid string"),
                        FieldKind::Dict => ("dict_type", "Input should be a valid dictionary"),
                    };
                    errors.push(err(kind, json!(["body", f.name]), msg, v.clone(), None));
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(ApiError::Validation(errors))
    }
}

/// `dict = Body(...)` (any JSON object).
pub fn validate_dict_body(body: &Value) -> Result<&Map<String, Value>, ApiError> {
    body.as_object().ok_or_else(|| {
        ApiError::Validation(vec![err(
            "dict_type",
            json!(["body"]),
            "Input should be a valid dictionary",
            body.clone(),
            None,
        )])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_bounds_errors() {
        let mut p = Params::new(Some("limit=0&offset=-5&x=abc"));
        assert_eq!(
            p.int(
                "limit",
                100,
                IntBounds {
                    ge: Some(1),
                    le: Some(10),
                    ..Default::default()
                }
            ),
            100
        );
        p.int(
            "offset",
            0,
            IntBounds {
                ge: Some(0),
                ..Default::default()
            },
        );
        p.opt_int("x", IntBounds::default());
        let kinds: Vec<_> = p
            .errors
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            kinds,
            ["greater_than_equal", "greater_than_equal", "int_parsing"]
        );
        assert_eq!(p.errors[0]["ctx"], json!({"ge": 1}));
        assert_eq!(p.errors[0]["input"], json!("0"));
    }

    #[test]
    fn last_value_wins_and_bool() {
        let mut p = Params::new(Some("limit=1&limit=7&refresh=YES"));
        assert_eq!(p.int("limit", 0, IntBounds::default()), 7);
        assert!(p.boolean("refresh", false));
        assert!(p.errors.is_empty());
    }

    #[test]
    fn model_validation() {
        let fields = [
            FieldSpec {
                name: "name",
                kind: FieldKind::Str,
                default: None,
            },
            FieldSpec {
                name: "layout_json",
                kind: FieldKind::Dict,
                default: Some(json!({})),
            },
        ];
        assert!(validate_model(&json!({"name": "a"}), &fields).is_ok());
        let e = validate_model(&json!({"layout_json": [1]}), &fields).unwrap_err();
        match e {
            ApiError::Validation(v) => {
                assert_eq!(v[0]["type"], "missing");
                assert_eq!(v[1]["type"], "dict_type");
            }
            _ => panic!(),
        }
        assert!(matches!(
            parse_body(b"").unwrap_err(),
            ApiError::Validation(_)
        ));
    }
}
