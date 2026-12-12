//! REST API handlers (port of `app/api.py`).

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{header, HeaderValue, StatusCode};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

use crate::app::Shared;
use crate::datasets::{execute_dataset_query, get_dataset_count, DatasetError, MAX_LIMIT};
use crate::db::{Db, DbError, Dialect, Param, Row};
use crate::http::{
    check_int, json_response, parse_body, text_response, validate_dict_body, validate_model,
    ApiError, ApiResult, FieldKind, FieldSpec, IntBounds, Params,
};
use crate::pyfmt::{iso_aware, iso_naive, parse_ts_utc, py_dumps};

pub const CSV_EXPORT_MAX: i64 = 50_000;

fn ok(v: Value) -> ApiResult {
    Ok(json_response(StatusCode::OK, &v))
}

fn db_failure(what: &str, e: &DbError, public: &str) -> ApiError {
    tracing::error!("Database error {what}: {e}");
    ApiError::new(503, public)
}

fn col(r: &Row, name: &str) -> Value {
    r.get(name).cloned().unwrap_or(Value::Null)
}

/// ORM-style boolean: sqlite stores 0/1.
fn as_bool(v: Value) -> Value {
    match v {
        Value::Number(n) => Value::Bool(n.as_f64().unwrap_or(0.0) != 0.0),
        other => other,
    }
}

/// Postgres arrays arrive as JSON arrays; SQLite stores them as JSON text.
fn as_array(v: Value) -> Value {
    match &v {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(a @ Value::Array(_)) => a,
            _ => v,
        },
        _ => v,
    }
}

fn paged(total: i64, limit: i64, offset: i64, data: Vec<Value>) -> Value {
    json!({"total": total, "limit": limit, "offset": offset, "has_more": (offset + limit) < total, "data": data})
}

// ---------------------------------------------------------------------------------- root/health

pub async fn root(State(st): State<Shared>) -> ApiResult {
    ok(json!({
        "name": "Data Visualizer API",
        "version": st.settings.app_version,
        "description": st.settings.app_description,
        "endpoints": {
            "health": "/api/health",
            "datasets": "/api/datasets",
            "stats": "/api/stats",
            "docs": "/api/docs",
        },
    }))
}

fn table_count_sql(d: Dialect) -> &'static str {
    match d {
        Dialect::Postgres => {
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = 'public'"
        }
        Dialect::Sqlite => {
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"
        }
    }
}

pub async fn health(State(st): State<Shared>) -> ApiResult {
    let probe = async {
        st.db.ping().await?;
        st.db
            .scalar_i64(table_count_sql(st.db.dialect()), &[])
            .await
    };
    match probe.await {
        Ok(n) => ok(json!({
            "status": "healthy",
            "database": "connected",
            "details": {
                "tables_available": n.unwrap_or(0),
                "connection_pool": "active",
                "cache": st.cache.stats(),
                "redis_configured": st.cache.configured(),
            },
        })),
        Err(e) => {
            tracing::error!("Database health check failed: {e}");
            Err(ApiError::new(503, "Database connection failed"))
        }
    }
}

// ---------------------------------------------------------------------------------- datasets

pub async fn list_datasets(State(st): State<Shared>, RawQuery(q): RawQuery) -> ApiResult {
    let mut p = Params::new(q.as_deref());
    let refresh = p.boolean("refresh", false);
    p.finish()?;
    if refresh {
        st.datasets.refresh(&st.db).await;
    }
    let all = st.datasets.get_all(&st.db, false).await;
    ok(Value::Array(
        all.values()
            .map(|d| {
                json!({
                    "name": d.name,
                    "description": d.description,
                    "table_name": d.table_name,
                    "is_custom": d.is_custom,
                })
            })
            .collect(),
    ))
}

fn dataset_err(e: DatasetError, what: &str, fallback: &str) -> ApiError {
    match e {
        DatasetError::Value(m) => {
            tracing::warn!("Dataset error: {m}");
            ApiError::Http(StatusCode::NOT_FOUND, m)
        }
        DatasetError::Db(e) => db_failure(what, &e, fallback),
    }
}

