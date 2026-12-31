"""`pageon-bench`: the command line.

Exit codes: 0 ok · 1 usage or a failed comparison · 2 environment · 3 no engine ran.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import urllib.robotparser
from pathlib import Path
from urllib.parse import urlsplit

from . import __version__

EXIT_ENV = 2
MINIWOB_COMMIT = "7fd85d71a4b60325c6585396ec4f48377d049838"  # pinned MiniWoB++ (Farama)
CACHE = Path(__file__).resolve().parents[2] / ".cache"
UA_TOKEN = f"pageon-bench/{__version__}"


class EnvError(Exception):
    """A missing prerequisite; the message says how to fix it."""


def miniwob_url() -> str:
    url = os.environ.get("MINIWOB_URL")
    if url:
        return url
    html = CACHE / "miniwob" / "miniwob" / "html" / "miniwob"
    if not html.is_dir():
        raise EnvError("MiniWoB++ pages not found\n  run `uv run pageon-bench setup` once, or set MINIWOB_URL")
    return html.as_uri() + "/"


def _browser(p):
    try:
        return p.chromium.launch()
    except Exception as e:
        if "Executable doesn't exist" in str(e):
            raise EnvError("Chromium for Playwright is missing\n  run `uv run pageon-bench setup` once") from None
        raise


# ---------------------------------------------------------------- commands


def cmd_setup(args) -> int:
    print("· installing Chromium for Playwright (idempotent)")
    subprocess.run([sys.executable, "-m", "playwright", "install", "chromium"], check=True)
    dest = CACHE / "miniwob"
    if not (dest / "miniwob").is_dir():
        print(f"· fetching MiniWoB++ at {MINIWOB_COMMIT[:12]}")
        if not shutil.which("git"):
            raise EnvError("git is required to fetch MiniWoB++\n  install git and retry")
        dest.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "--quiet", "https://github.com/Farama-Foundation/miniwob-plusplus", str(dest)], check=True
        )
        subprocess.run(["git", "-C", str(dest), "checkout", "--quiet", MINIWOB_COMMIT], check=True)
    print(f"✓ ready  MINIWOB_URL={miniwob_url()}")
    return 0


def _robots_ok(url: str) -> bool:
    u = urlsplit(url)
    if u.hostname in ("localhost", "127.0.0.1") or (u.hostname or "").endswith(".localhost"):
        return True
    rp = urllib.robotparser.RobotFileParser(f"{u.scheme}://{u.netloc}/robots.txt")
    try:
        rp.read()
    except Exception:
        return True  # unreachable robots.txt: no rules
    return rp.can_fetch(UA_TOKEN, url)


def _capture_url(url: str, out: Path, wait: str = "load") -> None:
    from playwright.sync_api import sync_playwright

    from .capture import capture_page, write_capture

    with sync_playwright() as p:
        browser = _browser(p)
        ua = p.devices["Desktop Chrome"]["user_agent"] + " " + UA_TOKEN
        page = browser.new_page(viewport={"width": 1280, "height": 720}, user_agent=ua)
        page.goto(url, wait_until=wait, timeout=45_000)
        page.wait_for_timeout(300)
        cap = capture_page(page)
        browser.close()
    write_capture(cap, out)


def cmd_capture(args) -> int:
    if not _robots_ok(args.url):
        print(
            f"error: robots.txt of {urlsplit(args.url).netloc} disallows {UA_TOKEN}; pick another page", file=sys.stderr
        )
        return 1
    _capture_url(args.url, Path(args.output), wait=args.wait)
    print(f"✓ {args.output}")
    return 0


def cmd_corpus(args) -> int:
    """Re-capture every constructed fixture and sequence into the golden corpus."""
    from playwright.sync_api import sync_playwright

    from .capture import capture_page, write_capture
    from .corpus import CORPUS, FIXTURES, fixture_url, serve

    only = set(args.only or [])
    with serve() as port, sync_playwright() as p:
        browser = _browser(p)
        for html in sorted((FIXTURES / "pages").glob("*.html")):
            if html.stem in ("widget", "inner") or (only and html.stem not in only):
                continue
            page = browser.new_page(viewport={"width": 1280, "height": 720})
            page.goto(fixture_url(port, f"pages/{html.name}"), wait_until="load")
            page.wait_for_timeout(400)
            write_capture(capture_page(page), CORPUS / f"{html.stem}.capture.json.gz")
            page.close()
            print(f"✓ {html.stem}")
        for seq in sorted((FIXTURES / "sequences").iterdir()):
            if not seq.is_dir() or (only and seq.name not in only):
                continue
            page = browser.new_page(viewport={"width": 1280, "height": 720})
            page.goto(fixture_url(port, f"sequences/{seq.name}/index.html"), wait_until="load")
            nav, url, k = 0, page.url, 0
            out = CORPUS / "sequences" / seq.name
            while True:
                if page.url != url:
                    nav, url = nav + 1, page.url
                write_capture(
                    capture_page(page, step=k, nav_counter=nav),
                    out / f"step-{k}.capture.json.gz",
                )
                n = page.evaluate("(window.steps || []).length")
                if k >= n:
                    break
                with page.expect_navigation(wait_until="load", timeout=2000) if seq.name == "navigate" else _null():
                    page.evaluate(f"window.steps[{k}]()")
                page.wait_for_timeout(200)
                k += 1
            page.close()
            print(f"✓ sequences/{seq.name} ({k + 1} steps)")
        browser.close()
    return 0


class _null:
    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False


ORACLE_JS = """() => [...document.body.querySelectorAll('*')].map(e => {
  const r = e.getBoundingClientRect();
  return {tag: e.localName, rendered: e.getClientRects().length > 0,
          x: r.x, y: r.y, w: r.width, h: r.height};
})"""


def cmd_geometry_oracle(args) -> int:
    """Chromium's boxes for every geometry fixture (JS off, 1280x720): the layout oracle."""
    import json

    from playwright.sync_api import sync_playwright

    from .corpus import BENCH

    root = BENCH.parent / "crates" / "pageon-layout" / "tests" / "geometry"
    pages = sorted(root.glob("*.html"))
    with sync_playwright() as p:
        browser = _browser(p)
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 720}, java_script_enabled=False, device_scale_factor=1
        )
        for html in pages:
            page = ctx.new_page()
            page.goto(html.as_uri(), wait_until="load")
            boxes = page.evaluate(ORACLE_JS)
            out = {"viewport": [1280, 720], "chromium": browser.version, "elements": boxes}
            html.with_suffix(".boxes.json").write_text(json.dumps(out, indent=1) + "\n")
            page.close()
            print(f"✓ {html.name}: {len(boxes)} elements")
        browser.close()
    return 0


