"""report.json + report.md and the gate verdict."""

from __future__ import annotations

import json
import statistics
from collections import Counter
from pathlib import Path

from . import stats
from .corpus import CORPUS

BASELINES = ("playwright_mcp", "browsergym", "browser_use")
PAGEON = ("pageon_full", "pageon_diff")


def read_episodes(run: Path, cfg: dict) -> tuple[list[dict], dict]:
    """Only score unambiguous records from the planned paired trials."""
    tasks, formats, runs = cfg["tasks"], cfg["formats"], cfg["runs"]
    tasks_set, formats_set = set(tasks), set(formats)
    expected = len(tasks_set) * len(formats_set) * runs
    episodes = {}
    duplicates = set()
    invalid = 0
    path = run / "episodes.jsonl"
    if path.exists():
        with path.open("rb") as stream:
            for line in stream:
                try:
                    row = json.loads(line)
                    key = row["task"], row["format"], row["run_index"]
                    if (
                        key[0] not in tasks_set
                        or key[1] not in formats_set
                        or type(key[2]) is not int
                        or not 0 <= key[2] < runs
                        or type(row["seed"]) is not int
                        or row["seed"] != cfg["seed"] * 1000 + key[2]
                        or not isinstance(row["success"], bool)
                        or not isinstance(row["steps"], list)
                        or not all(
                            isinstance(step, dict)
                            and step.get("outcome")
                            in ("ok", "done", "invalid_action", "unknown_ref", "no_box", "error")
                            and all(
                                type(step.get(k, 0)) is int and step.get(k, 0) >= 0
                                for k in ("observation_tokens", "prompt_tokens", "cached_tokens")
                            )
                            and isinstance(step.get("outcomes", []), list)
                            for step in row["steps"]
                        )
                        or (not row["steps"] and not row.get("failure_cause"))
                    ):
                        invalid += 1
                        continue
                except (ValueError, TypeError, KeyError):
                    invalid += 1
                    continue
                if key in episodes:
                    duplicates.add(key)
                episodes[key] = row
    for key in duplicates:
        del episodes[key]
    issues = dict(
        missing=expected - len(episodes),
        duplicate=len(duplicates),
        invalid=invalid,
        infrastructure=sum(bool(r.get("failure_cause")) for r in episodes.values()),
    )
    if expected <= 0 or expected != len(tasks) * len(formats) * runs:
        issues["invalid"] += 1
    return list(episodes.values()), issues


def token_sizes() -> list[dict]:
    """Untruncated o200k sizes of every format on the real corpus pages, offline."""
    from .capture import read_capture
    from .formats import full_sizes

    rows = []
    for p in sorted(CORPUS.glob("real-*.capture.json.gz")):
        rows.append({"page": p.name.removesuffix(".capture.json.gz"), **full_sizes(read_capture(p), p)})
    return rows


def _cell(fmt: str, eps: list[dict]) -> dict:
    mine = [e for e in eps if e["format"] == fmt]
    tasks = stats.per_task(mine)
    mean, lo, hi = stats.ci(list(tasks.values()))
    steps = [s for e in mine for s in e["steps"]]
    toks = [s.get("observation_tokens", 0) for s in steps]
    prompt = sum(s.get("prompt_tokens", 0) for s in steps)
    cached = sum(s.get("cached_tokens", 0) for s in steps)
    failures = Counter(e["task"] for e in mine for step in e["steps"] if step.get("outcome") == "unknown_ref")
    reasons = Counter(
        s.get("resolution")
        if s.get("resolution") in ("unknown", "ambiguous", "covered", "stale", "reset")
        else "unclassified"
        for s in steps
        if s.get("outcome") == "unknown_ref"
    )
    invalid_replies = sum(s.get("outcome") == "invalid_action" for s in steps)
    no_box = sum(s.get("outcome") == "no_box" for s in steps)
    invalid = invalid_replies + no_box + failures.total()
    return {
        "format": fmt,
        "episodes": len(mine),
        "success": round(mean, 4),
        "ci95": [round(lo, 4), round(hi, 4)],
        "tokens_per_step": {
            "mean": round(statistics.mean(toks), 1) if toks else 0,
            "median": statistics.median(toks) if toks else 0,
        },
        "steps_per_task": round(len(steps) / len(mine), 2) if mine else 0,
        "unknown_refs_by_task": dict(failures.most_common()),
        "invalid_replies": invalid_replies,
        "resolution_failures": dict(reasons),
        "no_box": no_box,
        "after_prior_action": sum(s.get("outcome") == "unknown_ref" and len(s.get("outcomes", [])) > 1 for s in steps),
        "invalid_action_rate": round(invalid / len(steps), 4) if steps else 0,
        "cache_hit_rate": round(cached / prompt, 4) if prompt else 0,
        "infra_failures": sum(1 for e in mine if e.get("failure_cause")),
    }


