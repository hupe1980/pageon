"""Webstone (lexmount/webstone, Apache-2.0): LexBench-Web-Fetch scored by the harness's own
code, no model judge, for pageon with its defaults and Chromium on the same host and day.

The harness runs from a pinned commit in its own uv environment; pageon joins as a provider
registered at run time (``webstone_provider``), so nothing in the harness is changed. Each run
writes ``bench/runs/webstone-<date>/``: ``run.json`` (versions, host, settings), ``tasks.jsonl``
(one scrubbed line per task: URL, verdict, cause, timing; no headers, cookies or bodies) and
``summary.json``/``summary.md`` (every category, both totals, failures by cause, pageon-only
failures ranked). Every cell is published (D019). The access-restricted tasks measure whom sites
let in, not how a page is read, so the comparison with Chromium is also given without them, by
pairs of the same task.
"""

from __future__ import annotations

import json
import math
import os
import platform
import re
import subprocess
from collections import Counter, defaultdict
from datetime import UTC, datetime
from pathlib import Path

HARNESS_REPO = "https://github.com/lexmount/webstone"
HARNESS_REV = "a27f8e55f769a3e19b2834c31098e01c4c685fc4"
#: LexBench-Web-Fetch v5.0.0 as the harness pins it (data lock, ``category-balanced``: 532 tasks).
DATASET = "category-balanced"
DATASET_REVISION = "f0ddb11f6d8e07e04645a958f2be7f770c379df8"
RESTRICTED = "access-restricted"
#: The dataset's tracks under the names the published tables use; the table's categories.
TRACKS = {"web": "static", "challenge": "popular", "risk_control": RESTRICTED}
#: Why a task failed, in the order the report lists them.
CAUSES = ("refused", "robots", "timeout", "engine error", "empty content", "wrong region")
#: pageon's rows: its defaults (an agent that says so), and the browser profile a person's
#: visit uses (one Chrome 159 at the protocol layers). Neither checks robots.txt, which is for crawlers.
PAGEON = {
    "pageon": [],
    "pageon-browser": ["--profile", "chrome"],
}
#: On request, a row of its own: hidden text too, as the harness's Chromium row has it.
HIDDEN = {"pageon-hidden": ["--hidden"]}


#: The only fields a committed task line has: what was asked, the verdict and timing.
FIELDS = (
    "case_id",
    "track",
    "category",
    "url",
    "provider",
    "started_at",
    "elapsed_ms",
    "ok",
    "status",
    "error_type",
    "content_chars",
    "excluded",
    "passed",
)


# The harness's own Chromium baseline needs its `headless-eval` extra; every `uv` call names it,
# or `uv run` would sync it away again.
UV = ("--frozen", "--extra", "headless-eval")

#: A pattern of the scorer that takes cubic time on long runs of spaces (padded tables): one answer
#: then holds the interpreter lock for hours. The second finds the same matches in linear time: it
#: starts only where a run starts, as a later start in the run ends at the same place.
SLOW_BREAK = r"(?: {2,}|\\{1,2})[ \t]*\n"
FAST_BREAK = r"(?:(?<! ) {2,}+|\\{1,2})[ \t]*+\n"


class LinearRe:
    """The ``re`` module with ``SLOW_BREAK`` replaced by its equal."""

    def __getattr__(self, name):
        return getattr(re, name)

    @staticmethod
    def sub(pattern, *args, **kwargs):
        return re.sub(FAST_BREAK if pattern == SLOW_BREAK else pattern, *args, **kwargs)


def scrub(record: dict, passed: bool, track: str | None) -> dict:
    """One committed task line from a harness result: never its headers, cookies, content,
    provider metadata or artifact path."""
    metrics = record.get("metrics") or {}
    excluded = bool(metrics.get("evaluation_excluded"))
    return {
        "case_id": record["case_id"],
        "track": TRACKS.get(track, track),
        "category": record.get("category"),
        "url": record.get("url"),
        "provider": record.get("provider"),
        "started_at": record.get("started_at"),
        "elapsed_ms": round(record.get("elapsed_ms") or 0),
        "ok": bool(record.get("ok")),
        "status": record.get("status_code"),
        "error_type": record.get("error_type"),
        "content_chars": metrics.get("content_chars", metrics.get("output_chars")),
        "excluded": excluded,
        "passed": passed and not excluded,
    }


