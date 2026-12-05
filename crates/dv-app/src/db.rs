//! Database layer: SQLite and PostgreSQL behind one small dynamic-row API.
//!
//! SQL is written with `?` placeholders and rewritten to `$n` for PostgreSQL. PostgreSQL SELECTs
//! are wrapped in `to_json(...)` so that arbitrary column types come back as JSON in column order.

use sqlx::AssertSqlSafe;
use std::str::FromStr;
use std::time::Duration;

use serde_json::{Map, Value};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Column, PgPool, Postgres, Row as _, Sqlite, SqlitePool, Statement, TypeInfo, ValueRef};

pub type Row = Map<String, Value>;

#[derive(Debug, Clone)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DbError {}
impl From<sqlx::Error> for DbError {
    fn from(e: sqlx::Error) -> Self {
        DbError(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
    Null,
}

impl Param {
    pub fn text(s: impl Into<String>) -> Param {
        Param::Text(s.into())
    }
    pub fn opt_text(s: Option<String>) -> Param {
        s.map(Param::Text).unwrap_or(Param::Null)
    }
    /// Map a JSON value onto a bindable parameter.
    pub fn from_json(v: &Value) -> Param {
        match v {
            Value::Null => Param::Null,
            Value::Bool(b) => Param::Bool(*b),
            Value::Number(n) => match n.as_i64() {
                Some(i) => Param::Int(i),
                None => Param::Float(n.as_f64().unwrap_or(0.0)),
            },
            Value::String(s) => Param::Text(s.clone()),
            other => Param::Text(other.to_string()),
        }
    }
}

/// `valid_prefixes` of `app/database.py::_validate_database_url`.
pub fn validate_database_url(url: &str) -> bool {
    ["postgresql://", "postgresql+psycopg2://", "sqlite://"]
        .iter()
        .any(|p| url.starts_with(p))
}

#[derive(Clone)]
pub enum Db {
    Sqlite(SqlitePool),
    Pg(PgPool),
}

pub enum Tx {
    Sqlite(sqlx::Transaction<'static, Sqlite>),
    Pg(sqlx::Transaction<'static, Postgres>),
}

/// Rewrite `?` placeholders (outside single-quoted literals) to `$1, $2, ...`.
pub fn to_pg_placeholders(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 8);
    let (mut n, mut in_q) = (0, false);
    for c in sql.chars() {
        match c {
            '\'' => {
                in_q = !in_q;
                out.push(c);
            }
            '?' if !in_q => {
                n += 1;
                out.push_str(&format!("${n}"));
            }
            _ => out.push(c),
        }
    }
    out
}

/// Turn `:name` style SQL (SQLAlchemy `text()` flavour) into `?` placeholders plus ordered params.
pub fn bind_named(sql: &str, named: &[(String, Param)]) -> Result<(String, Vec<Param>), DbError> {
    let chars: Vec<char> = sql.chars().collect();
    let (mut out, mut params, mut i, mut in_q) = (String::new(), Vec::new(), 0, false);
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            in_q = !in_q;
        }
        let prev_colon = i > 0 && chars[i - 1] == ':';
        if c == ':'
            && !in_q
            && !prev_colon
            && i + 1 < chars.len()
            && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
        {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let name: String = chars[i + 1..j].iter().collect();
            let p = named.iter().find(|(k, _)| *k == name).ok_or_else(|| {
                DbError(format!("A value is required for bind parameter '{name}'"))
            })?;
            params.push(p.1.clone());
            out.push('?');
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    Ok((out, params))
}

macro_rules! bind_all {
    ($q:expr, $params:expr) => {{
        let mut q = $q;
        for p in $params {
            q = match p {
                Param::Int(i) => q.bind(*i),
                Param::Float(f) => q.bind(*f),
                Param::Text(s) => q.bind(s.clone()),
                Param::Bool(b) => q.bind(*b),
                Param::Null => q.bind(Option::<String>::None),
            };
        }
        q
    }};
}

fn f64_value(f: f64) -> Value {
    serde_json::Number::from_f64(f)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn sqlite_row(row: &sqlx::sqlite::SqliteRow) -> Row {
    let mut m = Map::new();
    for (i, col) in row.columns().iter().enumerate() {
        let v = match row.try_get_raw(i) {
            Ok(raw) if !raw.is_null() => {
                let tn = raw.type_info().name().to_string();
                match tn.as_str() {
                    t if t.contains("INT") || t == "BOOLEAN" => row
                        .try_get::<i64, _>(i)
                        .map(Value::from)
                        .unwrap_or(Value::Null),
                    "REAL" | "FLOAT" | "DOUBLE" => row
                        .try_get::<f64, _>(i)
                        .map(f64_value)
                        .unwrap_or(Value::Null),
                    "BLOB" => row
                        .try_get::<Vec<u8>, _>(i)
                        .map(|b| Value::String(hex::encode(b)))
                        .unwrap_or(Value::Null),
                    _ => row
                        .try_get::<String, _>(i)
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                }
            }
            _ => Value::Null,
        };
        m.insert(col.name().to_string(), v);
    }
    m
}

fn pg_wrap(sql: &str) -> String {
    format!(
        "SELECT to_json(dv_q) FROM ({}) dv_q",
        to_pg_placeholders(sql)
    )
}

fn pg_json_row(row: &sqlx::postgres::PgRow) -> Result<Row, DbError> {
    match row.try_get::<Value, _>(0)? {
        Value::Object(m) => Ok(m),
        _ => Err(DbError("unexpected non-object row".into())),
    }
}

fn pg_scalar(row: &sqlx::postgres::PgRow) -> Result<i64, DbError> {
    row.try_get::<i64, _>(0)
        .or_else(|_| row.try_get::<i32, _>(0).map(i64::from))
        .map_err(DbError::from)
}

impl Db {
    /// Connect from a SQLAlchemy-style `DATABASE_URL`.
    pub async fn connect(url: &str, pool_size: u32, timeout: Duration) -> Result<Db, DbError> {
        if !validate_database_url(url) {
            return Err(DbError(format!("Invalid DATABASE_URL format: {url}")));
        }
        if let Some(rest) = url.strip_prefix("sqlite://") {
            let path = rest.strip_prefix('/').unwrap_or(rest);
            let memory = path.is_empty() || path == ":memory:";
            let opts = if memory {
                SqliteConnectOptions::from_str("sqlite::memory:")?
            } else {
                SqliteConnectOptions::new()
                    .filename(path)
                    .create_if_missing(true)
            };
            let pool = SqlitePoolOptions::new()
                .max_connections(if memory { 1 } else { pool_size.min(8) })
                .acquire_timeout(timeout)
                .connect_with(opts)
                .await?;
            Ok(Db::Sqlite(pool))
        } else {
            let normalized = url.replacen("postgresql+psycopg2://", "postgresql://", 1);
            let opts = PgConnectOptions::from_str(&normalized)?;
            let pool = PgPoolOptions::new()
                .max_connections(pool_size)
                .acquire_timeout(timeout)
                .connect_with(opts)
                .await?;
            Ok(Db::Pg(pool))
        }
    }

    pub fn dialect(&self) -> Dialect {
        match self {
            Db::Sqlite(_) => Dialect::Sqlite,
            Db::Pg(_) => Dialect::Postgres,
        }
    }

    pub async fn fetch_rows(&self, sql: &str, params: &[Param]) -> Result<Vec<Row>, DbError> {
        match self {
            Db::Sqlite(p) => {
                let rows = bind_all!(sqlx::query(AssertSqlSafe(sql.to_string())), params)
                    .fetch_all(p)
                    .await?;
                Ok(rows.iter().map(sqlite_row).collect())
            }
            Db::Pg(p) => {
                let wrapped = pg_wrap(sql);
                let rows = bind_all!(sqlx::query(AssertSqlSafe(wrapped.clone())), params)
                    .fetch_all(p)
                    .await?;
                rows.iter().map(pg_json_row).collect()
            }
        }
    }

    /// First column of the first row as an integer (COUNT(*), `RETURNING id`, ...).
    pub async fn scalar_i64(&self, sql: &str, params: &[Param]) -> Result<Option<i64>, DbError> {
        match self {
            Db::Sqlite(p) => {
                let row = bind_all!(sqlx::query(AssertSqlSafe(sql.to_string())), params)
                    .fetch_optional(p)
                    .await?;
                row.map(|r| r.try_get::<i64, _>(0).map_err(DbError::from))
                    .transpose()
            }
            Db::Pg(p) => {
                let q = to_pg_placeholders(sql);
                let row = bind_all!(sqlx::query(AssertSqlSafe(q.clone())), params)
                    .fetch_optional(p)
                    .await?;
                row.as_ref().map(pg_scalar).transpose()
            }
        }
    }

    pub async fn execute(&self, sql: &str, params: &[Param]) -> Result<u64, DbError> {
        match self {
            Db::Sqlite(p) => Ok(
                bind_all!(sqlx::query(AssertSqlSafe(sql.to_string())), params)
                    .execute(p)
                    .await?
                    .rows_affected(),
            ),
            Db::Pg(p) => {
                let q = to_pg_placeholders(sql);
                Ok(bind_all!(sqlx::query(AssertSqlSafe(q.clone())), params)
                    .execute(p)
                    .await?
                    .rows_affected())
            }
        }
    }

    /// Execute a multi-statement script (migrations, seed files).
    pub async fn exec_script(&self, sql: &str) -> Result<(), DbError> {
        match self {
            Db::Sqlite(p) => sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
                .execute(p)
                .await
                .map(|_| ())?,
            Db::Pg(p) => sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
                .execute(p)
                .await
                .map(|_| ())?,
        }
        Ok(())
    }

    /// Output column names of a statement (works for empty result sets).
    pub async fn columns_of(&self, sql: &str) -> Result<Vec<String>, DbError> {
        use sqlx::Executor;
        match self {
            Db::Sqlite(p) => {
                let st = p
                    .prepare(sqlx::SqlSafeStr::into_sql_str(AssertSqlSafe(
                        sql.to_string(),
                    )))
                    .await?;
                Ok(st.columns().iter().map(|c| c.name().to_string()).collect())
            }
            Db::Pg(p) => {
                let q = to_pg_placeholders(sql);
                let st = p
                    .prepare(sqlx::SqlSafeStr::into_sql_str(AssertSqlSafe(q.clone())))
                    .await?;
                Ok(st.columns().iter().map(|c| c.name().to_string()).collect())
            }
        }
    }

    pub async fn begin(&self) -> Result<Tx, DbError> {
        Ok(match self {
            Db::Sqlite(p) => Tx::Sqlite(p.begin().await?),
            Db::Pg(p) => Tx::Pg(p.begin().await?),
        })
    }

    pub async fn ping(&self) -> Result<(), DbError> {
        self.scalar_i64("SELECT 1", &[]).await.map(|_| ())
    }
}

impl Tx {
    pub async fn fetch_rows(&mut self, sql: &str, params: &[Param]) -> Result<Vec<Row>, DbError> {
        match self {
            Tx::Sqlite(t) => {
                let rows = bind_all!(sqlx::query(AssertSqlSafe(sql.to_string())), params)
                    .fetch_all(&mut **t)
                    .await?;
                Ok(rows.iter().map(sqlite_row).collect())
            }
            Tx::Pg(t) => {
                let wrapped = pg_wrap(sql);
                let rows = bind_all!(sqlx::query(AssertSqlSafe(wrapped.clone())), params)
                    .fetch_all(&mut **t)
                    .await?;
                rows.iter().map(pg_json_row).collect()
            }
        }
    }

    pub async fn execute(&mut self, sql: &str, params: &[Param]) -> Result<u64, DbError> {
        match self {
            Tx::Sqlite(t) => Ok(
                bind_all!(sqlx::query(AssertSqlSafe(sql.to_string())), params)
                    .execute(&mut **t)
                    .await?
                    .rows_affected(),
            ),
            Tx::Pg(t) => {
                let q = to_pg_placeholders(sql);
                Ok(bind_all!(sqlx::query(AssertSqlSafe(q.clone())), params)
                    .execute(&mut **t)
                    .await?
                    .rows_affected())
            }
        }
    }

    pub async fn commit(self) -> Result<(), DbError> {
        match self {
            Tx::Sqlite(t) => t.commit().await?,
            Tx::Pg(t) => t.commit().await?,
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------- migrations

/// `(file name, SQL)` of the numbered migrations for a dialect, sorted by name.
pub fn migrations(dialect: Dialect) -> &'static [(&'static str, &'static str)] {
    match dialect {
        Dialect::Postgres => &[
            (
                "0001_initial.sql",
                include_str!("../migrations/postgres/0001_initial.sql"),
            ),
            (
                "0002_registry_dashboards_queries_alerts.sql",
                include_str!("../migrations/postgres/0002_registry_dashboards_queries_alerts.sql"),
            ),
        ],
        Dialect::Sqlite => &[
            (
                "0001_initial.sql",
                include_str!("../migrations/sqlite/0001_initial.sql"),
            ),
            (
                "0002_registry_dashboards_queries_alerts.sql",
                include_str!("../migrations/sqlite/0002_registry_dashboards_queries_alerts.sql"),
            ),
        ],
    }
}

/// Apply pending numbered migrations (port of `app/migrations.py::apply_migrations`).
pub async fn apply_migrations(db: &Db) -> Result<Vec<String>, DbError> {
    let create = match db.dialect() {
        Dialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS schema_migrations (version TEXT PRIMARY KEY, \
             applied_at TIMESTAMPTZ NOT NULL DEFAULT now())"
        }
        Dialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS schema_migrations (version TEXT PRIMARY KEY, \
             applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)"
        }
    };
    db.execute(create, &[]).await?;
    let existing: Vec<String> = db
        .fetch_rows("SELECT version FROM schema_migrations", &[])
        .await?
        .into_iter()
        .filter_map(|r| r.get("version").and_then(|v| v.as_str().map(String::from)))
        .collect();
    let mut applied = Vec::new();
    for (name, sql) in migrations(db.dialect()) {
        if existing.iter().any(|e| e == name) {
            continue;
        }
        match db {
            Db::Sqlite(p) => {
                let mut tx = p.begin().await?;
                sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("INSERT INTO schema_migrations(version) VALUES (?)")
                    .bind(*name)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
            Db::Pg(p) => {
                let mut tx = p.begin().await?;
                sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("INSERT INTO schema_migrations(version) VALUES ($1)")
                    .bind(*name)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
        }
        tracing::info!("Applied migration {name}");
        applied.push((*name).to_string());
    }
    Ok(applied)
}

/// Connection test with retries (port of `test_connection`).
pub async fn test_connection(db: &Db, max_retries: u32) -> bool {
    for attempt in 1..=max_retries {
        match db.ping().await {
            Ok(()) => return true,
            Err(e) => {
                tracing::warn!("Connection attempt {attempt}/{max_retries} failed: {e}");
                if attempt < max_retries {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders() {
        assert_eq!(
            to_pg_placeholders("a = ? AND b = '?' AND c = ?"),
            "a = $1 AND b = '?' AND c = $2"
        );
    }

    #[test]
    fn named_params() {
        let (sql, p) = bind_named(
            "SELECT 1 WHERE a = :filter_a AND x::text = 'q:z' LIMIT :limit",
            &[
                ("filter_a".into(), Param::Int(1)),
                ("limit".into(), Param::Int(5)),
            ],
        )
        .unwrap();
        assert_eq!(sql, "SELECT 1 WHERE a = ? AND x::text = 'q:z' LIMIT ?");
        assert_eq!(p, vec![Param::Int(1), Param::Int(5)]);
        assert!(bind_named("SELECT :missing", &[]).is_err());
    }

    #[test]
    fn url_validation() {
        assert!(validate_database_url("sqlite:///x.db"));
        assert!(validate_database_url("postgresql+psycopg2://u:p@h/db"));
        assert!(!validate_database_url("mysql://x"));
    }
}
