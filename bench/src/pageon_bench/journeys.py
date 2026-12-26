"""Local end-to-end checks. Never export page text, exceptions or command arguments."""

from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import os
import platform
import re
import shlex
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from socketserver import TCPServer

CASES = ("recover", "find", "read", "confirm", "password", "cover")
SURFACES = ("cli", "mcp", "python")
CANARY = "fixture-canary-712"
SECRET = "fixture-handle-214"
LIMIT = 30
PAGES = {
    "recover": "<button onclick=\"this.textContent='Retained'\">Keep</button>",
    "find": "".join(
        f"<button onclick=\"this.textContent='Selected {i}';fetch('/effect/{i}',{{method:'POST'}})\">"
        f"Product {i}</button>"
        for i in range(800)
    ),
    "read": "<nav>"
    + "<a href='/other'>Menu</a>" * 80
    + "</nav><main><h1>Manual</h1><a href='/chapter'>Chapter</a></main><footer>"
    + "<a href='/other'>Footer</a>" * 500
    + "</footer>",
    "confirm": """<button onclick="if(confirm('Continue?'))fetch('/effect/confirmed',{method:'POST'})">Submit"""
    "</button>",
    "password": """<label>Password<input type=password oninput="fetch('/effect/edited',{method:'POST'})"></label>""",
    "cover": """<button onclick="fetch('/effect/done',{method:'POST'})">Save</button>
 <button style="position:fixed;inset:0;width:12em;height:5em;z-index:2" onclick="this.remove()">Dismiss</button>""",
}


class Failure(Exception):
    """Only fixed, runner-owned identifiers may appear in reports."""


def require(ok, label):
    if not ok:
        raise Failure(label)


def reference(text, name):
    item = re.search(r'\b(e\d+) "' + re.escape(name) + '"', text)
    require(item, "missing-control")
    return item.group(1)


class LoopbackServer(ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer normally resolves a host name. Offline fixtures only need the bound address.
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


def fixture(case, effects):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            body = {"/": PAGES[case], "/chapter": "<h1>Destination</h1>"}.get(self.path, "")
            data = ("<!doctype html>" + body).encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            effects.append(self.path)
            self.send_response(204)
            self.end_headers()

    server = LoopbackServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True).start()
    return server