def cause(row: dict) -> str | None:
    """The cause class of a failed task; ``None`` for a pass."""
    if row.get("passed"):
        return None
    kind = row.get("error_type")
    if kind == "access_refused":
        return "refused"
    if kind == "robots_disallowed":
        return "robots"
    if kind == "timeout":
        return "timeout"
    if not row.get("ok"):
        return "engine error"
    return "empty content" if not row.get("content_chars") else "wrong region"


def _share(passed: int, total: int) -> float | None:
    return round(100 * passed / total, 1) if total else None


def sign_test(wins: int, losses: int) -> float:
    """The two-sided exact sign test: how likely a split at least this uneven is by chance."""
    n = wins + losses
    tail = sum(math.comb(n, k) for k in range(min(wins, losses) + 1))
    return min(1.0, 2 * tail / 2**n)


def paired(rows: list[dict], a: str, b: str) -> dict:
    """The tasks only one of two engines passed, over the tasks both ran."""
    of = lambda e: {r["case_id"]: r["passed"] for r in rows if r["provider"] == e}  # noqa: E731
    x, y = of(a), of(b)
    both = x.keys() & y.keys()
    wins = sum(x[c] and not y[c] for c in both)
    losses = sum(y[c] and not x[c] for c in both)
    return {"tasks": len(both), "wins": wins, "losses": losses, "p": round(sign_test(wins, losses), 3)}


def summarize(rows: list[dict], settings: dict) -> dict:
    """Every category per engine, both totals, failures by cause and pageon-only failures.
    A run with non-default pageon settings gets no headline."""
    rows = [r for r in rows if not r.get("excluded")]
    engines = sorted({r["provider"] for r in rows})
    categories = sorted({r["track"] for r in rows})
    table: dict = {}
    for e in engines:
        mine = [r for r in rows if r["provider"] == e]
        per = {}
        for c in categories:
            cell = [r for r in mine if r["track"] == c]
            per[c] = {"tasks": len(cell), "passed": sum(r["passed"] for r in cell)}
            per[c]["percent"] = _share(per[c]["passed"], per[c]["tasks"])
        rest = [r for r in mine if r["track"] != RESTRICTED]
        table[e] = {
            "categories": per,
            "total": {
                "tasks": len(mine),
                "passed": sum(r["passed"] for r in mine),
                "percent": _share(sum(r["passed"] for r in mine), len(mine)),
            },
            "total_without_restricted": {
                "tasks": len(rest),
                "passed": sum(r["passed"] for r in rest),
                "percent": _share(sum(r["passed"] for r in rest), len(rest)),
            },
            "causes": dict(Counter(c for r in mine if (c := cause(r)))),
        }
    # Per pageon row: the tasks it failed that another engine (not pageon) passed, by cause.
    passed_elsewhere = {r["case_id"] for r in rows if not r["provider"].startswith("pageon") and r["passed"]}
    pageon_only = {}
    for e in (e for e in engines if e.startswith("pageon")):
        by: dict = defaultdict(list)
        for r in rows:
            if r["provider"] == e and not r["passed"] and r["case_id"] in passed_elsewhere:
                by[cause(r)].append({"case_id": r["case_id"], "track": r["track"], "url": r["url"]})
        ranked = sorted(by.items(), key=lambda kv: (-len(kv[1]), CAUSES.index(kv[0])))
        pageon_only[e] = [{"cause": c, "count": len(v), "tasks": v} for c, v in ranked]
    return {
        "headline": settings.get("default", False),
        "label": None if settings.get("default") else "non-default pageon settings: not a headline result",
        "engines": table,
        "pageon_only": pageon_only,
        "paired": {
            e: {
                "all": paired(rows, e, "chromium"),
                "without_restricted": paired([r for r in rows if r["track"] != RESTRICTED], e, "chromium"),
            }
            for e in pageon_only
            if "chromium" in engines
        },
    }


