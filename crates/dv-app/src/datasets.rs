//! Dynamic dataset management with SQL injection prevention and schema discovery
//! (port of `app/datasets.py`).

use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::cache::{cache_key, Cache};
use crate::db::{bind_named, Db, DbError, Dialect, Param, Row};

pub const MAX_LIMIT: i64 = 10_000;
pub const DEFAULT_LIMIT: i64 = 100;

#[derive(Debug, Clone, PartialEq)]
pub struct Dataset {
    pub name: String,
    pub description: String,
    pub table_name: String,
    pub sql_query: Option<String>,
    pub columns: Option<Vec<String>>,
    pub is_custom: bool,
}

#[derive(Debug)]
pub enum DatasetError {
    /// Python `ValueError` (unknown dataset, bad identifier, bad filter) -> HTTP 404.
    Value(String),
    Db(DbError),
}

impl From<DbError> for DatasetError {
    fn from(e: DbError) -> Self {
        DatasetError::Db(e)
    }
}

pub type Datasets = IndexMap<String, Dataset>;

/// `^[a-zA-Z_][a-zA-Z0-9_]*$`
pub fn validate_identifier(id: &str) -> bool {
    let mut chars = id.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    // Python's `$` also matches before a trailing newline; the app never relied on that.
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn validate_limit(limit: i64) -> i64 {
    if limit < 1 {
        DEFAULT_LIMIT
    } else if limit > MAX_LIMIT {
        MAX_LIMIT
    } else {
        limit
    }
}

pub fn validate_offset(offset: i64) -> i64 {
    offset.max(0)
}

/// Build a parameterised WHERE clause (`col = :filter_col AND ...`).
pub fn build_safe_where_clause(
    filters: &[(String, Value)],
    allowed_columns: Option<&[String]>,
) -> Result<(String, Vec<(String, Param)>), DatasetError> {
    if filters.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut parts = Vec::new();
    let mut params = Vec::new();
    for (col, value) in filters {
        if !validate_identifier(col) {
            return Err(DatasetError::Value(format!(
                "Invalid filter column name: {col}"
            )));
        }
        if let Some(allowed) = allowed_columns {
            if !allowed.iter().any(|a| a == col) {
                let mut sorted: Vec<&String> = allowed.iter().collect();
                sorted.sort();
                let listed: Vec<String> = sorted.iter().map(|s| format!("'{s}'")).collect();
                return Err(DatasetError::Value(format!(
                    "Unknown filter column '{col}'. Allowed: [{}]",
                    listed.join(", ")
                )));
            }
        }
        let name = format!("filter_{col}");
        parts.push(format!("{col} = :{name}"));
        params.push((name, Param::from_json(value)));
    }
    Ok((parts.join(" AND "), params))
}

fn allowed_columns(ds: &Dataset) -> Option<&[String]> {
    ds.columns.as_deref().filter(|c| !c.is_empty())
}

/// Stable ORDER BY column for pagination (#36).
pub fn default_order_by(ds: &Dataset) -> String {
    let cols: &[String] = ds.columns.as_deref().unwrap_or(&[]);
    for cand in ["id", "created_at", "url", "domain"] {
        if cols.iter().any(|c| c == cand) {
            return cand.to_string();
        }
    }
    cols.first().cloned().unwrap_or_else(|| "1".to_string())
}

fn predefined(
    key: &str,
    name: &str,
    desc: &str,
    table: &str,
    cols: &[&str],
    sql: &str,
) -> (String, Dataset) {
    (
        key.to_string(),
        Dataset {
            name: name.into(),
            description: desc.into(),
            table_name: table.into(),
            sql_query: Some(sql.to_string()),
            columns: Some(cols.iter().map(|s| s.to_string()).collect()),
            is_custom: true,
        },
    )
}

pub fn predefined_datasets() -> Datasets {
    let mut m = IndexMap::new();
    for (k, d) in [
        predefined(
            "urls_by_domain",
            "URLs by Domain",
            "URLs grouped by domain with counts",
            "urls",
            &["domain", "url_count", "file_types", "last_crawl", "success_rate"],
            "SELECT domain, COUNT(*) as url_count, COUNT(DISTINCT file_extension) as file_types, \
             MAX(last_crawled) as last_crawl, \
             AVG(CASE WHEN status_code = 200 THEN 1 ELSE 0 END) * 100 as success_rate \
             FROM urls WHERE domain IS NOT NULL GROUP BY domain ORDER BY url_count DESC",
        ),
        predefined(
            "classifications_with_urls",
            "URL Classifications",
            "Classified URLs with categories and confidence scores",
            "classifications",
            &["id", "category", "confidence", "model_version", "url", "domain", "created_at"],
            "SELECT c.id, c.category, c.confidence, c.model_version, u.url, u.domain, c.created_at \
             FROM classifications c JOIN urls u ON c.url_id = u.id ORDER BY c.created_at DESC",
        ),
        predefined(
            "page_metadata_with_urls",
            "Page Metadata",
            "Detailed page metadata including content analysis",
            "page_metadata",
            &[
                "id", "title", "description", "language", "word_count", "has_images", "has_videos",
                "has_forms", "url", "domain", "extracted_at",
            ],
            "SELECT pm.id, pm.title, pm.description, pm.language, pm.word_count, pm.has_images, \
             pm.has_videos, pm.has_forms, u.url, u.domain, pm.extracted_at \
             FROM page_metadata pm JOIN urls u ON pm.url_id = u.id ORDER BY pm.extracted_at DESC",
        ),
        predefined(
            "domain_statistics",
            "Domain Statistics",
            "Comprehensive domain-level statistics",
            "urls",
            &[
                "domain", "total_urls", "successful_urls", "error_urls", "unique_extensions",
                "first_crawl", "last_crawl", "html_percentage",
            ],
            "SELECT domain, COUNT(*) as total_urls, \
             COUNT(CASE WHEN status_code = 200 THEN 1 END) as successful_urls, \
             COUNT(CASE WHEN status_code >= 400 THEN 1 END) as error_urls, \
             COUNT(DISTINCT file_extension) as unique_extensions, \
             MIN(last_crawled) as first_crawl, MAX(last_crawled) as last_crawl, \
             AVG(CASE WHEN content_type LIKE 'text/html%' THEN 1 ELSE 0 END) * 100 as html_percentage \
             FROM urls WHERE domain IS NOT NULL GROUP BY domain HAVING COUNT(*) > 0 \
             ORDER BY total_urls DESC",
        ),
        predefined(
            "content_types_distribution",
            "Content Types Distribution",
            "Distribution of content types across all URLs",
            "urls",
            &["content_type", "count", "percentage"],
            "SELECT content_type, COUNT(*) as count, \
             COUNT(*) * 100.0 / SUM(COUNT(*)) OVER () as percentage \
             FROM urls WHERE content_type IS NOT NULL GROUP BY content_type ORDER BY count DESC",
        ),
        predefined(
            "status_codes_distribution",
            "HTTP Status Codes",
            "Distribution of HTTP status codes",
            "urls",
            &["status_code", "count", "percentage"],
            "SELECT status_code, COUNT(*) as count, \
             COUNT(*) * 100.0 / SUM(COUNT(*)) OVER () as percentage \
             FROM urls WHERE status_code IS NOT NULL GROUP BY status_code ORDER BY status_code",
        ),
    ] {
        m.insert(k, d);
    }
    m
}

async fn discover_tables(db: &Db) -> Vec<String> {
    let sql = match db.dialect() {
        Dialect::Sqlite => {
            "SELECT name AS table_name FROM sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' ORDER BY name"
        }
        Dialect::Postgres => {
            "SELECT table_name FROM information_schema.tables WHERE table_schema = current_schema() \
             AND table_type = 'BASE TABLE' ORDER BY table_name"
        }
    };
    match db.fetch_rows(sql, &[]).await {
        Ok(rows) => rows
            .iter()
            .filter_map(|r| {
                r.get("table_name")
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .collect(),
        Err(e) => {
            tracing::error!("Failed to discover tables: {e}");
            Vec::new()
        }
    }
}

async fn discover_columns(db: &Db, table: &str) -> Vec<String> {
    if !validate_identifier(table) {
        tracing::warn!("Invalid table name: {table}");
        return Vec::new();
    }
    let (sql, col) = match db.dialect() {
        Dialect::Sqlite => (
            "SELECT name AS column_name FROM pragma_table_info(?) ORDER BY cid",
            "column_name",
        ),
        Dialect::Postgres => (
            "SELECT column_name FROM information_schema.columns \
             WHERE table_schema = current_schema() AND table_name = CAST(? AS text) ORDER BY ordinal_position",
            "column_name",
        ),
    };
    match db.fetch_rows(sql, &[Param::text(table)]).await {
        Ok(rows) => rows
            .iter()
            .filter_map(|r| r.get(col).and_then(Value::as_str).map(String::from))
            .collect(),
        Err(e) => {
            tracing::error!("Failed to discover columns for {table}: {e}");
            Vec::new()
        }
    }
}

/// Datasets for every table in the database, keyed by lower-cased table name.
pub async fn create_dynamic_datasets(db: &Db) -> Datasets {
    let mut out = IndexMap::new();
    for table in discover_tables(db).await {
        let cols = discover_columns(db, &table).await;
        if cols.is_empty() {
            continue;
        }
        out.insert(
            table.to_lowercase(),
            Dataset {
                name: crate::pyfmt::py_title(&table.replace('_', " ")),
                description: format!("All data from {table} table"),
                table_name: table,
                sql_query: None,
                columns: Some(cols),
                is_custom: false,
            },
        );
    }
    out
}

/// Process-wide dataset registry with the same cache semantics as the Python module global.
#[derive(Default)]
pub struct DatasetRegistry {
    cached: RwLock<Option<Arc<Datasets>>>,
}

impl DatasetRegistry {
    pub async fn get_all(&self, db: &Db, force_refresh: bool) -> Arc<Datasets> {
        if !force_refresh {
            if let Some(c) = self.cached.read().await.as_ref() {
                return c.clone();
            }
        }
        let mut all = create_dynamic_datasets(db).await;
        for (k, v) in predefined_datasets() {
            all.insert(k, v);
        }
        let all = Arc::new(all);
        *self.cached.write().await = Some(all.clone());
        all
    }

    pub async fn refresh(&self, db: &Db) -> usize {
        *self.cached.write().await = None;
        self.get_all(db, true).await.len()
    }
}

fn not_found(name: &str) -> DatasetError {
    DatasetError::Value(format!("Dataset '{name}' not found"))
}

pub async fn execute_dataset_query(
    db: &Db,
    registry: &DatasetRegistry,
    cache: &Arc<Cache>,
    name: &str,
    limit: i64,
    offset: i64,
    filters: &[(String, Value)],
) -> Result<Vec<Row>, DatasetError> {
    let all = registry.get_all(db, false).await;
    let ds = all.get(name).ok_or_else(|| not_found(name))?;
    let (limit, offset) = (validate_limit(limit), validate_offset(offset));

    let filters_json: serde_json::Map<String, Value> = filters
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let key = cache_key(
        "dataset",
        &json!({"name": name, "limit": limit, "offset": offset, "filters": filters_json}),
    );
    if let Some(Value::Array(rows)) = cache.get_json(key.clone()).await {
        return Ok(rows
            .into_iter()
            .filter_map(|r| {
                if let Value::Object(m) = r {
                    Some(m)
                } else {
                    None
                }
            })
            .collect());
    }

    let (where_clause, mut params) = build_safe_where_clause(filters, allowed_columns(ds))?;
    let mut sql = if let Some(q) = &ds.sql_query {
        format!("SELECT * FROM ({q}) AS dataset_src")
    } else {
        if !validate_identifier(&ds.table_name) {
            return Err(DatasetError::Value(format!(
                "Invalid table name: {}",
                ds.table_name
            )));
        }
        let cols = ds
            .columns
            .as_ref()
            .map(|c| c.join(", "))
            .unwrap_or_else(|| "*".into());
        format!("SELECT {cols} FROM {}", ds.table_name)
    };
    if !where_clause.is_empty() {
        sql.push_str(&format!(" WHERE {where_clause}"));
    }
    if ds.sql_query.is_some() {
        sql.push_str(" ORDER BY 1");
    } else {
        let order = default_order_by(ds);
        if validate_identifier(&order) || order == "1" {
            sql.push_str(&format!(" ORDER BY {order}"));
        }
    }
    sql.push_str(" LIMIT :limit OFFSET :offset");
    params.push(("limit".into(), Param::Int(limit)));
    params.push(("offset".into(), Param::Int(offset)));

    let (sql, positional) = bind_named(&sql, &params)?;
    let rows = db.fetch_rows(&sql, &positional).await?;
    tracing::info!(
        "Query executed successfully: {name}, {} rows returned",
        rows.len()
    );
    cache
        .set_json(
            key,
            Value::Array(rows.iter().cloned().map(Value::Object).collect()),
        )
        .await;
    Ok(rows)
}

pub async fn get_dataset_count(
    db: &Db,
    registry: &DatasetRegistry,
    name: &str,
    filters: &[(String, Value)],
) -> Result<i64, DatasetError> {
    let all = registry.get_all(db, false).await;
    let ds = all.get(name).ok_or_else(|| not_found(name))?;
    let (where_clause, params) = build_safe_where_clause(filters, allowed_columns(ds))?;
    let mut sql = if let Some(q) = &ds.sql_query {
        format!("SELECT COUNT(*) as count FROM ({q}) as subquery")
    } else {
        if !validate_identifier(&ds.table_name) {
            return Err(DatasetError::Value(format!(
                "Invalid table name: {}",
                ds.table_name
            )));
        }
        format!("SELECT COUNT(*) as count FROM {}", ds.table_name)
    };
    if !where_clause.is_empty() {
        sql.push_str(&format!(" WHERE {where_clause}"));
    }
    let (sql, positional) = bind_named(&sql, &params)?;
    let count = db.scalar_i64(&sql, &positional).await?.unwrap_or(0);
    tracing::info!("Count query executed successfully: {name}, count={count}");
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn unknown_filter_column_raises() {
        let f = vec![("nope".to_string(), json!(1))];
        let e = build_safe_where_clause(&f, Some(&s(&["domain", "url"]))).unwrap_err();
        match e {
            DatasetError::Value(m) => {
                assert!(m.contains("Unknown filter column"), "{m}");
                assert!(m.contains("Allowed: ['domain', 'url']"), "{m}");
            }
            _ => panic!(),
        }
    }

    #[test]
    fn invalid_identifier_raises() {
        let f = vec![("domain;drop".to_string(), json!(1))];
        match build_safe_where_clause(&f, Some(&s(&["domain"]))).unwrap_err() {
            DatasetError::Value(m) => assert!(m.contains("Invalid filter column"), "{m}"),
            _ => panic!(),
        }
    }

    #[test]
    fn builds_params() {
        let f = vec![("domain".to_string(), json!("a.com"))];
        let (clause, params) = build_safe_where_clause(&f, Some(&s(&["domain", "url"]))).unwrap();
        assert!(clause.contains("domain = :filter_domain"));
        assert_eq!(
            params[0],
            ("filter_domain".to_string(), Param::text("a.com"))
        );
    }

    #[test]
    fn default_order_prefers_id() {
        let ds = Dataset {
            name: "t".into(),
            description: String::new(),
            table_name: "t".into(),
            sql_query: None,
            columns: Some(s(&["url", "id"])),
            is_custom: false,
        };
        assert_eq!(default_order_by(&ds), "id");
        let none = Dataset {
            columns: None,
            ..ds.clone()
        };
        assert_eq!(default_order_by(&none), "1");
        let first = Dataset {
            columns: Some(s(&["zeta", "alpha"])),
            ..ds
        };
        assert_eq!(default_order_by(&first), "zeta");
    }

    #[test]
    fn identifiers_and_limits() {
        assert!(validate_identifier("_a1"));
        assert!(!validate_identifier("1a"));
        assert!(!validate_identifier(""));
        assert!(!validate_identifier("a-b"));
        assert_eq!(validate_limit(0), DEFAULT_LIMIT);
        assert_eq!(validate_limit(MAX_LIMIT + 1), MAX_LIMIT);
        assert_eq!(validate_limit(7), 7);
        assert_eq!(validate_offset(-3), 0);
    }

    #[test]
    fn predefined_has_six_in_order() {
        let keys: Vec<_> = predefined_datasets().keys().cloned().collect();
        assert_eq!(keys[0], "urls_by_domain");
        assert_eq!(keys.len(), 6);
    }
}