/// Python `str(value)` as written by `csv.writer`.
fn csv_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn csv_quote(s: &str, single_column: bool) -> String {
    if s.contains([',', '"', '\r', '\n']) || (s.is_empty() && single_column) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// `csv.DictWriter(fieldnames=first row keys)` output (QUOTE_MINIMAL, `\r\n`).
pub fn rows_to_csv(rows: &[Row]) -> String {
    let Some(first) = rows.first() else {
        return String::new();
    };
    let header: Vec<&String> = first.keys().collect();
    let single = header.len() == 1;
    let mut out = String::new();
    let line = |cells: Vec<String>, out: &mut String| {
        out.push_str(
            &cells
                .iter()
                .map(|c| csv_quote(c, single))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    };
    line(header.iter().map(|h| h.to_string()).collect(), &mut out);
    for r in rows {
        line(
            header
                .iter()
                .map(|h| csv_cell(r.get(*h).unwrap_or(&Value::Null)))
                .collect(),
            &mut out,
        );
    }
    out
}

/// `/api/datasets/{name}` and `/api/datasets/{name}.csv`.
pub async fn dataset_or_csv(
    State(st): State<Shared>,
    Path(name): Path<String>,
    RawQuery(q): RawQuery,
) -> ApiResult {
    match name.strip_suffix(".csv").filter(|n| !n.is_empty()) {
        Some(n) => export_csv(&st, n, q.as_deref()).await,
        None => query_dataset(&st, &name, q.as_deref()).await,
    }
}

async fn export_csv(st: &Shared, name: &str, q: Option<&str>) -> ApiResult {
    let mut p = Params::new(q);
    let limit = p.int(
        "limit",
        CSV_EXPORT_MAX,
        IntBounds {
            ge: Some(1),
            le: Some(CSV_EXPORT_MAX),
            ..Default::default()
        },
    );
    let offset = p.int(
        "offset",
        0,
        IntBounds {
            ge: Some(0),
            ..Default::default()
        },
    );
    p.finish()?;
    let what = format!("exporting dataset {name}");
    get_dataset_count(&st.db, &st.datasets, name, &[])
        .await
        .map_err(|e| dataset_err(e, &what, "Database query failed"))?;
    let rows = execute_dataset_query(&st.db, &st.datasets, &st.cache, name, limit, offset, &[])
        .await
        .map_err(|e| dataset_err(e, &what, "Database query failed"))?;
    let mut r = text_response(
        StatusCode::OK,
        "text/csv; charset=utf-8",
        rows_to_csv(&rows),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}.csv\"")) {
        r.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

async fn query_dataset(st: &Shared, name: &str, q: Option<&str>) -> ApiResult {
    let mut p = Params::new(q);
    let limit = p.int(
        "limit",
        100,
        IntBounds {
            ge: Some(1),
            le: Some(MAX_LIMIT),
            ..Default::default()
        },
    );
    let offset = p.int(
        "offset",
        0,
        IntBounds {
            ge: Some(0),
            ..Default::default()
        },
    );
    p.finish()?;
    let what = format!("querying dataset {name}");
    let total = get_dataset_count(&st.db, &st.datasets, name, &[])
        .await
        .map_err(|e| dataset_err(e, &what, "Database query failed"))?;
    let rows = execute_dataset_query(&st.db, &st.datasets, &st.cache, name, limit, offset, &[])
        .await
        .map_err(|e| dataset_err(e, &what, "Database query failed"))?;
    ok(json!({
        "dataset": name,
        "total_count": total,
        "limit": limit,
        "offset": offset,
        "data": rows,
        "has_more": (offset + limit) < total,
    }))
}

// ------------------------------------------------------------------------------------- stats

pub async fn stats(State(st): State<Shared>) -> ApiResult {
    async fn count(db: &Db, sql: &str) -> i64 {
        match db.scalar_i64(sql, &[]).await {
            Ok(n) => n.unwrap_or(0),
            Err(_) => {
                tracing::warn!("Failed to count: {sql}");
                0
            }
        }
    }
    let urls = count(&st.db, "SELECT COUNT(id) FROM urls").await;
    let cls = count(&st.db, "SELECT COUNT(id) FROM classifications").await;
    let pats = count(&st.db, "SELECT COUNT(id) FROM patterns").await;
    let sess = count(&st.db, "SELECT COUNT(id) FROM crawl_sessions").await;
    let doms = count(&st.db, "SELECT COUNT(DISTINCT domain) FROM urls").await;
    let tables_sql = match st.db.dialect() {
        Dialect::Postgres => {
            "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' ORDER BY table_name"
        }
        Dialect::Sqlite => {
            "SELECT name AS table_name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
        }
    };
    let tables: Vec<Value> = st
        .db
        .fetch_rows(tables_sql, &[])
        .await
        .map(|rows| rows.iter().map(|r| col(r, "table_name")).collect())
        .unwrap_or_default();
    ok(json!({
        "total_urls": urls,
        "total_classifications": cls,
        "total_patterns": pats,
        "total_sessions": sess,
        "domains_count": doms,
        "available_tables": tables,
    }))
}

// -------------------------------------------------------------------------------------- urls

const LIMIT_500: IntBounds = IntBounds {
    gt: None,
    ge: Some(1),
    le: Some(500),
};
const OFFSET_0: IntBounds = IntBounds {
    gt: None,
    ge: Some(0),
    le: None,
};

pub async fn list_urls(State(st): State<Shared>, RawQuery(q): RawQuery) -> ApiResult {
    let mut p = Params::new(q.as_deref());
    let limit = p.int("limit", 50, LIMIT_500);
    let offset = p.int("offset", 0, OFFSET_0);
    let domain = p.opt_str("domain", 255);
    let status = p.opt_int(
        "status_code",
        IntBounds {
            ge: Some(100),
            le: Some(599),
            ..Default::default()
        },
    );
    p.finish()?;

    let mut wheres = Vec::new();
    let mut params = Vec::new();
    if let Some(d) = domain.filter(|d| !d.is_empty()) {
        wheres.push("domain = ?");
        params.push(Param::Text(d));
    }
    if let Some(s) = status {
        wheres.push("status_code = CAST(? AS BIGINT)");
        params.push(Param::Int(s));
    }
    let clause = if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    };
    let fail = |e: DbError| db_failure("listing URLs", &e, "Failed to retrieve URLs");
    let total = st
        .db
        .scalar_i64(&format!("SELECT COUNT(*) FROM urls{clause}"), &params)
        .await
        .map_err(fail)?
        .unwrap_or(0);
    let mut page = params.clone();
    page.push(Param::Int(limit));
    page.push(Param::Int(offset));
    let rows = st
        .db
        .fetch_rows(
            &format!(
                "SELECT id, url, domain, status_code, content_type, last_crawled FROM urls{clause} \
                 ORDER BY id LIMIT ? OFFSET ?"
            ),
            &page,
        )
        .await
        .map_err(fail)?;
    let data = rows
        .iter()
        .map(|r| {
            json!({
                "id": col(r, "id"),
                "url": col(r, "url"),
                "domain": col(r, "domain"),
                "status_code": col(r, "status_code"),
                "content_type": col(r, "content_type"),
                "last_crawled": iso_naive(&col(r, "last_crawled")),
            })
        })
        .collect();
    ok(paged(total, limit, offset, data))
}

pub async fn url_details(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let mut errors = Vec::new();
    let uid = check_int(
        &mut errors,
        json!(["path", "url_id"]),
        &id,
        IntBounds {
            gt: Some(0),
            ..Default::default()
        },
    );
    let Some(uid) = uid else {
        return Err(ApiError::Validation(errors));
    };

    let fail = |e: DbError| db_failure("getting URL details", &e, "Failed to retrieve URL details");
    let rows = st
        .db
        .fetch_rows(
            "SELECT id, url, domain, path, status_code, content_type, file_extension, last_crawled, \
             created_at, updated_at FROM urls WHERE id = CAST(? AS BIGINT)",
            &[Param::Int(uid)],
        )
        .await
        .map_err(fail)?;
    let Some(u) = rows.first() else {
        return Err(ApiError::Http(
            StatusCode::NOT_FOUND,
            format!("URL with ID {uid} not found"),
        ));
    };
    let cls = st
        .db
        .fetch_rows(
            "SELECT category, confidence, model_version, created_at FROM classifications \
             WHERE url_id = CAST(? AS BIGINT) ORDER BY id",
            &[Param::Int(uid)],
        )
        .await
        .map_err(fail)?;
    let pm = st
        .db
        .fetch_rows(
            "SELECT title, description, keywords, language, word_count, has_images, has_videos, \
             has_forms, extracted_at FROM page_metadata WHERE url_id = CAST(? AS BIGINT) ORDER BY id",
            &[Param::Int(uid)],
        )
        .await
        .map_err(fail)?;
    let page_metadata = pm.first().map(|m| {
        json!({
            "title": col(m, "title"),
            "description": col(m, "description"),
            "keywords": as_array(col(m, "keywords")),
            "language": col(m, "language"),
            "word_count": col(m, "word_count"),
            "has_images": as_bool(col(m, "has_images")),
            "has_videos": as_bool(col(m, "has_videos")),
            "has_forms": as_bool(col(m, "has_forms")),
            "extracted_at": iso_naive(&col(m, "extracted_at")),
        })
    });
    ok(json!({
        "id": col(u, "id"),
        "url": col(u, "url"),
        "domain": col(u, "domain"),
        "path": col(u, "path"),
        "status_code": col(u, "status_code"),
        "content_type": col(u, "content_type"),
        "file_extension": col(u, "file_extension"),
        "last_crawled": iso_naive(&col(u, "last_crawled")),
        "created_at": iso_naive(&col(u, "created_at")),
        "updated_at": iso_naive(&col(u, "updated_at")),
        "classifications": cls.iter().map(|c| json!({
            "category": col(c, "category"),
            "confidence": col(c, "confidence"),
            "model_version": col(c, "model_version"),
            "created_at": iso_naive(&col(c, "created_at")),
        })).collect::<Vec<_>>(),
        "page_metadata": page_metadata,
    }))
}

pub async fn list_domains(State(st): State<Shared>, RawQuery(q): RawQuery) -> ApiResult {
    let mut p = Params::new(q.as_deref());
    let limit = p.int("limit", 50, LIMIT_500);
    let offset = p.int("offset", 0, OFFSET_0);
    p.finish()?;
    let fail = |e: DbError| db_failure("listing domains", &e, "Failed to retrieve domains");
    let total = st
        .db
        .scalar_i64("SELECT COUNT(*) FROM (SELECT domain FROM urls WHERE domain IS NOT NULL GROUP BY domain) g", &[])
        .await
        .map_err(fail)?
        .unwrap_or(0);
    let rows = st
        .db
        .fetch_rows(
            "SELECT domain, COUNT(id) AS url_count FROM urls WHERE domain IS NOT NULL GROUP BY domain \
             ORDER BY COUNT(id) DESC, domain LIMIT ? OFFSET ?",
            &[Param::Int(limit), Param::Int(offset)],
        )
        .await
        .map_err(fail)?;
    let data = rows
        .iter()
        .map(|r| json!({"domain": col(r, "domain"), "url_count": col(r, "url_count")}))
        .collect();
    ok(paged(total, limit, offset, data))
}

// ----------------------------------------------------------------------------- patterns/sessions

pub async fn pattern_types(State(st): State<Shared>) -> ApiResult {
    let rows = st
        .db
        .fetch_rows(
            "SELECT DISTINCT pattern_type FROM patterns WHERE pattern_type IS NOT NULL ORDER BY pattern_type",
            &[],
        )
        .await;
    match rows {
        Ok(rows) => ok(json!({
            "types": rows.iter().map(|r| col(r, "pattern_type"))
                .filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)).collect::<Vec<_>>()
        })),
        Err(e) => {
            tracing::warn!("Failed to list pattern types: {e}");
            ok(json!({"types": []}))
        }
    }
}