def markdown(summary: dict, settings: dict) -> str:
    """The summary as the benchmarks page shows it."""
    engines = list(summary["engines"])
    cats = sorted({c for e in engines for c in summary["engines"][e]["categories"]})
    pct = lambda x: "–" if x["percent"] is None else f"{x['percent']} % ({x['passed']}/{x['tasks']})"  # noqa: E731
    lines = [
        f"Webstone LexBench-Web-Fetch ({DATASET}, dataset {DATASET_REVISION[:7]}, harness {HARNESS_REV[:7]}), "
        f"{settings.get('date')}, {settings.get('host')}"
    ]
    if summary["label"]:
        lines.append(f"\n**{summary['label']}**")
    if refused := settings.get("unrunnable"):
        lines.append(
            f"\n{len(refused['tasks'])} tasks the pinned harness refuses for every engine "
            f"({'; '.join(refused['reasons'])}) are left out of every total."
        )
    lines += ["", "| Category | " + " | ".join(engines) + " |", "| --- |" + " --- |" * len(engines)]
    for c in cats:
        name = c
        lines.append(
            f"| {name} | "
            + " | ".join(pct(summary["engines"][e]["categories"].get(c, {"percent": None})) for e in engines)
            + " |"
        )
    lines.append("| **Total** | " + " | ".join(pct(summary["engines"][e]["total"]) for e in engines) + " |")
    lines.append(
        f"| **Total without {RESTRICTED}** | "
        + " | ".join(pct(summary["engines"][e]["total_without_restricted"]) for e in engines)
        + " |"
    )
    if summary["paired"]:
        lines += ["", "Tasks only one of the two passed, against chromium (exact sign test):", ""]
        for e, of in summary["paired"].items():
            for name, p in ((f"without {RESTRICTED}", of["without_restricted"]), ("all", of["all"])):
                lines.append(f"- {e}, {name}: {p['wins']} won, {p['losses']} lost of {p['tasks']}, p = {p['p']}")
    lines += ["", "Failures by cause:", ""]
    for e in engines:
        causes = summary["engines"][e]["causes"]
        lines.append(f"- {e}: " + (", ".join(f"{c} {causes[c]}" for c in CAUSES if c in causes) or "none"))
    for e, ranked in summary["pageon_only"].items():
        if ranked:
            lines += ["", f"{e}: failures another engine passed, by cause:", ""]
            lines += [f"- {p['cause']}: {p['count']}" for p in ranked]
    return "\n".join(lines) + "\n"


def harness(cache: Path, *, node: bool) -> Path:
    """The harness at the pinned commit, with its locked environment (and its locked Node
    packages when Chromium is scored: it converts Chromium's DOM with node-html-markdown)."""
    root = cache / "webstone"
    if not (root / ".git").is_dir():
        subprocess.run(["git", "clone", "--quiet", HARNESS_REPO, str(root)], check=True)
    head = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    if head != HARNESS_REV:
        subprocess.run(["git", "-C", str(root), "fetch", "--quiet", "origin", HARNESS_REV], check=True)
        subprocess.run(["git", "-C", str(root), "checkout", "--quiet", HARNESS_REV], check=True)
    subprocess.run(["uv", "sync", *UV, "--quiet"], cwd=root, env=_env(), check=True)
    if node:
        subprocess.run(["npm", "ci", "--silent", "--ignore-scripts"], cwd=root, check=True)
    return root


def _env() -> dict:
    """The harness's own environment: not the bench's virtualenv, with this package importable."""
    env = {k: v for k, v in os.environ.items() if k != "VIRTUAL_ENV"}
    env["PYTHONPATH"] = str(Path(__file__).resolve().parents[1])
    return env


def _in_harness(root: Path, args: list[str], **kw) -> subprocess.CompletedProcess:
    env = _env()
    return subprocess.run(
        ["uv", "run", *UV, "python", "-m", "pageon_bench.webstone_provider", *args], cwd=root, env=env, **kw
    )


