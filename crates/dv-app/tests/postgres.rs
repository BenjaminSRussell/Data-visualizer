//! PostgreSQL smoke test. Runs only when DV_TEST_POSTGRES_URL is set (CI service container), e.g.
//! `DV_TEST_POSTGRES_URL=postgresql://postgres:postgres@localhost:5432/postgres cargo test -p dv-app --test postgres`.
//! WARNING: drops and recreates the `public` schema of that database.

mod common;

use std::time::Duration;

use common::{app_from_db, repo_root};
use dv_app::config::Settings;
use dv_app::db::{apply_migrations, Db};
use serde_json::json;

const FIX_SEQUENCES: &str = "DO $$ DECLARE t text; BEGIN \
  FOREACH t IN ARRAY ARRAY['urls','classifications','page_metadata','patterns','crawl_sessions',\
  'dataset_registry','dashboards','saved_queries'] LOOP \
    EXECUTE format('SELECT setval(pg_get_serial_sequence(%L, ''id''), COALESCE((SELECT MAX(id) FROM %I), 1))', t, t); \
  END LOOP; END $$;";

#[tokio::test]
async fn postgres_smoke() {
    let Ok(url) = std::env::var("DV_TEST_POSTGRES_URL") else {
        eprintln!("DV_TEST_POSTGRES_URL not set; skipping PostgreSQL smoke test");
        return;
    };
    let db = Db::connect(&url, 4, Duration::from_secs(30)).await.unwrap();
    db.exec_script("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
        .await
        .unwrap();
    assert_eq!(apply_migrations(&db).await.unwrap().len(), 2);
    assert!(apply_migrations(&db).await.unwrap().is_empty());
    let seed = std::fs::read_to_string(repo_root().join("parity/app/seed.sql")).unwrap();
    db.exec_script(&seed).await.unwrap();
    db.exec_script(FIX_SEQUENCES).await.unwrap();

    let url2 = url.clone();
    let lookup = move |k: &str| (k == "DATABASE_URL").then(|| url2.clone());
    let app = app_from_db(db, Settings::from_lookup(&lookup).unwrap());

    let h = app.get("/api/health").await;
    assert_eq!(h.status, 200, "{}", h.text());
    assert!(h.json()["details"]["tables_available"].as_i64().unwrap() >= 13);

    let s = app.get("/api/stats").await.json();
    assert_eq!(s["total_urls"], 7);
    assert!(s["available_tables"]
        .as_array()
        .unwrap()
        .contains(&json!("urls")));

    let ds = app.get("/api/datasets").await.json();
    let tables: Vec<&str> = ds
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["table_name"].as_str().unwrap())
        .collect();
    assert!(tables.contains(&"schema_migrations") && tables.contains(&"urls"));

    let urls = app.get("/api/datasets/urls").await.json();
    assert_eq!(urls["total_count"], 7);
    assert_eq!(urls["data"][0]["id"], 1);
    assert!(urls["data"][0]["last_crawled"]
        .as_str()
        .unwrap()
        .starts_with("2024-01-01T10:00:00"));

    let pm = app
        .get("/api/datasets/page_metadata_with_urls")
        .await
        .json();
    assert_eq!(pm["data"][0]["has_images"], true);
    let by = app.get("/api/datasets/urls_by_domain").await.json();
    assert_eq!(by["data"][0]["domain"], "a.example");
    assert_eq!(by["data"][0]["url_count"], 3);
    assert!((by["data"][0]["success_rate"].as_f64().unwrap() - 66.666666).abs() < 1e-3);

    let csv = app.get("/api/datasets/urls.csv?limit=2").await;
    assert_eq!(csv.status, 200);
    assert!(csv.text().starts_with("id,url,domain,path,last_crawled"));

    assert_eq!(
        app.get("/api/urls?status_code=404").await.json()["total"],
        1
    );
    let d = app.get("/api/urls/1").await.json();
    assert_eq!(d["classifications"].as_array().unwrap().len(), 2);
    assert_eq!(d["page_metadata"]["has_images"], true);
    assert_eq!(
        app.get("/api/domains").await.json()["data"][0]["domain"],
        "a.example"
    );

    let reg = app.get("/api/registry").await.json();
    assert_eq!(reg["datasets"][1]["freshness"], "stale");
    let fired = app
        .send("POST", "/api/freshness/check", &[], None)
        .await
        .json();
    assert_eq!(fired, json!({"fired": ["old_ds"]}));
    let ct = [("content-type".to_string(), "application/json".to_string())];
    let reg_post = app
        .send(
            "POST",
            "/api/registry/register",
            &ct,
            Some(br#"{"name":"pg_ds","row_count":3,"sla_hours":2}"#.to_vec()),
        )
        .await;
    assert_eq!(reg_post.status, 200, "{}", reg_post.text());

    let dash = app
        .send(
            "POST",
            "/api/dashboards",
            &ct,
            Some(br#"{"name":"d","layout_json":{"a":[1]}}"#.to_vec()),
        )
        .await;
    assert_eq!(dash.status, 200, "{}", dash.text());
    assert!(dash.json()["id"].as_i64().unwrap() >= 3);
    let dashes = app.get("/api/dashboards").await.json();
    assert!(dashes["dashboards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["layout_json"] == json!({"a": [1]})));

    let run = app
        .send("POST", "/api/saved-queries/1/run", &[], None)
        .await;
    assert_eq!(run.json(), json!({"columns": ["n"], "rows": [{"n": 7}]}));
}