pub async fn list_patterns(State(st): State<Shared>, RawQuery(q): RawQuery) -> ApiResult {
    let mut p = Params::new(q.as_deref());
    let ptype = p.opt_str("pattern_type", 50);
    let limit = p.int("limit", 50, LIMIT_500);
    let offset = p.int("offset", 0, OFFSET_0);
    p.finish()?;
    let (clause, mut params) = match ptype.filter(|t| !t.is_empty()) {
        Some(t) => (" WHERE pattern_type = ?", vec![Param::Text(t)]),
        None => ("", vec![]),
    };
    let fail = |e: DbError| db_failure("listing patterns", &e, "Failed to retrieve patterns");
    let total = st
        .db
        .scalar_i64(&format!("SELECT COUNT(*) FROM patterns{clause}"), &params)
        .await
        .map_err(fail)?
        .unwrap_or(0);
    params.push(Param::Int(limit));
    params.push(Param::Int(offset));
    let rows = st
        .db
        .fetch_rows(
            &format!(
                "SELECT id, pattern_type, pattern_value, frequency, confidence, discovered_at \
                 FROM patterns{clause} ORDER BY frequency DESC, id LIMIT ? OFFSET ?"
            ),
            &params,
        )
        .await
        .map_err(fail)?;
    let data = rows
        .iter()
        .map(|r| {
            json!({
                "id": col(r, "id"),
                "pattern_type": col(r, "pattern_type"),
                "pattern_value": col(r, "pattern_value"),
                "frequency": col(r, "frequency"),
                "confidence": col(r, "confidence"),
                "discovered_at": iso_naive(&col(r, "discovered_at")),
            })
        })
        .collect();
    ok(paged(total, limit, offset, data))
}

