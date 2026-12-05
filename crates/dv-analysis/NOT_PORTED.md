# Not ported / known deviations (dv-analysis)

Everything under `analysis/`, `scripts/` and the analysis-driving commands of `manage.py` is ported
except the items below. Parity of the ported code is checked by `tests/parity.rs` against goldens
from `parity/analysis/gen_golden.py`.

## NOT PORTED

| Python item | Why |
|---|---|
| `manage.py migrate` (`app.migrations.apply_migrations`) | Belongs to the web app crate (dv-app), not to analysis. |
| `run.sh` / `flush_outputs.sh` shell logic (Homebrew + postgres checks, venv creation, pip install, `organize`, archive tarballs) | Environment bootstrap of the Python toolchain; irrelevant for a single binary. The `analyze`, `validate`, `flush`, `summary` behaviours are provided by the `dv-analysis` subcommands instead. |
| `NumpyEncoder` (master_pipeline) | numpy scalar/array serialisation; Rust values are already plain JSON. |
| Pandera schema internals (`URL_RECORD_SCHEMA`, `SchemaErrors.failure_cases`) | Pandera and pandas are not used. The two checks the schema defines (`depth >= 0`, `content_length >= 0`) are emulated with Pandera-style messages when `ValidateOptions.pandera_checks` is true (CLI default). With `false` the "Pandera not available; skipped dataframe schema validation." path of Python is reproduced; goldens use that path because Pandera is not installed in the generating environment. |
| ML / MLX embedding training (`mlx` config keys `embedding_dim`, `training_epochs`, ...) | The Python `run_mlx_analysis` only runs `PatternRecognizer` + `URLNormalizer` (no MLX import is reachable); that part is ported. The unused config keys are carried through but nothing trains. |
| `print_summary(results)` pretty printers of each analyzer | Ported as `format_summary` (returns `String`); stdout formatting is not parity-tested. |

## Known deviations (verified or documented, not silent)

* **fetch_content** (`fetch_content.rs`, `dv-analysis fetch-content`): ported with `ureq` (rustls) and
  checked by `tests/fetch_content.rs` against goldens from the original Python
  (`parity/analysis/gen_fetch_golden.py`, `golden/fetch_*.json`, served from
  `http_fixtures/scenarios.json`, no live network; 26 cases: html, charsets, binary, 204, ~0.7 MB
  body, redirect chain/loop/no-Location, 404/5xx retries, flaky recovery, timeouts, custom headers,
  defaults). Original quirk kept: after a retry that ends in success `error` still holds the
  previous attempt's message. Not covered/deviating: Content-Encoding decompression
  (gzip/deflate/br) is not decoded, charsets other than utf-8/latin-1/ascii decode as utf-8, env
  proxies are ignored, and the text of non-timeout transport errors (connection refused, reset,
  TLS) is library specific (`Request error: <msg>`), so only the prefix matches Python; those
  paths are untested. Python's `execute_sync` event-loop wrapper has no Rust counterpart (the
  Rust `execute` is already synchronous).

* **Shapiro-Wilk p-value** (statistical analyzer): scipy's swilk is re-implemented; p differs from
  scipy by about 1e-9 (relative) on small samples. The parity test uses 1e-7 for paths containing
  `shapiro`, 1e-9 elsewhere.
* **JSON error text**: `pyjson.rs` reproduces CPython's `JSONDecodeError` messages for the common
  cases (verified against the generated goldens). Python accepts `NaN`, `Infinity`, `-Infinity`
  literals which serde_json rejects, so those lines count as invalid JSON in Rust.
* **tldextract**: ICANN suffixes from the bundled snapshot of the pinned tldextract version
  (`data/icann_suffixes.txt`), no network refresh, no private suffixes (same as the Python default
  `include_psl_private_domains=False`). Regenerate the file when bumping tldextract.
* **urllib.parse**: custom port of CPython 3.11.4+ behaviour (`pyurl.rs`). Python-version-specific
  quirks of older/newer releases are not emulated.
* **Set ordering**: Python `list(set(...))` results (merged `fragments`/`links` in
  `URLNormalizer.normalize_batch`) are unordered in Python; Rust returns insertion order and the
  parity test sorts both sides.
* **Timing/timestamps**: `execution_time`, snapshot timestamps and `master_pipeline` timings are
  non-deterministic and excluded from goldens (the master pipeline is covered by the ported unit
  tests, not by goldens).
