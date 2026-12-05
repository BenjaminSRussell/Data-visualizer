# NOT VERIFIED (dv-app)

The development machine had no PostgreSQL and no running Docker daemon, so everything below was
written and reviewed but **not executed against a real server**:

- **PostgreSQL code paths** (`Db::Pg`, `to_json` row wrapping, `$n` placeholder rewriting,
  `CAST(CAST(? AS text) AS jsonb)` inserts, `information_schema` discovery, `ON CONFLICT` upserts,
  the postgres migrations under `migrations/postgres/`). `tests/postgres.rs` is a smoke test that
  runs only when `DV_TEST_POSTGRES_URL` is set (it DROPS and recreates schema `public`), e.g. in CI:
  `DV_TEST_POSTGRES_URL=postgresql://postgres:postgres@localhost:5432/postgres cargo test -p dv-app --test postgres`.
- **Golden parity on PostgreSQL**: golden files come from the Python app on SQLite (with three
  harness shims, see `parity/app/gen_golden.py`). Expected PostgreSQL differences: booleans are
  `true/false` (SQLite `1/0`), timestamps in dataset rows are ISO `T` strings, `AVG()` is `numeric`.
- **Redis cache** against a live Redis (only the unreachable-Redis degradation and key format are tested).
- **TLS to PostgreSQL** (`sslmode=require`): sqlx is built without a TLS feature.
- **Dataset filters** (`filters` argument of `execute_dataset_query`) are not reachable from any
  HTTP route (same as the Python app). On PostgreSQL, binding a string to a non-text column would fail.
- **`/docs`, `/redoc`, `/openapi.json`**: minimal hand-written pages; FastAPI's Swagger UI/ReDoc HTML and
  full OpenAPI schema are not reproduced (parity compares status + content type only).
- **CSV of PostgreSQL timestamps**: Python writes `str(datetime)` (space separator); Rust writes the ISO `T` form.

## Known intended divergences from the Python app (see `parity/app/divergences.json`)

`app/main.py` registers `exception_handler(404)`/`(500)` functions that return plain dicts, which
Starlette cannot send, so in Python every route-level 404 and every unhandled error becomes an empty
HTTP 500. The port returns the intended responses (404 `{"detail": ...}` / `{"error": "Endpoint not
found", "path": ...}`; 500 `{"error": "Internal server error occurred"}`).
Also: the Python `AuthMiddleware` lets every request through when `UI_AUTH_TOKEN` is unset (despite the
log line saying it denies); this is preserved.
