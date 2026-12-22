"""Revisit benchmark: a page's first view cold (empty state directory) and warm (the HTTP cache
a previous run left in it), each run in a fresh browser process.

A local server plays a site on two origins with a simulated round trip per request: an HTML
page that must be revalidated (ETag, ``no-cache``) and cacheable stylesheets and scripts
(``max-age``). It counts the response bytes it writes, so the byte figures are the server's.
"""

from __future__ import annotations

import http.server
import json
import os
import statistics
import tempfile
import threading
import time
from pathlib import Path

# Asset sizes (bytes) per origin: realistic CSS and JS payloads of a mid-size page.
ASSETS = {"app.css": 60_000, "vendor.js": 240_000, "app.js": 90_000}
CDN_ASSETS = {"font.css": 30_000, "lib.js": 180_000}


class _Site:
    def __init__(self, rtt_ms: float) -> None:
        self.rtt = rtt_ms / 1000
        self.sent = 0
        self.lock = threading.Lock()
        self.cdn_port = 0

    def handler(self, assets: dict[str, int], page: bool):
        site = self

        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                time.sleep(site.rtt)
                name = self.path.lstrip("/") or "index.html"
                if page and name == "index.html":
                    body = site.page().encode()
                    etag = '"p1"'
                    if self.headers.get("if-none-match") == etag:
                        self._send(304, [("etag", etag), ("cache-control", "no-cache")], b"")
                        return
                    headers = [("content-type", "text/html"), ("etag", etag), ("cache-control", "no-cache")]
                    self._send(200, headers, body)
                elif name in assets:
                    kind = "text/css" if name.endswith(".css") else "text/javascript"
                    filler = b"/*" + b"x" * (assets[name] - 4) + b"*/"
                    self._send(200, [("content-type", kind), ("cache-control", "max-age=3600")], filler)
                else:
                    self._send(404, [("content-type", "text/plain")], b"")

            def _send(self, status: int, headers: list[tuple[str, str]], body: bytes) -> None:
                self.send_response(status)
                for k, v in headers:
                    self.send_header(k, v)
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                with site.lock:
                    # Status line and headers are a few hundred bytes; the body dominates.
                    site.sent += len(body) + 200

            def log_message(self, *args: object) -> None:
                pass

        return H

    def page(self) -> str:
        cdn = f"http://localhost:{self.cdn_port}"
        links = "".join(f"<link rel=stylesheet href=/{n}>" for n in ASSETS if n.endswith(".css"))
        links += "".join(f"<link rel=stylesheet href={cdn}/{n}>" for n in CDN_ASSETS if n.endswith(".css"))
        scripts = "".join(f"<script src=/{n}></script>" for n in ASSETS if n.endswith(".js"))
        scripts += "".join(f"<script src={cdn}/{n}></script>" for n in CDN_ASSETS if n.endswith(".js"))
        return f"<!doctype html><title>Revisit</title>{links}<h1>Revisit</h1><p>Hello.</p>{scripts}"


def _serve(handler) -> tuple[http.server.ThreadingHTTPServer, int]:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, server.server_port


def _visit(binary: str | None, url: str, state: Path) -> float:
    from pageon import Browser

    with Browser(binary=binary, state_dir=state, robots="ignore", private_network=True) as browser:
        start = time.perf_counter()
        tab = browser.open(url)
        elapsed = time.perf_counter() - start
        assert "Revisit" in tab.observe(full=True)
    return elapsed * 1000


def run(binary: str | None, runs: int, rtt_ms: float) -> dict:
    site = _Site(rtt_ms)
    cdn, site.cdn_port = _serve(site.handler(CDN_ASSETS, page=False))
    main, port = _serve(site.handler(ASSETS, page=True))
    url = f"http://127.0.0.1:{port}/"
    cold_ms, warm_ms, cold_bytes, warm_bytes = [], [], [], []
    try:
        for _ in range(runs):
            with tempfile.TemporaryDirectory() as d:
                state = Path(d) / "state"
                before = site.sent
                cold_ms.append(_visit(binary, url, state))
                cold_bytes.append(site.sent - before)
                before = site.sent
                warm_ms.append(_visit(binary, url, state))
                warm_bytes.append(site.sent - before)
    finally:
        main.shutdown()
        cdn.shutdown()
    med = statistics.median
    return {
        "runs": runs,
        "rtt_ms": rtt_ms,
        "cold": {"first_view_ms": med(cold_ms), "response_bytes": med(cold_bytes)},
        "warm": {"first_view_ms": med(warm_ms), "response_bytes": med(warm_bytes)},
        "bytes_saved": 1 - med(warm_bytes) / med(cold_bytes),
        "faster": 1 - med(warm_ms) / med(cold_ms),
        "samples": {"cold_ms": cold_ms, "warm_ms": warm_ms},
    }


def main(args) -> int:
    binary = args.pageon or os.environ.get("PAGEON_BIN") or os.environ.get("PAGEON")
    r = run(binary, args.runs, args.rtt)
    if args.json:
        print(json.dumps(r, indent=2))
        return 0
    print(f"revisit · {r['runs']} runs · simulated round trip {r['rtt_ms']:g} ms per request (medians)")
    print(f"{'':6} {'first view':>12} {'response bytes':>16}")
    for k in ("cold", "warm"):
        print(f"{k:6} {r[k]['first_view_ms']:>9.1f} ms {r[k]['response_bytes']:>16,}")
    print(f"warm sends {r['bytes_saved']:.0%} fewer bytes and reaches its first view {r['faster']:.0%} faster")
    return 0