def cmd_scroll_oracle(args) -> int:
    """Chromium's values for the scrolling fixture (JS on, 1280x720): the CSSOM View oracle."""
    import json

    from playwright.sync_api import sync_playwright

    from .corpus import BENCH

    html = BENCH.parent / "crates" / "pageon" / "tests" / "fixtures" / "scroll" / "cssom.html"
    with sync_playwright() as p:
        browser = _browser(p)
        ctx = browser.new_context(viewport={"width": 1280, "height": 720}, device_scale_factor=1)
        page = ctx.new_page()
        page.goto(html.as_uri(), wait_until="load")
        results = page.evaluate("() => window.results")
        out = {"viewport": [1280, 720], "chromium": browser.version, "results": results}
        html.with_suffix(".chromium.json").write_text(json.dumps(out, indent=1) + "\n")
        browser.close()
    print(f"✓ {html.name}: {len(results)} values")
    return 0


def cmd_paint_parity(args) -> int:
    from . import parity

    return parity.main(args)


def cmd_engines(args) -> int:
    from . import engines

    return engines.main(args)


def cmd_webstone(args) -> int:
    from . import webstone

    binary = args.pageon or os.environ.get("PAGEON_BIN") or shutil.which("pageon")
    if not binary:
        raise EnvError("no pageon binary\n  pass --pageon PATH, set PAGEON_BIN, or put pageon on PATH")
    binary = str(Path(binary).resolve())
    chromium = None
    if not args.no_chromium:
        from playwright.sync_api import sync_playwright

        with sync_playwright() as p:
            chromium = p.chromium.executable_path
        if not Path(chromium).exists():
            raise EnvError("Chromium for Playwright is missing\n  run `uv run pageon-bench setup` once")
    date = __import__("datetime").date.today().isoformat()
    out = Path(args.output or Path(__file__).resolve().parents[2] / "runs" / f"webstone-{date}").resolve()
    summary = webstone.run(
        out,
        binary,
        chromium=chromium,
        cache=CACHE,
        cases=args.cases,
        workers=args.workers,
        shards=args.shards,
        timeout=args.timeout,
        browser=not args.no_browser_profile,
        hidden=args.hidden,
    )
    print((out / "summary.md").read_text(), end="")
    return 0 if summary["engines"] else 3