def run(
    out: Path,
    binary: str,
    *,
    chromium: str | None,
    cache: Path,
    cases: str | None = None,
    workers: int = 4,
    shards: int = 6,
    timeout: int = 30,
    browser: bool = True,
    hidden: bool = False,
) -> dict:
    """Runs the suite and writes the run directory; returns the summary."""
    root = harness(cache, node=chromium is not None)
    subprocess.run(
        ["uv", "run", *UV, "python", "-m", "harness.benchmarks.data"],
        cwd=root,
        env=_env(),
        check=True,
        stdout=subprocess.DEVNULL,
    )
    home = Path(os.environ.get("WEBSTONE_DATASET_CACHE", Path.home() / ".webstone" / "datasets"))
    tasks = home / "webfetch" / DATASET_REVISION / "definitions" / "evaluation" / DATASET / "dataset.json"
    if not tasks.is_file():
        raise RuntimeError(f"the harness prepared no {DATASET} tasks at {tasks}")
    # The edition binds its dataset by hash (no third-party captures): install the verified copy
    # once; later runs only verify it.
    manifest = ["--manifest", str(tasks.parent / "source-inputs.json")]
    importer = ["uv", "run", *UV, "python", "scripts/import_reference_inputs.py", *manifest]
    quiet = {"cwd": root, "env": _env(), "capture_output": True}
    if subprocess.run([*importer, "--check"], **quiet).returncode != 0:
        subprocess.run([*importer, "--source", str(tasks.parent)], **quiet, check=True)
    out.mkdir(parents=True, exist_ok=False)
    rows = dict(PAGEON) if browser else {"pageon": PAGEON["pageon"]}
    if hidden:
        rows |= HIDDEN
    if browser:
        page = out.parent / ".probe.html"
        page.parent.mkdir(parents=True, exist_ok=True)
        page.write_text("ok")
        probe = [binary, "fetch", page.resolve().as_uri(), "--profile", "chrome", "--dump", "text"]
        found = subprocess.run(probe, capture_output=True).returncode == 0
        page.unlink()
        if not found:
            raise RuntimeError(
                "this pageon build has no browser profile: build it with `--features chrome`, "
                "or pass --no-browser-profile"
            )
    providers = {name: {"type": "pageon_fetch", "binary": binary, "args": args} for name, args in rows.items()}
    if chromium:
        providers["chromium"] = {"type": "headless_markdown", "engine": "chromium", "binary": chromium}
    config = out / "providers.json"
    config.write_text(json.dumps({"providers": providers}, indent=2) + "\n")
    version = subprocess.run([binary, "--version"], capture_output=True, text=True).stdout.strip()
    settings = {
        "date": datetime.now(UTC).date().isoformat(),
        "host": f"{platform.system()} {platform.machine()}",
        "pageon": version,
        # Each pageon row's flags on top of the defaults (agent profile);
        # every row asks for the whole page (`--whole-page --budget`), as the harness scores
        # whole pages.
        "budget": "whole page",
        "pageon_rows": rows,
        # pageon's defaults on the whole suite; a subset is no headline either.
        "default": cases is None,
        "cases": cases,
        "harness": HARNESS_REV,
        # The harness's scoring with one pattern run in linear time; it finds the same matches.
        "replaced_patterns": {SLOW_BREAK: FAST_BREAK},
        "dataset": {"name": DATASET, "revision": DATASET_REVISION},
        "chromium": chromium and Path(chromium).name,
        "timeout_s": timeout,
        "shards": shards,
    }
    if cases is None:
        # The pinned harness refuses some tasks for every engine (its preflight); run the rest.
        refused = json.loads(
            _in_harness(root, ["unrunnable", str(tasks)], check=True, capture_output=True, text=True).stdout
        )
        if refused:
            settings["unrunnable"] = {"tasks": sorted(refused), "reasons": sorted(set(refused.values()))}
        ids = [c["id"] for c in json.loads(tasks.read_text(encoding="utf-8"))["cases"] if c["id"] not in refused]
    else:
        ids = [c for c in cases.split(",") if c]
    (out / "run.json").write_text(json.dumps(settings, indent=2) + "\n")
    # The harness's own evidence holds response bodies: it stays in the ignored cache.
    raw = cache / "webstone-runs" / out.name
    # The harness runs each provider's tasks one after another and scores every answer in
    # Python under one interpreter lock (about 20 s of CPU a task on whole pages): one harness
    # process keeps one core busy and takes hours. Shards of the tasks run in processes side by
    # side; their answers are exported and joined.
    shards = max(1, min(shards, len(ids)))
    procs = []
    for k in range(shards):
        args = [
            "--dataset",
            str(tasks),
            "--provider-config",
            str(config),
            "--providers",
            ",".join(providers),
            "--workers",
            str(workers),
            "--timeout",
            str(timeout),
            "--max-failure-retries",
            "1",
            "--measure-only",
            "--output",
            str(raw / f"shard-{k:02}"),
            "--case-ids",
            ",".join(ids[k::shards]),
        ]
        command = ["uv", "run", *UV, "python", "-m", "pageon_bench.webstone_provider", *args]
        procs.append(subprocess.Popen(command, cwd=root, env=_env()))
    failed = [k for k, p in enumerate(procs) if p.wait() != 0]
    if failed:
        raise RuntimeError(f"harness shards {failed} failed; their evidence is under {raw}")
    lines = []
    for k in range(shards):
        part = out / f".tasks-{k:02}.jsonl"
        _in_harness(root, ["export", str(raw / f"shard-{k:02}"), str(part), str(tasks)], check=True)
        lines += [line for line in part.read_text().splitlines() if line.strip()]
        part.unlink()
    (out / "tasks.jsonl").write_text("".join(line + "\n" for line in lines))
    rows = [json.loads(line) for line in (out / "tasks.jsonl").read_text().splitlines() if line.strip()]
    summary = summarize(rows, settings)
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    (out / "summary.md").write_text(markdown(summary, settings))
    return summary