pub async fn list_sessions(State(st): State<Shared>, RawQuery(q): RawQuery) -> ApiResult {
    let mut p = Params::new(q.as_deref());
    let status = p.opt_str("status", 50);
    let limit = p.int("limit", 50, LIMIT_500);
    let offset = p.int("offset", 0, OFFSET_0);
    p.finish()?;
    let (clause, mut params) = match status.filter(|t| !t.is_empty()) {
        Some(t) => (" WHERE status = ?", vec![Param::Text(t)]),
        None => ("", vec![]),
    };
    let fail = |e: DbError| db_failure("listing sessions", &e, "Failed to retrieve sessions");
    let total = st
        .db
        .scalar_i64(
            &format!("SELECT COUNT(*) FROM crawl_sessions{clause}"),
            &params,
        )
        .await
        .map_err(fail)?
        .unwrap_or(0);
    params.push(Param::Int(limit));
    params.push(Param::Int(offset));
    let rows = st
        .db
        .fetch_rows(
            &format!(
                "SELECT id, session_id, total_urls, processed_urls, failed_urls, started_at, completed_at, \
                 status FROM crawl_sessions{clause} ORDER BY started_at DESC, id LIMIT ? OFFSET ?"
            ),
            &params,
        )
        .await
        .map_err(fail)?;
    let data = rows
        .iter()
        .map(|r| {
            json!({
                "id": col(r, "id"),
                "session_id": col(r, "session_id"),
                "total_urls": col(r, "total_urls"),
                "processed_urls": col(r, "processed_urls"),
                "failed_urls": col(r, "failed_urls"),
                "started_at": iso_naive(&col(r, "started_at")),
                "completed_at": iso_naive(&col(r, "completed_at")),
                "status": col(r, "status"),
            })
        })
        .collect();
    ok(paged(total, limit, offset, data))
}