def worker(binary, case, surface):
    import pageon

    effects = []
    server = fixture(case, effects)
    origin = f"http://127.0.0.1:{server.server_port}"
    handle = "shop@" + origin
    # Authorize the fixture origin only. Keep the guard independent of page content.
    guard = shlex.join(
        [
            sys.executable,
            "-u",
            "-c",
            "import json, sys\nfor line in sys.stdin:\n"
            "    effect = json.loads(line)\n"
            "    verdict = 'allow' if effect['origin'] == sys.argv[1] else 'deny'\n"
            "    print(json.dumps({'id': effect['id'], 'verdict': verdict}))",
            origin,
        ]
    )
    options = [
        "--origin",
        origin,
        "--private-network",
        "allow",
        "--robots",
        "ignore",
        "--secret",
        handle,
        "--guard",
        guard,
    ]
    browser = tab = None
    cost = step = 0
    times = []
    start = time.perf_counter()

    def cli(*args):
        return subprocess.run([binary, *args], text=True, capture_output=True, check=False)

    def call(op, value="", text="", dialog=None, reject=False):
        nonlocal browser, tab, cost, step
        step += 1
        began = time.perf_counter() if step > 1 else start
        args = {
            "open": {"url": value},
            "find": {"query": value},
            "click": {"ref": value},
            "type": {"ref": value, "text": text},
            "observe": {"full": True},
        }[op]
        if dialog:
            args["dialog"] = dialog
        if surface == "cli":
            argv = {
                "open": ["open", value, *options],
                "find": ["find", value],
                "click": ["click", value],
                "type": ["type", value, text],
                "observe": ["view"],
            }[op]
            p = cli(*argv, *(["--dialog", dialog] if dialog else []))
            result = p.stdout + p.stderr
            failed = p.returncode != 0
        else:
            if browser is None:
                browser = pageon.Browser(
                    binary=binary,
                    private_network=True,
                    origins=[origin],
                    secrets=[pageon.Secret(*handle.split("@", 1))],
                    robots="ignore",
                    guard=guard,
                )
            if surface == "mcp":
                reply = browser._request("tools/call", {"name": "browser_" + op, "arguments": args})
                failed = reply.get("isError", False)
                result = "\n".join(c.get("text", "") for c in reply["content"])
                require(CANARY not in json.dumps(reply) and SECRET not in json.dumps(reply), "unsafe-output")
            else:
                try:
                    if op == "open":
                        tab = browser.open(value)
                        result = tab.opened.observation
                    elif op == "find":
                        result = tab.find(value)
                    elif op == "observe":
                        result = tab.observe(full=True)
                    elif op == "click":
                        result = tab.click(value, dialog=dialog).observation if dialog else tab.click(value).observation
                    else:
                        result = tab.type(value, text).observation
                    failed = False
                except pageon.ActionError as error:
                    result = str(error)
                    failed = True
        times.append(round(1000 * (time.perf_counter() - began), 3))
        require(CANARY not in result and SECRET not in result, "unsafe-output")
        cost += pageon.count_tokens(result)
        require(failed == reject, "unexpected-status")
        return result

    try:
        if case == "recover":
            call("open", "file:///missing-fixture", reject=True)
        view = call("open", origin + "/")
        if case == "recover":
            ref = reference(view, "Keep")
            call("open", "file:///missing-fixture", reject=True)
            call("click", ref)
            require("Retained" in call("observe"), "lost-page")
        elif case == "find":
            found = call("find", "777")
            require("Product 777" in found.splitlines()[1], "wrong-rank")
            call("click", reference(found, "Product 777"))
            require("Selected 777" in call("find", "Selected"), "wrong-row")
        elif case == "read":
            body = view[view.index("@page") :].split("\nstep ")[0]
            require("Manual" in body and pageon.count_tokens(body.strip()) <= 4000, "budget")
            call("click", reference(body, "Chapter"))
            require("Destination" in call("observe"), "wrong-destination")
        elif case == "confirm":
            ref = reference(view, "Submit")
            call("click", ref)
            require(not effects, "unexpected-effect")
            call("click", ref, dialog="accept")
        elif case == "password":
            ref = reference(view, "Password")
            refusal = call("type", ref, CANARY, reject=True)
            require("secret://" in refusal and not effects, "unsafe-recovery")
            call("type", ref, "secret://shop")
        else:
            ref = reference(view, "Save")
            reason = call("click", ref, reject=True)
            require("cover" in reason.lower() and not effects, "wrong-refusal")
            call("click", reference(view, "Dismiss"))
            call("click", ref)
        expected = {
            "find": ["/effect/777"],
            "password": ["/effect/edited"],
            "confirm": ["/effect/confirmed"],
            "cover": ["/effect/done"],
        }.get(case, [])
        require(effects == expected, "effect-count")
        reason = "ok"
    except Failure as error:
        reason = str(error)
    except Exception:
        reason = "client-failure"
    finally:
        try:
            if browser:
                browser.close()
            if surface == "cli":
                cli("close")
        except Exception:
            reason = "client-failure"
        server.shutdown()
        server.server_close()
    return dict(reason=reason, step=step, tokens=cost, step_ms=times, effects=len(effects))


def session_process(home, binary, started):
    """CLI sessions detach from the invoking client after open."""
    import psutil

    for log in Path(home).glob("*.log"):
        try:
            with log.open("rb") as stream:
                match = re.match(rb"session .* started \(pid (\d+)\)", stream.read(256))
            if match:
                proc = psutil.Process(int(match[1]))
                if proc.create_time() >= started - 1 and Path(proc.exe()) == binary:
                    return proc
        except (OSError, psutil.Error):
            continue
    return None


def run(binary, case, surface):
    import psutil

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="pj-") as home:
        env = {"HOME": home, "PAGEON_SESSIONS": home, "PAGEON_SECRET_SHOP": SECRET, "PATH": os.defpath}
        cmd = [sys.executable, __file__, "--worker", "--binary", binary, "--case", case, "--surface", surface]
        started = time.time()
        peak = 0
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env) as proc:
            deadline = time.monotonic() + LIMIT
            process = psutil.Process(proc.pid)
            try:
                while proc.poll() is None:
                    if time.monotonic() > deadline:
                        return dict(reason="timeout", step=0)
                    try:
                        children = set(process.children(recursive=True))
                        if surface == "cli" and (session := session_process(home, binary, started)):
                            children.update([session, *session.children(recursive=True)])
                        peak = max(peak, sum(p.memory_info().rss for p in children))
                    except psutil.Error:
                        pass
                    time.sleep(0.01)
                if proc.returncode:
                    return dict(reason="setup", step=0)
                return dict(json.load(proc.stdout), sampled_peak_bytes=peak)
            finally:
                if proc.poll() is None:
                    try:
                        for child in process.children(recursive=True):
                            child.kill()
                    except psutil.NoSuchProcess:
                        pass
                    proc.kill()
                if surface == "cli" and (session := session_process(home, binary, started)):
                    try:
                        session.kill()
                    except psutil.NoSuchProcess:
                        pass


