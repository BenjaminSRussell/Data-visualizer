"""Generate parity goldens by running the ORIGINAL Python `analysis/` package.

Run from anywhere:  python parity/analysis/gen_golden.py

Inputs : data/input/sample.jsonl and parity/analysis/fixtures/*.jsonl
Outputs: parity/analysis/golden/<module>__<fixture>.json plus golden/_manifest.json

Policy (the Rust test `crates/dv-analysis/tests/parity.rs` applies the same rules):
  * JSON written with sort_keys=True, indent=1; compared as parsed JSON, so key order is ignored
    and lists are order-sensitive.
  * Floats are rounded to 12 decimals here; Rust compares with abs tolerance 1e-9 (relative 1e-9
    for large magnitudes). int vs float is not distinguished (1 == 1.0).
  * NaN / +-inf become null. numpy scalars are converted to builtins.
  * normalize_batch outputs merged fragments/links via list(set(...)) (unordered); those lists are
    sorted here (see BATCH_SET_FIELDS) and sorted by the Rust test before comparing.
  * tldextract runs against its bundled snapshot only (no network, no cache).
  * Pandera is optional in the original; goldens use the no-pandera path of the validator
    (warning "Pandera not available; skipped dataframe schema validation.").
  * If the Python call raises, the golden is {"__error__": "<ExceptionType>"}; Rust must also
    return an error (message text is not compared).
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT))

import tldextract  # noqa: E402

_EXTRACTOR = tldextract.TLDExtract(suffix_list_urls=(), cache_dir=None)
tldextract.extract = _EXTRACTOR  # snapshot only, deterministic, offline

import importlib  # noqa: E402

# `analysis/__init__` re-exports same-named functions; import the real modules explicitly.
data_validator = importlib.import_module("analysis.data_validator")
load_urls = importlib.import_module("analysis.load_urls")
pattern_recognition = importlib.import_module("analysis.pattern_recognition")
url_normalizer = importlib.import_module("analysis.url_normalizer")
from analysis.analyzers import (  # noqa: E402
    network_analyzer,
    semantic_path_analyzer,
    statistical_analyzer,
    subdomain_analyzer,
    url_component_parser,
)
from analysis.mappers import pathway_mapper  # noqa: E402
from analysis.shared import url_components  # noqa: E402
from analysis.utils import general_metrics, url_utilities  # noqa: E402

FIX = HERE / "fixtures"
GOLD = HERE / "golden"
SAMPLE = ROOT / "data" / "input" / "sample.jsonl"

# Keys whose list value comes from list(set(...)) in Python: sorted before writing.
SET_KEYS: set = set()
# normalize_batch merges duplicates via list(set(...)): its "fragments"/"links" lists are sorted
# (url_normalizer module, batch_* entries only; the Rust test does the same).
BATCH_SET_FIELDS = ("fragments", "links")

ANALYZER_FIXTURES = ["sample", "edge", "dups", "one", "two", "empty", "hostile"]
LOAD_FIXTURES = ["sample", "edge", "mixed_entries", "empty", "invalid_json", "hostile"]
VALIDATOR_FIXTURES = [
    "sample",
    "valid_small",
    "valid_dups",
    "invalid_schema",
    "invalid_json",
    "slow",
    "no_valid",
    "dup_heavy",
    "empty",
]


def fixture_path(name: str) -> Path:
    return SAMPLE if name == "sample" else FIX / f"{name}.jsonl"


def clean(obj, key=None):
    if hasattr(obj, "item") and not isinstance(obj, (list, dict, str)):
        try:
            obj = obj.item()
        except Exception:
            pass
    if isinstance(obj, dict):
        return {str(k): clean(v, str(k)) for k, v in obj.items()}
    if isinstance(obj, (list, tuple)):
        out = [clean(v) for v in obj]
        if key in SET_KEYS:
            out.sort(key=lambda v: json.dumps(v, sort_keys=True))
        return out
    if isinstance(obj, (set, frozenset)):
        return sorted(clean(v) for v in obj)
    if isinstance(obj, float):
        if math.isnan(obj) or math.isinf(obj):
            return None
        return round(obj, 12)
    return obj


def attempt(fn):
    try:
        return clean(fn())
    except Exception as exc:  # noqa: BLE001 - recorded as golden
        return {"__error__": type(exc).__name__}


def write(module: str, fixture: str, value, manifest: list) -> None:
    name = f"{module}__{fixture}.json"
    (GOLD / name).write_text(
        json.dumps(value, sort_keys=True, indent=1, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    manifest.append({"module": module, "fixture": fixture, "file": name})


def urls_of(data):
    return [d["url"] for d in data if isinstance(d, dict) and isinstance(d.get("url"), str)]


def url_util_bundle(urls):
    """Every url_utilities function over each URL (each call isolated)."""
    per_url = {}
    for u in urls:
        frag = attempt(lambda u=u: url_utilities.extract_fragment(u))
        entry = {
            "components": attempt(lambda u=u: url_utilities.parse_url_components(u)),
            "path_depth": attempt(lambda u=u: url_utilities.get_path_depth(u)),
            "base_url": attempt(lambda u=u: url_utilities.get_base_url(u)),
            "fragment": frag,
            "file_extension": attempt(lambda u=u: url_utilities.extract_file_extension(u)),
            "path_segments": attempt(lambda u=u: url_utilities.extract_path_segments(u)),
            "query_param_count": attempt(lambda u=u: url_utilities.get_query_param_count(u)),
            "path_length": attempt(lambda u=u: url_utilities.get_path_length(u)),
        }
        if isinstance(frag, str):
            entry["fragment_class"] = url_utilities.classify_fragment(frag)
        per_url[u] = entry
    pairs = []
    for a, b in zip(urls, urls[1:] + urls[:1]):
        pairs.append(
            {
                "a": a,
                "b": b,
                "same_domain": attempt(lambda: url_utilities.is_same_domain(a, b)),
                "internal": attempt(lambda: url_utilities.is_internal_link(a, b)),
                "resolved": attempt(lambda: url_utilities.resolve_link(b, a)),
                "resolved_rel": attempt(lambda: url_utilities.resolve_link("../x/y?z=1#f", a)),
                "resolved_abs": attempt(lambda: url_utilities.resolve_link("/root", a)),
                "resolved_proto": attempt(lambda: url_utilities.resolve_link("//h.test/p", a)),
                "resolved_frag": attempt(lambda: url_utilities.resolve_link("#x", a)),
                "resolved_mail": attempt(lambda: url_utilities.resolve_link("mailto:a@b.c", a)),
                "resolved_base": attempt(
                    lambda: url_utilities.resolve_link("rel/p", a, "https://base.test/dir/")
                ),
            }
        )
    return {
        "per_url": per_url,
        "pairs": pairs,
        "count_fragments": attempt(lambda: url_utilities.count_fragments(urls)),
        "depth_distribution": attempt(lambda: url_utilities.get_depth_distribution(urls)),
    }


def components_bundle(urls):
    per_url = {}
    for u in urls:
        cache = url_components.URLComponentCache()
        per_url[u] = {
            "components": attempt(lambda: cache.get_components(u)),
            "norm_default": attempt(lambda: cache.get_normalized_url(u)),
            "norm_keep_fragment": attempt(lambda: cache.get_normalized_url(u, False, True)),
            "norm_keep_tracking": attempt(lambda: cache.get_normalized_url(u, True, False)),
            "norm_keep_all": attempt(lambda: cache.get_normalized_url(u, False, False)),
        }
    cache = url_components.URLComponentCache()
    cache.bulk_parse(urls)
    for u in urls[:5]:
        cache.get_components(u)
    return {"per_url": per_url, "bulk_stats": attempt(cache.get_cache_stats)}


def normalizer_bundle(data):
    urls = urls_of(data)
    n = url_normalizer.URLNormalizer()
    per_url = {}
    for u in urls:
        per_url[u] = {
            "default": attempt(lambda: n.normalize_url(u)),
            "keep_fragment": attempt(lambda: n.normalize_url(u, remove_fragment=False)),
            "remove_query": attempt(lambda: n.normalize_url(u, remove_query=True)),
            "hash": attempt(lambda: n.get_url_hash(u)),
            "components": attempt(lambda: n.extract_components(u)),
        }
    out = {"per_url": per_url}
    for label, kw in [
        ("batch_default", {}),
        ("batch_keep_fragments", {"remove_fragments": False}),
        ("batch_no_merge", {"merge_metadata": False}),
    ]:
        norm = url_normalizer.URLNormalizer()
        batch = attempt(lambda: norm.normalize_batch(data, **kw))
        if isinstance(batch, list):
            for item in batch:
                for f in BATCH_SET_FIELDS:
                    if isinstance(item.get(f), list):
                        item[f] = sorted(item[f], key=lambda v: json.dumps(v, sort_keys=True))
        out[label] = batch
        out[label + "_stats"] = attempt(lambda: norm.get_stats())
    return out


def general_bundle(data):
    urls = urls_of(data)
    return {
        "depth_distribution": attempt(lambda: general_metrics.calculate_depth_distribution(urls)),
        "depth_patterns": attempt(lambda: general_metrics.analyze_depth_patterns(data)),
        "depth_flow": attempt(lambda: general_metrics.analyze_depth_flow(data)),
        "health_default": attempt(lambda: general_metrics.compute_depth_health_score(urls)),
        "health_range": attempt(lambda: general_metrics.compute_depth_health_score(urls, (1, 2))),
        "max_depth": attempt(lambda: general_metrics.get_max_depth(data)),
        "classify": [general_metrics.classify_depth_level(d) for d in range(0, 12)],
    }


def pattern_bundle(data):
    pr = pattern_recognition.PatternRecognizer()
    return {
        "patterns": attempt(lambda: pr.analyze_patterns(data)),
        "template": attempt(lambda: pr.find_url_template(urls_of(data))),
        "template_pair": attempt(
            lambda: pr.find_url_template(["https://a.test/x/1/y", "https://a.test/x/22/y"])
        ),
    }


def validator_value(path: Path):
    def run():
        r = data_validator.validate_records(path)
        return {
            "valid": r.valid,
            "errors": r.errors,
            "warnings": r.warnings,
            "summary": r.summary,
        }

    return attempt(run)


def main() -> None:
    GOLD.mkdir(parents=True, exist_ok=True)
    for old in GOLD.glob("*.json"):
        old.unlink()
    manifest: list = []

    analyzers = {
        "statistical": statistical_analyzer.execute,
        "network": network_analyzer.execute,
        "semantic_path": semantic_path_analyzer.execute,
        "pathway": pathway_mapper.execute,
        "subdomain": subdomain_analyzer.execute,
        "url_components": url_component_parser.execute,
    }
    for fx in ANALYZER_FIXTURES:
        data = load_urls.execute(str(fixture_path(fx)))
        for name, fn in analyzers.items():
            write(f"analyzer_{name}", fx, attempt(lambda: fn(json.loads(json.dumps(data)))), manifest)
        write("pattern_recognition", fx, pattern_bundle(data), manifest)
        write("general_metrics", fx, general_bundle(data), manifest)
        write("url_normalizer", fx, normalizer_bundle(data), manifest)
        urls = urls_of(data)
        write("url_utilities", fx, url_util_bundle(urls), manifest)
        write("url_components", fx, components_bundle(urls), manifest)

    for fx in LOAD_FIXTURES:
        p = str(fixture_path(fx))
        write(
            "load_urls",
            fx,
            {"execute": attempt(lambda: load_urls.execute(p)), "validate": attempt(lambda: load_urls.validate(p))},
            manifest,
        )
    write(
        "load_urls",
        "missing_file",
        {
            "execute": attempt(lambda: load_urls.execute("does/not/exist.jsonl")),
            "validate": attempt(lambda: load_urls.validate("does/not/exist.jsonl")),
        },
        manifest,
    )

    for fx in VALIDATOR_FIXTURES:
        write("data_validator", fx, validator_value(fixture_path(fx)), manifest)

    (GOLD / "_manifest.json").write_text(
        json.dumps(manifest, sort_keys=True, indent=1) + "\n", encoding="utf-8"
    )
    print(f"wrote {len(manifest)} goldens to {GOLD}")


if __name__ == "__main__":
    main()