def versions() -> dict:
    import importlib.metadata as md

    def ver(p: str) -> str:
        try:
            return md.version(p)
        except md.PackageNotFoundError:
            return "absent"

    return {
        p: ver(p)
        for p in ("pageon-bench", "pageon", "browsergym-core", "browsergym-miniwob", "playwright", "browser-use")
    }


def build(run: Path) -> dict:
    cfg = json.loads((run / "config.json").read_text())
    eps, issues = read_episodes(run, cfg)
    planned = len(cfg["tasks"]) * len(cfg["formats"]) * cfg["runs"]
    # A verdict needs every planned episode and at least 3 runs per task.
    # Older MiniWoB runs predate scope metadata. The published suite had 125 tasks.
    full_suite = cfg.get("full_suite", cfg["suite"] != "miniwob" or len(cfg["tasks"]) == 125)
    complete = full_suite and not any(issues.values()) and cfg["runs"] >= 3
    cells = [_cell(f, eps) for f in cfg["formats"]]
    by = {c["format"]: c for c in cells}
    # Offline corpus sizes omit the live spatial supplement.
    sizes = [] if cfg.get("spatial") else cfg.get("token_sizes", [])
    pt = {f: stats.per_task([e for e in eps if e["format"] == f]) for f in cfg["formats"]}
    gate: dict = {"verdict": "INCONCLUSIVE", "rule": "gate-v2", "complete": complete}
    sensitivity = []
    p_arms = [f for f in PAGEON if f in by]
    b_arms = [f for f in BASELINES if f in by]
    if complete and p_arms and b_arms:

        def ratio(base: str) -> float | None:
            if not sizes or any(s.get(base, 0) <= 0 or s.get("pageon", 0) <= 0 for s in sizes):
                return None
            return statistics.median(s["pageon"] / s[base] for s in sizes)

        def size(base: str) -> float:
            return statistics.median([s[base] for s in sizes if s.get(base, 0) > 0] or [float("inf")])

        pmode = max(p_arms, key=lambda f: by[f]["success"])
        # Conservative: among equally successful baselines, compare against the most compact one.
        best = max(b_arms, key=lambda f: (by[f]["success"], -size(f)))

        for base in b_arms:
            d, lo, hi = stats.paired_diff(pt[pmode], pt[base])
            sensitivity.append(
                {
                    "baseline": base,
                    "paired_diff": round(d, 4),
                    "ci95": [round(lo, 4), round(hi, 4)],
                    "token_ratio_real_pages": ratio(base),
                    "verdict": stats.verdict(lo, hi, ratio(base), complete),
                }
            )
        d, lo, hi = stats.paired_diff(pt[pmode], pt[best])
        r = ratio(best)
        v = stats.verdict(lo, hi, r, complete)
        gate = {
            "verdict": v,
            "pageon_mode": pmode,
            "best_baseline": best,
            "paired_diff": round(d, 4),
            "ci95": [round(lo, 4), round(hi, 4)],
            "token_ratio_real_pages": r,
            "rule": "gate-v2",
            "complete": complete,
        }
    config = {k: cfg[k] for k in ("model", "model_hash", "runs", "seed", "max_steps", "retries", "suite")}
    config["budget"] = {"tokenizer": "o200k", "max_tokens": cfg["budget"]}
    config["versions"] = cfg.get("versions", {"pageon-bench": cfg.get("tool_version", "unknown")})
    config["protocol"] = cfg.get("protocol", "legacy-batch")
    config["coverage_issues"] = issues
    config["full_suite"] = full_suite
    config["episodes"] = {"planned": planned, "done": len(eps)}
    return {
        "schema": 2,
        "config": config,
        "cells": cells,
        "gate": gate,
        "sensitivity": sensitivity,
        "token_sizes": sizes,
    }