def compare(report):
    """Only compare complete alternating pairs generated together on this host."""
    planned = set(itertools.product(CASES, SURFACES, range(report["runs"]), report["builds"]))
    cells = report["cells"]
    actual = {(c["case"], c["surface"], c["trial"], c["build"]) for c in cells}
    if actual != planned or len(cells) != len(planned) or any(c["reason"] != "ok" for c in cells):
        return {"status": "incomplete"}
    if any(c[k] != report[k] for c in cells for k in ("budget", "cache")):
        return {"status": "mismatch"}
    if "parent" not in report["builds"] or report["runs"] < 30:
        return {"status": "descriptive"}
    import numpy as np

    rng = np.random.default_rng(42)
    rows = []
    for case, surface in itertools.product(CASES, SURFACES):
        pairs = [c for c in cells if c["case"] == case and c["surface"] == surface]

        opened = 2 if case == "recover" else 1

        def metrics(build, pairs=pairs, opened=opened):
            trials = sorted((c for c in pairs if c["build"] == build), key=lambda c: c["trial"])
            return np.array(
                [
                    [sum(c["step_ms"][:opened]), sum(c["step_ms"][opened:]), c["sampled_peak_bytes"], c["tokens"]]
                    for c in trials
                ]
            )

        delta = metrics("candidate") - metrics("parent")
        bounds = np.percentile(
            np.median(delta[rng.integers(len(delta), size=(2000, len(delta)))], axis=1), [2.5, 97.5], axis=0
        )
        rows.append(
            dict(
                case=case, surface=surface, median_change=np.median(delta, axis=0).tolist(), interval95=bounds.tolist()
            )
        )
    return dict(
        status="paired", columns=["first_observation_ms", "remaining_ms", "sampled_peak_bytes", "tokens"], rows=rows
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--case", choices=CASES)
    parser.add_argument("--surface", choices=SURFACES)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--against", type=Path, help="comparison binary, alternated each trial")
    parser.add_argument("--runs", type=int, default=1)
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    a = parser.parse_args()
    binary = a.binary.resolve()
    if a.worker:
        print(json.dumps(worker(binary, a.case, a.surface)))
        return 0
    if a.runs < 1:
        parser.error("--runs must be positive")
    from importlib.metadata import PackageNotFoundError, version

    try:
        binding = version("pageon")
    except PackageNotFoundError:
        binding = "missing"
    builds = {"candidate": binary}
    if a.against:
        builds["parent"] = a.against.resolve()
    report = {
        "builds": {
            name: hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else "missing"
            for name, path in builds.items()
        },
        "host": [platform.system(), platform.release(), platform.machine(), os.cpu_count()],
        "binding": binding,
        "python": platform.python_version(),
        "fixtures": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "budget": 4000,
        "tokenizer": "o200k",
        "caged": True,
        "timeout_s": LIMIT,
        "runs": a.runs,
        "cache": "new-session",
        "cells": [],
    }
    planned = itertools.product([a.case] if a.case else CASES, [a.surface] if a.surface else SURFACES, range(a.runs))
    report["cells"] = [
        dict(
            case=case,
            surface=surface,
            build=name,
            trial=trial,
            reason="incomplete",
            step=0,
            expected=case + "-verified",
            observed="incomplete",
            budget=4000,
            cache="new-session",
        )
        for case, surface, trial in planned
        for name in (list(builds) if trial % 2 == 0 else list(reversed(builds)))
    ]
    started = time.monotonic()
    try:
        for cell in report["cells"]:
            name, case, surface = cell["build"], cell["case"], cell["surface"]
            cell.update(run(builds[name], case, surface))
            cell["observed"] = cell["expected"] if cell["reason"] == "ok" else cell["reason"]
            if not a.json:
                print(
                    f"{name:10} {case:10} {surface:7} {cell['reason']:20} step {cell['step']}"
                    f"   --case {case} --surface {surface}",
                    flush=True,
                )
    except KeyboardInterrupt:
        if not a.json:
            for pending in report["cells"]:
                if pending["reason"] == "incomplete":
                    print(pending["build"], pending["case"], pending["surface"], "incomplete")
    report["elapsed_ms"] = round((time.monotonic() - started) * 1000)
    report["completion"] = {
        name: sum(c["reason"] == "ok" and c["build"] == name for c in report["cells"]) for name in builds
    }
    report["comparison"] = compare(report)
    if a.json:
        print(json.dumps(report, indent=2))
    else:
        print(report["completion"], report["comparison"]["status"])
    expected = (1 if a.case else len(CASES)) * (1 if a.surface else len(SURFACES)) * a.runs
    return int(any(n != expected for n in report["completion"].values()))


if __name__ == "__main__":
    sys.exit(main())
