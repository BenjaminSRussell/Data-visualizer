"""Record golden responses from the ORIGINAL Python FastAPI app (app/).

Usage (from repo root, with fastapi sqlalchemy httpx jinja2 pyyaml pydantic
python-multipart sqlparse installed):

    python parity/app/gen_golden.py

Writes parity/app/requests.json (the fixed request list, shared with the Rust test)
and parity/app/golden/<scenario>.json (status + normalised body per request).

The Python app targets PostgreSQL. To exercise it on a seeded SQLite DB this
harness installs three tiny shims on the SQLAlchemy engine (the app code is
untouched): a now() SQL function, an attached `information_schema.tables`
(listing sqlite tables), and statement rewrites for `CAST(x AS jsonb)` and for
timestamp columns that the app calls .isoformat() on.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import sqlite3
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT))

SQLITE_MIGRATIONS = ROOT / "crates" / "dv-app" / "migrations" / "sqlite"
SEED = HERE / "seed.sql"
SECRET = "s3cret-token"

KEEP_HEADERS = [
    "content-type",
    "content-disposition",
    "access-control-allow-origin",
    "access-control-allow-credentials",
    "access-control-max-age",
    "access-control-allow-methods",
]


def R(id, path, method="GET", **kw):
    d = {"id": id, "method": method, "path": path}
    d.update(kw)
    return d


def build_requests():
    open_reqs = [
        # --- UI routes ---
        R("ui_index", "/"),
        R("ui_datasets_explorer", "/datasets-explorer"),
        R("ui_url_explorer", "/url-explorer"),
        R("ui_patterns", "/patterns"),
        R("ui_domains", "/domains"),
        R("ui_sessions", "/sessions"),
        R("ui_404_page", "/no-such-page"),
        R("static_missing", "/static/missing.css"),
        R("docs", "/docs", skip_body=True),
        R("redoc", "/redoc", skip_body=True),
        R("openapi", "/openapi.json", skip_body=True),
        # --- root / health / stats ---
        R("api_root", "/api/"),
        R("api_root_noslash", "/api"),
        R("ds_list_slash", "/api/datasets/"),
        R("api_health", "/api/health"),
        R("api_health_post", "/api/health", method="POST"),
        R("api_stats", "/api/stats"),
        R("api_unknown", "/api/nope"),
        # --- datasets ---
        R("ds_list", "/api/datasets"),
        R("ds_list_refresh", "/api/datasets?refresh=true"),
        R("ds_list_refresh_bad", "/api/datasets?refresh=maybe"),
        R("ds_urls", "/api/datasets/urls"),
        R("ds_urls_page", "/api/datasets/urls?limit=2&offset=1"),
        R("ds_urls_last_page", "/api/datasets/urls?limit=3&offset=4"),
        R("ds_limit_zero", "/api/datasets/urls?limit=0"),
        R("ds_limit_big", "/api/datasets/urls?limit=10001"),
        R("ds_limit_max", "/api/datasets/urls?limit=10000"),
        R("ds_limit_abc", "/api/datasets/urls?limit=abc"),
        R("ds_offset_neg", "/api/datasets/urls?offset=-1"),
        R("ds_multi_err", "/api/datasets/urls?limit=0&offset=-5"),
        R("ds_unknown", "/api/datasets/nope"),
        R("ds_classifications", "/api/datasets/classifications"),
        R("ds_page_metadata", "/api/datasets/page_metadata"),
        R("ds_patterns", "/api/datasets/patterns"),
        R("ds_crawl_sessions", "/api/datasets/crawl_sessions"),
        R("ds_schema_migrations", "/api/datasets/schema_migrations"),
        R("ds_categories_empty", "/api/datasets/categories"),
        R("ds_urls_by_domain", "/api/datasets/urls_by_domain"),
        R("ds_classifications_with_urls", "/api/datasets/classifications_with_urls"),
        R("ds_page_metadata_with_urls", "/api/datasets/page_metadata_with_urls"),
        R("ds_domain_statistics", "/api/datasets/domain_statistics"),
        R("ds_content_types", "/api/datasets/content_types_distribution"),
        R("ds_status_codes", "/api/datasets/status_codes_distribution"),
        R("ds_upper_case_name", "/api/datasets/URLS"),
        R("ds_sql_injection_name", "/api/datasets/urls;drop"),
        # --- csv ---
        R("csv_urls", "/api/datasets/urls.csv"),
        R("csv_urls_page", "/api/datasets/urls.csv?limit=2&offset=1"),
        R("csv_limit_zero", "/api/datasets/urls.csv?limit=0"),
        R("csv_limit_big", "/api/datasets/urls.csv?limit=50001"),
        R("csv_unknown", "/api/datasets/nope.csv"),
        R("csv_empty", "/api/datasets/categories.csv"),
        R("csv_urls_by_domain", "/api/datasets/urls_by_domain.csv"),
        R("csv_page_metadata_with_urls", "/api/datasets/page_metadata_with_urls.csv"),
        # --- urls ---
        R("urls_list", "/api/urls"),
        R("urls_domain", "/api/urls?domain=a.example"),
        R("urls_status", "/api/urls?status_code=404"),
        R("urls_domain_status", "/api/urls?domain=b.example&status_code=200"),
        R("urls_page", "/api/urls?limit=2&offset=2"),
        R("urls_no_match", "/api/urls?domain=zzz"),
        R("urls_limit_500", "/api/urls?limit=500"),
        R("urls_limit_501", "/api/urls?limit=501"),
        R("urls_status_99", "/api/urls?status_code=99"),
        R("urls_status_600", "/api/urls?status_code=600"),
        R("urls_status_abc", "/api/urls?status_code=abc"),
        R("urls_domain_long", "/api/urls?domain=" + "a" * 256),
        R("url_1", "/api/urls/1"),
        R("url_4", "/api/urls/4"),
        R("url_7", "/api/urls/7"),
        R("url_999", "/api/urls/999"),
        R("url_0", "/api/urls/0"),
        R("url_abc", "/api/urls/abc"),
        # --- domains / patterns / sessions ---
        R("domains", "/api/domains"),
        R("domains_page", "/api/domains?limit=1&offset=1"),
        R("domains_limit_0", "/api/domains?limit=0"),
        R("pattern_types", "/api/pattern-types"),
        R("patterns", "/api/patterns"),
        R("patterns_type", "/api/patterns?pattern_type=path"),
        R("patterns_page", "/api/patterns?limit=2&offset=1"),
        R("patterns_type_long", "/api/patterns?pattern_type=" + "x" * 51),
        R("sessions", "/api/sessions"),
        R("sessions_status", "/api/sessions?status=completed"),
        R("sessions_page", "/api/sessions?limit=1&offset=1"),
        # --- registry / freshness (fresh_* before registry updates so old_ds is stale) ---
        R("registry", "/api/registry"),
        R("fresh_1", "/api/freshness/check", method="POST"),
        R("fresh_2", "/api/freshness/check", method="POST"),
        R(
            "registry_register",
            "/api/registry/register",
            method="POST",
            json={"name": "ds3", "source_uri": "s3://x/3", "row_count": 7, "schema_hash": "h", "sla_hours": 1},
        ),
        R("registry_register_update", "/api/registry/register", method="POST", json={"name": "old_ds", "row_count": "12"}),
        R("registry_register_noname", "/api/registry/register", method="POST", json={"source_uri": "x"}),
        R("registry_register_list", "/api/registry/register", method="POST", json=[1, 2]),
        R("registry_register_nobody", "/api/registry/register", method="POST"),
        R("registry_register_badrows", "/api/registry/register", method="POST", json={"name": "z", "row_count": "abc"}),
        R("registry_after", "/api/registry"),
        R("fresh_3", "/api/freshness/check", method="POST"),
        # --- dashboards ---
        R("dashboards", "/api/dashboards"),
        R("dashboards_post", "/api/dashboards", method="POST", json={"name": "d3", "layout_json": {"a": [1, 2]}, "owner": "bob"}),
        R("dashboards_post_defaults", "/api/dashboards", method="POST", json={"name": "d4"}, sleep=1.1),
        R("dashboards_post_noname", "/api/dashboards", method="POST", json={"layout_json": {}}),
        R("dashboards_post_badlayout", "/api/dashboards", method="POST", json={"name": "x", "layout_json": [1]}),
        R("dashboards_post_badjson", "/api/dashboards", method="POST", body="{not json", headers={"content-type": "application/json"}, status_only=True),
        R("dashboards_after", "/api/dashboards"),
        # --- saved queries ---
        R("sq_list", "/api/saved-queries"),
        R("sq_create", "/api/saved-queries", method="POST", json={"name": "q3", "sql": "  SELECT domain FROM urls ORDER BY id;  "}),
        R("sq_create_empty", "/api/saved-queries", method="POST", json={"name": "q", "sql": "   "}),
        R("sq_create_drop", "/api/saved-queries", method="POST", json={"name": "q", "sql": "select 1 where x = 1 drop table"}),
        R("sq_create_comment", "/api/saved-queries", method="POST", json={"name": "q", "sql": "select 1;-- x"}),
        R("sq_create_multi", "/api/saved-queries", method="POST", json={"name": "q", "sql": "select 1; select 2"}),
        R("sq_create_delete_nospace", "/api/saved-queries", method="POST", json={"name": "q", "sql": "DELETE FROM urls"}),
        R("sq_create_missing", "/api/saved-queries", method="POST", json={"name": "q"}),
        R("sq_list_after", "/api/saved-queries"),
        R("sq_run_1", "/api/saved-queries/1/run", method="POST"),
        R("sq_run_2_nonselect", "/api/saved-queries/2/run", method="POST"),
        R("sq_run_3", "/api/saved-queries/3/run", method="POST"),
        R("sq_run_404", "/api/saved-queries/999/run", method="POST"),
        R("sq_run_abc", "/api/saved-queries/abc/run", method="POST"),
        R("fresh_get", "/api/freshness/check"),
        # --- middleware ---
        R("cors_preflight", "/api/stats", method="OPTIONS", headers={"origin": "http://localhost:8000", "access-control-request-method": "GET"}),
        R("cors_simple", "/api/health", headers={"origin": "http://localhost"}),
        R("cors_bad_origin", "/api/health", headers={"origin": "http://evil.example"}),
        R("bad_host", "/api/health", headers={"host": "evil.example"}),
    ]
    token_reqs = [
        R("tok_none_stats", "/api/stats"),
        R("tok_none_ui", "/"),
        R("tok_none_static", "/static/x.css"),
        R("tok_none_unknown", "/api/nope"),
        R("tok_health_exempt", "/api/health"),
        R("tok_health_suffix", "/anything/health"),
        R("tok_api_health_slash", "/api/health/"),
        R("tok_bearer_ok", "/api/stats", headers={"authorization": "Bearer " + SECRET}),
        R("tok_bearer_lower", "/api/stats", headers={"authorization": "bearer " + SECRET}),
        R("tok_bearer_wrong", "/api/stats", headers={"authorization": "Bearer nope"}),
        R("tok_bearer_empty", "/api/stats", headers={"authorization": "Bearer"}),
        R("tok_basic", "/api/stats", headers={"authorization": "Basic " + SECRET}),
        R("tok_header_ok", "/api/stats", headers={"x-api-token": SECRET}),
        R("tok_header_wrong", "/api/stats", headers={"x-api-token": "nope"}),
        R("tok_ui_ok", "/domains", headers={"x-api-token": SECRET}),
        R("tok_post_none", "/api/registry/register", method="POST", json={"name": "t"}),
        R("tok_post_ok", "/api/registry/register", method="POST", json={"name": "t"}, headers={"x-api-token": SECRET}),
        R("tok_preflight", "/api/stats", method="OPTIONS", headers={"origin": "http://localhost", "access-control-request-method": "GET"}),
    ]
    disabled_reqs = [
        R("dis_stats", "/api/stats"),
        R("dis_ui", "/"),
        R("dis_health", "/api/health"),
    ]
    return [
        {"name": "open", "env": {"UI_AUTH_TOKEN": None, "AUTH_DISABLED": False}, "requests": open_reqs},
        {"name": "token", "env": {"UI_AUTH_TOKEN": SECRET, "AUTH_DISABLED": False}, "requests": token_reqs},
        {"name": "disabled", "env": {"UI_AUTH_TOKEN": SECRET, "AUTH_DISABLED": True}, "requests": disabled_reqs},
    ]


# ---------------------------------------------------------------- normalisation
TS_RE = re.compile(r"^(\d{4})-(\d\d)-(\d\d)[T ](\d\d):(\d\d):(\d\d)(\.\d+)?(\+00:00|Z)?$")


def norm_value(v):
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if k == "layout_json" and isinstance(x, str):
                try:
                    x = json.loads(x)
                except ValueError:
                    pass
            out[k] = norm_value(x)
        return out
    if isinstance(v, list):
        return [norm_value(x) for x in v]
    if isinstance(v, str):
        m = TS_RE.match(v)
        if m:
            year = int(m.group(1))
            if 2025 <= year <= 2100:
                return "<NOW>"
            return f"{m.group(1)}-{m.group(2)}-{m.group(3)}T{m.group(4)}:{m.group(5)}:{m.group(6)}"
    return v


def norm_text(s):
    return "\n".join(line.rstrip() for line in s.replace("\r\n", "\n").split("\n"))


def norm_ct(ct):
    return ct.replace(" ", "").lower()


# ---------------------------------------------------------------- python app setup
def make_db(path: Path):
    con = sqlite3.connect(path)
    for f in sorted(SQLITE_MIGRATIONS.glob("*.sql")):
        con.executescript(f.read_text(encoding="utf-8"))
    con.execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version TEXT PRIMARY KEY, "
        "applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)"
    )
    for f in sorted(SQLITE_MIGRATIONS.glob("*.sql")):
        con.execute("INSERT INTO schema_migrations(version) VALUES (?)", (f.name,))
    con.executescript(SEED.read_text(encoding="utf-8"))
    con.commit()
    con.close()


def install_shims(engine):
    from sqlalchemy import event

    @event.listens_for(engine, "connect")
    def _on_connect(dbapi_con, _rec):
        dbapi_con.create_function("now", 0, lambda: datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M:%S"))
        dbapi_con.execute("ATTACH DATABASE ':memory:' AS information_schema")
        dbapi_con.execute("CREATE TABLE information_schema.tables (table_schema TEXT, table_name TEXT)")
        names = [
            r[0]
            for r in dbapi_con.execute(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
            )
        ]
        for n in names:
            dbapi_con.execute("INSERT INTO information_schema.tables VALUES ('public', ?)", (n,))
        dbapi_con.commit()  # the pool rolls back on first return; keep the shim rows

    @event.listens_for(engine, "before_cursor_execute", retval=True)
    def _rewrite(conn, cursor, statement, parameters, context, executemany):
        statement = re.sub(r"AS jsonb\)", "AS text)", statement)
        for old, new in (
            ("ingested_at, row_count", 'ingested_at AS "ingested_at [timestamp]", row_count'),
            ("owner, updated_at FROM dashboards", 'owner, updated_at AS "updated_at [timestamp]" FROM dashboards'),
            ("owner, created_at FROM saved_queries", 'owner, created_at AS "created_at [timestamp]" FROM saved_queries'),
        ):
            statement = statement.replace(old, new)
        return statement, parameters


def _reset(dbm):
    # app.database.reset_connection() calls sessionmaker.close_all (gone in SQLAlchemy 2.x)
    if dbm._engine is not None:
        dbm._engine.dispose()
    dbm._engine = None
    dbm._session_factory = None


def main():
    tmp = Path(tempfile.mkdtemp(prefix="dv-golden-"))
    scenarios = build_requests()
    (HERE / "requests.json").write_text(json.dumps(scenarios, indent=1) + "\n", encoding="utf-8")
    (HERE / "golden").mkdir(exist_ok=True)
    try:
        for sc in scenarios:
            db = tmp / f"{sc['name']}.db"
            make_db(db)
            os.environ["DATABASE_URL"] = f"sqlite:///{db.as_posix()}"
            os.environ.pop("TRUSTED_HOSTS", None)
            from sqlalchemy.pool import StaticPool  # noqa: F401

            import app.database as dbm
            import app.datasets as dsm

            _reset(dbm)
            dsm._cached_datasets = None
            import app.cache as cachem

            cachem._stats.update(hits=0, misses=0)  # module-global counters leak across scenarios
            # sqlite needs detect_types for the [timestamp] column-name converters
            import sqlite3 as _s

            orig_cfg = dbm.get_pool_config

            def cfg(url, _o=orig_cfg):
                c = _o(url)
                c["connect_args"] = {"check_same_thread": False, "detect_types": _s.PARSE_COLNAMES}
                return c

            dbm.get_pool_config = cfg
            engine = dbm.get_engine()
            install_shims(engine)

            from app.config import settings

            settings.UI_AUTH_TOKEN = sc["env"]["UI_AUTH_TOKEN"]
            settings.AUTH_DISABLED = sc["env"]["AUTH_DISABLED"]

            from fastapi.testclient import TestClient

            from app.main import app

            client = TestClient(app, base_url="http://localhost", raise_server_exceptions=False)
            out = []
            for rq in sc["requests"]:
                if rq.get("sleep"):
                    time.sleep(rq["sleep"])  # keep CURRENT_TIMESTAMP ordering deterministic
                kw = {"headers": dict(rq.get("headers", {}))}
                if "json" in rq:
                    kw["json"] = rq["json"]
                if "body" in rq:
                    kw["content"] = rq["body"]
                resp = client.request(rq["method"], rq["path"], **kw)
                ct = resp.headers.get("content-type", "")
                rec = {
                    "id": rq["id"],
                    "status": resp.status_code,
                    "headers": {h: resp.headers[h] for h in KEEP_HEADERS if h in resp.headers},
                }
                rec["headers"] = {k: (norm_ct(v) if k == "content-type" else v) for k, v in rec["headers"].items()}
                if rq.get("skip_body"):
                    rec["body"] = None
                elif "json" in ct:
                    rec["body"] = norm_value(resp.json())
                else:
                    rec["body"] = norm_text(resp.text)
                out.append(rec)
            (HERE / "golden" / f"{sc['name']}.json").write_text(
                json.dumps(out, indent=1, ensure_ascii=False) + "\n", encoding="utf-8"
            )
            print(f"{sc['name']}: {len(out)} requests recorded")
            _reset(dbm)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
