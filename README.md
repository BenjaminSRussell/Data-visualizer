# Data Visualizer 2.0

Rust workspace (ported from Python): a Superset-inspired data exploration web app plus a URL-analysis CLI.

- `crates/dv-app` — axum web app + REST API (SQLite or PostgreSQL via sqlx, minijinja templates).
- `crates/dv-analysis` — URL analysis pipeline / validators / tools (`dv-analysis` CLI).

## Build and test
```bash
cargo build --release
cargo test --workspace -- --test-threads=1
# optional Postgres tests: DV_TEST_POSTGRES_URL=postgresql://... (drops schema public!)
```

## Run the web app (SQLite)
```bash
export DATABASE_URL=sqlite:///abs/path/dv.db PORT=8000
target/release/dv-app seed --file parity/app/seed.sql   # migrate + demo data (or: dv-app migrate)
target/release/dv-app serve
```
Env: `DATABASE_URL`, `HOST`/`PORT`, `UI_AUTH_TOKEN`, `AUTH_DISABLED` (secure defaults, see issue #48), `REDIS_URL`.

## Analysis CLI
```bash
target/release/dv-analysis validate data/input/sample.jsonl
target/release/dv-analysis analyze -i data/input/sample.jsonl -o out
target/release/dv-analysis --help
```

## Parity with the original Python
`parity/analysis` and `parity/app` hold goldens generated from the original Python (pre-port commit
`195eb53`; regenerate with `gen_golden.py` from that commit). Rust tests compare against them
(`parity/app/RESULTS.md` has the per-request table; intended divergences in `parity/app/divergences.json`).
Not ported / not verified: see `crates/dv-analysis/NOT_PORTED.md` and `crates/dv-app/NOT_VERIFIED.md`.