// ------------------------------------------------------------------------------------ registry

/// Registry entries with freshness (`[]` when the table is unavailable).
async fn registry_entries(db: &Db) -> Vec<Value> {
    let Ok(rows) = db
        .fetch_rows(
            "SELECT name, source_uri, ingested_at, row_count, schema_hash, sla_hours \
             FROM dataset_registry ORDER BY name",
            &[],
        )
        .await
    else {
        return Vec::new();
    };
    let now = Utc::now();
    rows.iter()
        .map(|r| {
            let sla = col(r, "sla_hours")
                .as_i64()
                .filter(|s| *s != 0)
                .unwrap_or(168);
            let ingested = col(r, "ingested_at").as_str().and_then(parse_ts_utc);
            let stale = ingested
                .map(|t| now - t > Duration::hours(sla))
                .unwrap_or(false);
            json!({
                "name": col(r, "name"),
                "source_uri": col(r, "source_uri"),
                "ingested_at": ingested.map(|t| iso_aware(&t)),
                "row_count": col(r, "row_count"),
                "schema_hash": col(r, "schema_hash"),
                "sla_hours": sla,
                "freshness": if stale { "stale" } else { "fresh" },
            })
        })
        .collect()
}

pub async fn list_registry(State(st): State<Shared>) -> ApiResult {
    ok(json!({"datasets": registry_entries(&st.db).await}))
}