def cmd_revisit(args) -> int:
    from . import revisit

    return revisit.main(args)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="pageon-bench", description="measure pageon beside other builds and engines")
    ap.add_argument("--version", action="version", version=__version__)
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("setup", help="install Chromium and MiniWoB++ (once, idempotent)").set_defaults(fn=cmd_setup)

    c = sub.add_parser("capture", help="capture one real page for the corpus (honours robots.txt)")
    c.add_argument("url")
    c.add_argument("-o", "--output", required=True)
    c.add_argument("--wait", choices=["load", "networkidle"], default="load")
    c.set_defaults(fn=cmd_capture)

    c = sub.add_parser("corpus", help="re-capture the constructed fixtures into the golden corpus")
    c.add_argument("--only", nargs="*", help="fixture or sequence names")
    c.set_defaults(fn=cmd_corpus)

    c = sub.add_parser("geometry-oracle", help="Chromium boxes for the layout geometry fixtures (JS off)")
    c.set_defaults(fn=cmd_geometry_oracle)
    c = sub.add_parser("scroll-oracle", help="Chromium values for the CSSOM View scrolling fixture")
    c.set_defaults(fn=cmd_scroll_oracle)

    c = sub.add_parser("paint-parity", help="pageon screenshots vs Chromium (SSIM) on the corpus pages")
    c.add_argument("--out", type=Path, metavar="PATH", help="write Markdown to PATH (default: stdout)")
    c.set_defaults(fn=cmd_paint_parity)

    c = sub.add_parser("engines", help="pageon beside Chromium's headless shell on recorded pages, offline")
    c.add_argument("recordings", nargs="+", help="pageon recordings (the `pageon bench` cache or --record files)")
    c.add_argument("--runs", type=int, default=5)
    c.add_argument("--pageon", help="the pageon binary (default: $PAGEON or `pageon` on PATH)")
    c.add_argument("--json", action="store_true")
    c.set_defaults(fn=cmd_engines)

    c = sub.add_parser("webstone", help="LexBench-Web-Fetch (Webstone, pinned) for pageon and Chromium, live web")
    c.add_argument("--pageon", help="the pageon binary (default: $PAGEON_BIN or `pageon` on PATH)")
    c.add_argument("--output", help="run directory (default: bench/runs/webstone-<date>)")
    c.add_argument("--cases", help="comma-separated task ids (default: all 532)")
    c.add_argument("--workers", type=int, default=4)
    c.add_argument(
        "--shards",
        type=int,
        default=6,
        help="harness processes side by side, each scoring a share of the tasks (default 6)",
    )
    c.add_argument("--timeout", type=int, default=30, help="seconds per task (the harness default)")
    c.add_argument("--no-chromium", action="store_true", help="score pageon alone")
    c.add_argument(
        "--no-browser-profile",
        action="store_true",
        help="skip the pageon-browser row (--profile chrome; needs the chrome feature)",
    )
    c.add_argument("--hidden", action="store_true", help="add the row pageon-hidden (fetch --hidden)")
    c.set_defaults(fn=cmd_webstone)

    c = sub.add_parser("revisit", help="first view cold vs warm from the state directory's HTTP cache")
    c.add_argument("--runs", type=int, default=7)
    c.add_argument("--rtt", type=float, default=40.0, help="simulated round trip per request (ms)")
    c.add_argument("--pageon", help="the pageon binary (default: $PAGEON_BIN, $PAGEON or `pageon` on PATH)")
    c.add_argument("--json", action="store_true")
    c.set_defaults(fn=cmd_revisit)

    args = ap.parse_args(argv)
    try:
        return args.fn(args)
    except EnvError as e:
        print(f"error: {e}", file=sys.stderr)
        return EXIT_ENV
    except KeyboardInterrupt:
        print("\ninterrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())
