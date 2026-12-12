"""Generate fetch_content goldens by running the ORIGINAL Python analysis/fetch_content.py.

Usage:  python parity/analysis/gen_fetch_golden.py <dir-containing-original-fetch_content.py>

Extract the original first (outside the repo):
    git show 195eb53:analysis/fetch_content.py > <scratch>/fetch_content.py

Requires httpx. A local ThreadingHTTPServer serves parity/analysis/http_fixtures/scenarios.json
(the Rust test serves the very same file); every case is executed with the original `execute`
and written to parity/analysis/golden/fetch_<case>.json as
{"case", "args", "result", "hits"} with the server origin replaced by "{BASE}".
`config.get_settings` is stubbed with the project defaults (timeout 30.0 s, 3 retries).
"""

import asyncio
import json
import sys
import threading
import time
import types
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIX = HERE / "http_fixtures"
GOLD = HERE / "golden"

cfg = types.ModuleType("config")
cfg.get_settings = lambda: types.SimpleNamespace(
    performance=types.SimpleNamespace(request_timeout_seconds=30.0),
    retries=types.SimpleNamespace(max_retries=3),
)
sys.modules["config"] = cfg
sys.path.insert(0, sys.argv[1])
import fetch_content  # noqa: E402

SPEC = json.loads((FIX / "scenarios.json").read_text(encoding="utf-8"))
HITS = {}
LOCK = threading.Lock()
BASE = ""


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        target = self.path
        with LOCK:
            hit = HITS.get(target, 0)
            HITS[target] = hit + 1
        cfgd = dict(SPEC["routes"].get(target.split("?")[0], {"status": 404, "headers": {"Content-Type": "text/plain"}, "body": "not found"}))
        seq = cfgd.pop("sequence", None)
        if seq:
            cfgd.update(seq[min(hit, len(seq) - 1)])
        if cfgd.get("delay_ms"):
            time.sleep(cfgd["delay_ms"] / 1000)
        headers = {k: v.replace("{BASE}", BASE) for k, v in cfgd.get("headers", {}).items()}
        if "echo_headers" in cfgd:
            body = json.dumps({n: self.headers.get(n) for n in sorted(cfgd["echo_headers"])}, separators=(",", ":")).encode()
            headers["Content-Type"] = "application/json"
        elif "body_file" in cfgd:
            body = (FIX / cfgd["body_file"]).read_bytes()
        elif "body_repeat" in cfgd:
            body = (cfgd["body_repeat"]["text"] * cfgd["body_repeat"]["times"]).encode()
        else:
            body = cfgd.get("body", "").encode()
        self.send_response(cfgd.get("status", 200))
        for k, v in headers.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        try:
            self.wfile.write(body)
        except OSError:
            pass


def main():
    global BASE
    srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
    srv.daemon_threads = True
    BASE = f"http://127.0.0.1:{srv.server_address[1]}"
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    GOLD.mkdir(exist_ok=True)
    for case in SPEC["cases"]:
        kwargs = {k: case[k] for k in ("timeout", "max_retries", "headers") if k in case}
        res = asyncio.run(fetch_content.execute(BASE + case["path"], **kwargs))
        res = json.loads(json.dumps(res).replace(BASE, "{BASE}"))
        out = {"case": case["name"], "args": kwargs, "result": res, "hits": HITS.get(case["path"] or "/", 0)}
        (GOLD / f"fetch_{case['name']}.json").write_text(json.dumps(out, indent=1, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8")
        print(case["name"], res["status_code"], res["error"], out["hits"])


main()