/// Python `int(x or 0)`.
fn py_int_or_zero(v: Option<&Value>) -> Result<i64, ApiError> {
    let bad = |m: &str| ApiError::Internal(m.to_string());
    match v {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Bool(b)) => Ok(i64::from(*b)),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .ok_or_else(|| bad("int() overflow")),
        Some(Value::String(s)) if s.is_empty() => Ok(0),
        Some(Value::String(s)) => s
            .trim()
            .replace('_', "")
            .parse::<i64>()
            .map_err(|_| bad("invalid literal for int()")),
        Some(Value::Array(a)) if a.is_empty() => Ok(0),
        Some(Value::Object(o)) if o.is_empty() => Ok(0),
        Some(_) => Err(bad("int() argument must be a string or a number")),
    }
}

fn opt_text_param(v: Option<&Value>) -> Param {
    match v {
        None | Some(Value::Null) => Param::Null,
        Some(Value::String(s)) => Param::Text(s.clone()),
        Some(other) => Param::Text(other.to_string()),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub async fn register_dataset(State(st): State<Shared>, body: Bytes) -> ApiResult {
    let body = parse_body(&body)?;
    let payload = validate_dict_body(&body)?;
    if !truthy(payload.get("name")) {
        return Err(ApiError::new(400, "name required"));
    }
    let name = payload["name"].clone();
    let params = [
        match &name {
            Value::String(s) => Param::Text(s.clone()),
            other => Param::Text(other.to_string()),
        },
        opt_text_param(payload.get("source_uri")),
        Param::Int(py_int_or_zero(payload.get("row_count"))?),
        opt_text_param(payload.get("schema_hash")),
        Param::Int(match py_int_or_zero(payload.get("sla_hours"))? {
            0 => 168,
            n => n,
        }),
    ];
    st.db
        .execute(
            "INSERT INTO dataset_registry (name, source_uri, row_count, schema_hash, sla_hours) \
             VALUES (?, ?, CAST(? AS BIGINT), ?, CAST(CAST(? AS BIGINT) AS INTEGER)) \
             ON CONFLICT (name) DO UPDATE SET source_uri = EXCLUDED.source_uri, \
             row_count = EXCLUDED.row_count, schema_hash = EXCLUDED.schema_hash, \
             sla_hours = EXCLUDED.sla_hours, ingested_at = CURRENT_TIMESTAMP",
            &params,
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    ok(json!({"ok": true, "name": name}))
}

// ----------------------------------------------------------------------------------- dashboards

fn json_cast(d: Dialect) -> &'static str {
    match d {
        Dialect::Postgres => "CAST(CAST(? AS text) AS jsonb)",
        Dialect::Sqlite => "?",
    }
}

pub async fn list_dashboards(State(st): State<Shared>) -> ApiResult {
    let rows = st
        .db
        .fetch_rows(
            "SELECT id, name, layout_json, owner, updated_at FROM dashboards ORDER BY updated_at DESC, id",
            &[],
        )
        .await;
    let Ok(rows) = rows else {
        return ok(json!({"dashboards": []}));
    };
    if rows.is_empty() {
        return ok(json!({"dashboards": [], "empty": true}));
    }
    let list: Vec<Value> = rows
        .iter()
        .map(|r| {
            let layout = match col(r, "layout_json") {
                Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                other => other,
            };
            json!({
                "id": col(r, "id"),
                "name": col(r, "name"),
                "layout_json": layout,
                "owner": col(r, "owner"),
                "updated_at": iso_naive(&col(r, "updated_at")),
            })
        })
        .collect();
    ok(json!({"dashboards": list}))
}

pub async fn save_dashboard(State(st): State<Shared>, body: Bytes) -> ApiResult {
    let body = parse_body(&body)?;
    let f = validate_model(
        &body,
        &[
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
            FieldSpec {
                name: "owner",
                kind: FieldKind::Str,
                default: Some(json!("local")),
            },
        ],
    )?;
    let sql = format!(
        "INSERT INTO dashboards (name, layout_json, owner) VALUES (?, {}, ?) RETURNING id",
        json_cast(st.db.dialect())
    );
    let id = st
        .db
        .scalar_i64(
            &sql,
            &[
                Param::Text(f["name"].as_str().unwrap_or("").into()),
                Param::Text(py_dumps(&f["layout_json"], false)),
                Param::Text(f["owner"].as_str().unwrap_or("").into()),
            ],
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    ok(json!({"id": id, "name": f["name"]}))
}

// -------------------------------------------------------------------------------- saved queries

pub async fn list_saved_queries(State(st): State<Shared>) -> ApiResult {
    let rows = st
        .db
        .fetch_rows(
            "SELECT id, name, sql, owner, created_at FROM saved_queries ORDER BY id DESC",
            &[],
        )
        .await;
    let Ok(rows) = rows else {
        return ok(json!({"queries": []}));
    };
    ok(json!({"queries": rows.iter().map(|r| json!({
        "id": col(r, "id"),
        "name": col(r, "name"),
        "sql": col(r, "sql"),
        "owner": col(r, "owner"),
        "created_at": iso_naive(&col(r, "created_at")),
    })).collect::<Vec<_>>()}))
}

/// The cheap lint of `create_saved_query`; returns the 400 detail on rejection.
pub fn lint_saved_sql(sql: &str) -> Result<(), &'static str> {
    if sql.is_empty() {
        return Err("sql required");
    }
    let lowered = sql.to_lowercase();
    if [
        ";--",
        " drop ",
        " delete ",
        " truncate ",
        " alter ",
        " insert ",
        " update ",
    ]
    .iter()
    .any(|x| lowered.contains(x))
    {
        return Err("mutating SQL rejected");
    }
    if sql.trim_end_matches(';').contains(';') {
        return Err("multiple statements rejected");
    }
    Ok(())
}

pub async fn create_saved_query(State(st): State<Shared>, body: Bytes) -> ApiResult {
    let body = parse_body(&body)?;
    let f = validate_model(
        &body,
        &[
            FieldSpec {
                name: "name",
                kind: FieldKind::Str,
                default: None,
            },
            FieldSpec {
                name: "sql",
                kind: FieldKind::Str,
                default: None,
            },
            FieldSpec {
                name: "owner",
                kind: FieldKind::Str,
                default: Some(json!("local")),
            },
        ],
    )?;
    let sql = f["sql"].as_str().unwrap_or("").trim().to_string();
    lint_saved_sql(&sql).map_err(|m| ApiError::new(400, m))?;
    let id = st
        .db
        .scalar_i64(
            "INSERT INTO saved_queries (name, sql, owner) VALUES (?, ?, ?) RETURNING id",
            &[
                Param::Text(f["name"].as_str().unwrap_or("").into()),
                Param::Text(sql),
                Param::Text(f["owner"].as_str().unwrap_or("").into()),
            ],
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    ok(json!({"id": id}))
}

pub async fn run_saved_query(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let mut errors = Vec::new();
    let qid = check_int(
        &mut errors,
        json!(["path", "query_id"]),
        &id,
        IntBounds::default(),
    );
    let Some(qid) = qid else {
        return Err(ApiError::Validation(errors));
    };
    let internal = |e: DbError| ApiError::Internal(e.to_string());

    let rows = st
        .db
        .fetch_rows(
            "SELECT sql FROM saved_queries WHERE id = CAST(? AS BIGINT)",
            &[Param::Int(qid)],
        )
        .await
        .map_err(internal)?;
    let Some(row) = rows.first() else {
        return Err(ApiError::new(404, "query not found"));
    };
    let sql = col(row, "sql").as_str().unwrap_or("").to_string();
    if !sql.to_lowercase().trim_start().starts_with("select") {
        return Err(ApiError::new(400, "only SELECT runnable"));
    }
    let body = sql.trim_end().trim_end_matches(';');
    let columns = st.db.columns_of(body).await.map_err(internal)?;
    let data = st
        .db
        .fetch_rows(
            &format!("SELECT * FROM ({body}\n) AS dv_run LIMIT 200"),
            &[],
        )
        .await
        .map_err(internal)?;
    ok(json!({"columns": columns, "rows": data}))
}

// -------------------------------------------------------------------------------------- freshness

pub async fn freshness_check(State(st): State<Shared>) -> ApiResult {
    let internal = |e: DbError| ApiError::Internal(e.to_string());
    let entries = registry_entries(&st.db).await;
    let mut tx = st.db.begin().await.map_err(internal)?;
    let mut fired = Vec::new();
    let insert = format!(
        "INSERT INTO freshness_alerts (dataset_name, payload_json) VALUES (?, {})",
        json_cast(st.db.dialect())
    );
    for ds in entries {
        let name = ds["name"].as_str().unwrap_or("").to_string();
        if ds["freshness"] != "stale" {
            tx.execute(
                "UPDATE freshness_alerts SET cleared_at = CURRENT_TIMESTAMP \
                 WHERE dataset_name = ? AND cleared_at IS NULL",
                &[Param::text(&name)],
            )
            .await
            .map_err(internal)?;
            continue;
        }
        let open = tx
            .fetch_rows(
                "SELECT id FROM freshness_alerts WHERE dataset_name = ? AND cleared_at IS NULL",
                &[Param::text(&name)],
            )
            .await
            .map_err(internal)?;
        if !open.is_empty() {
            continue;
        }
        let payload = json!({"text": format!("Dataset {name} is stale"), "dataset": ds});
        let body = py_dumps(&payload, false);
        tx.execute(&insert, &[Param::text(&name), Param::Text(body.clone())])
            .await
            .map_err(internal)?;
        if let Some(url) = st.settings.freshness_webhook.clone() {
            let _ = tokio::task::spawn_blocking(move || post_webhook(&url, &body)).await;
        }
        fired.push(name);
    }
    tx.commit().await.map_err(internal)?;
    ok(json!({"fired": fired}))
}

/// Best-effort webhook POST (5 s timeout, errors ignored — same as the Python original).
pub fn post_webhook(url: &str, body: &str) {
    let sent = ureq::post(url)
        .timeout(std::time::Duration::from_secs(5))
        .set("Content-Type", "application/json")
        .send_string(body);
    if let Ok(resp) = sent {
        let _ = resp.into_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quoting_and_values() {
        let mut a = Row::new();
        a.insert("id".into(), json!(1));
        a.insert("url".into(), json!("https://a.example/"));
        let mut b = Row::new();
        b.insert("id".into(), json!(2));
        b.insert("url".into(), json!("x,\"y\"\nz"));
        let csv = rows_to_csv(&[a, b]);
        assert_eq!(
            csv,
            "id,url\r\n1,https://a.example/\r\n2,\"x,\"\"y\"\"\nz\"\r\n"
        );
        assert_eq!(rows_to_csv(&[]), "");
        let mut c = Row::new();
        c.insert("v".into(), json!(null));
        c.insert("b".into(), json!(true));
        c.insert("f".into(), json!(50.0));
        assert_eq!(rows_to_csv(&[c]), "v,b,f\r\n,True,50.0\r\n");
    }

    #[test]
    fn saved_query_lint_logic() {
        assert_eq!(lint_saved_sql(""), Err("sql required"));
        assert_eq!(
            lint_saved_sql("select 1 where x drop table"),
            Err("mutating SQL rejected")
        );
        assert_eq!(
            lint_saved_sql("select 1;-- x"),
            Err("mutating SQL rejected")
        );
        assert_eq!(
            lint_saved_sql("select 1; select 2"),
            Err("multiple statements rejected")
        );
        // a bare leading keyword has no surrounding spaces, so it passes the lint (run rejects it)
        assert_eq!(lint_saved_sql("DELETE FROM urls"), Ok(()));
        assert_eq!(lint_saved_sql("select 1;"), Ok(()));
    }

    #[test]
    fn python_int_semantics() {
        assert_eq!(py_int_or_zero(Some(&json!("12"))).unwrap(), 12);
        assert_eq!(py_int_or_zero(Some(&json!(null))).unwrap(), 0);
        assert_eq!(py_int_or_zero(Some(&json!(3.9))).unwrap(), 3);
        assert!(py_int_or_zero(Some(&json!("abc"))).is_err());
    }
}