def render_md(rep: dict) -> str:
    def ratio(value):
        return "unavailable" if value is None else f"{value:.3f}"

    g = rep["gate"]
    out = ["# pageon serializer proof — report", ""]
    out.append(f"**Gate: {g['verdict']}**")
    if not g.get("complete", True):
        out.append("- not decidable: the run is incomplete or has fewer than 3 runs per task")
    if "pageon_mode" in g:
        out.append(f"- pageon arm: `{g['pageon_mode']}` vs best baseline `{g['best_baseline']}`")
        out.append(
            f"- paired success difference {g['paired_diff']:+.3f}, 95 % CI [{g['ci95'][0]:+.3f}, "
            f"{g['ci95'][1]:+.3f}]; real-page token ratio r = {ratio(g['token_ratio_real_pages'])}"
        )
    c = rep["config"]
    out.append(f"- Protocol: {c['protocol']}")
    if not g["complete"]:
        out.append("- Comparison withheld. Require the full suite, three or more repeats and complete paired evidence.")
        out.append("- Coverage issues: " + ", ".join(f"{k}={v}" for k, v in c["coverage_issues"].items()))
    out += [
        "",
        f"Model `{c['model']}` ({c['model_hash']}), budget {c['budget']['max_tokens']}/o200k, "
        f"{c['runs']} runs, seed {c['seed']}, max {c['max_steps']} steps; "
        f"{c['episodes']['done']}/{c['episodes']['planned']} episodes.",
        "",
        "| Format | Success | 95 % CI | Tokens/step (mean) | Steps/task "
        "| Invalid actions | Cache hits | Infra failures |",
        "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for x in rep["cells"]:
        out.append(
            f"| {x['format']} | {x['success']:.3f} | [{x['ci95'][0]:.3f}, {x['ci95'][1]:.3f}] | "
            f"{x['tokens_per_step']['mean']} | {x['steps_per_task']} | {x['invalid_action_rate']:.3f} | "
            f"{x['cache_hit_rate']:.3f} | {x['infra_failures']} |"
        )
    out += ["", "### Action diagnostics", ""]
    for x in rep["cells"]:
        refs = x["unknown_refs_by_task"]
        reasons = ", ".join(f"{key}={value}" for key, value in x["resolution_failures"].items())
        top = ", ".join(f"{task} ({count})" for task, count in list(refs.items())[:5])
        out.append(
            f"- {x['format']}: {x['invalid_replies']} invalid replies, {sum(refs.values())} unresolved "
            f"({x['after_prior_action']} after another action), {x['no_box']} without a box."
            + (f" Reasons: {reasons}. Most unresolved: {top}." if top else "")
        )
    if rep["sensitivity"]:
        out += [
            "",
            "Sensitivity (pageon vs every baseline):",
            "",
            "| Baseline | Paired diff | 95 % CI | Token ratio (real pages) | Verdict |",
            "| --- | --- | --- | --- | --- |",
        ]
        for s in rep["sensitivity"]:
            out.append(
                f"| {s['baseline']} | {s['paired_diff']:+.3f} | [{s['ci95'][0]:+.3f}, {s['ci95'][1]:+.3f}] | "
                f"{ratio(s['token_ratio_real_pages'])} | {s['verdict']} |"
            )
    if not rep["token_sizes"]:
        out.append("\nNo token corpus was saved with this run.")
        return "\n".join(out) + "\n"
    out += [
        "",
        "Untruncated o200k tokens on the real corpus pages:",
        "",
        "| Page | pageon | Playwright MCP | BrowserGym | browser-use 1.0 |",
        "| --- | --- | --- | --- | --- |",
    ]
    for s in rep["token_sizes"]:
        out.append(f"| {s['page']} | {s['pageon']} | {s['playwright_mcp']} | {s['browsergym']} | {s['browser_use']} |")
    out += ["", "Versions: " + ", ".join(f"{k} {v}" for k, v in c["versions"].items())]
    return "\n".join(out) + "\n"


def write(run: Path) -> dict:
    rep = build(run)
    (run / "report.json").write_text(json.dumps(rep, indent=2, ensure_ascii=False))
    (run / "report.md").write_text(render_md(rep))
    return rep


def gate_verdict(run: Path) -> str:
    return build(run)["gate"]["verdict"]
