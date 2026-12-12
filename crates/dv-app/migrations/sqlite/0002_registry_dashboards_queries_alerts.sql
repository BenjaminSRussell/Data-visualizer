-- SQLite flavour of database/migrations/0002_registry_dashboards_queries_alerts.sql
CREATE TABLE IF NOT EXISTS dataset_registry (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT UNIQUE NOT NULL,
  source_uri TEXT,
  ingested_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  row_count BIGINT DEFAULT 0,
  schema_hash TEXT,
  sla_hours INTEGER DEFAULT 168
);

CREATE TABLE IF NOT EXISTS dashboards (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  layout_json TEXT NOT NULL DEFAULT '{}',
  owner TEXT DEFAULT 'local',
  updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS saved_queries (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  sql TEXT NOT NULL,
  owner TEXT DEFAULT 'local',
  created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS freshness_alerts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  dataset_name TEXT NOT NULL,
  fired_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  cleared_at TIMESTAMP,
  payload_json TEXT
);

CREATE UNIQUE INDEX IF NOT EXISTS freshness_alerts_open_uidx
  ON freshness_alerts (dataset_name)
  WHERE cleared_at IS NULL;
