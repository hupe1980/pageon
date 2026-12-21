"""report.json + report.md and the gate verdict."""

from __future__ import annotations

import hashlib
import json
import re
import statistics
from collections import Counter
from pathlib import Path

from . import stats
from .corpus import CORPUS

BASELINES = ("playwright_mcp", "browsergym", "browser_use")
PAGEON = ("pageon_full", "pageon_diff")
PACKAGES = ("pageon-bench", "pageon", "browsergym-core", "browsergym-miniwob", "playwright", "browser-use", "openai")


def manifest_id(cfg: dict) -> str:
    """Bind each recorded cell to its exact settings, independent of start time."""
    raw = json.dumps({k: v for k, v in cfg.items() if k != "started"}, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(raw.encode()).hexdigest()


def pinned(cfg: dict) -> bool:
    return all(
        isinstance(cfg.get(k), str) and re.fullmatch("[a-f0-9]{64}", cfg[k])
        for k in ("model_digest", "native_digest", "adapter_digest", "fixture_digest")
    )


def can_resume(saved: dict, current: dict) -> bool:
    return pinned(current) and manifest_id(saved) == manifest_id(current)


def read_episodes(run: Path, cfg: dict) -> tuple[list[dict], dict]:
    """Only score unambiguous records from the planned paired trials."""
    tasks, formats, runs = cfg["tasks"], cfg["formats"], cfg["runs"]
    tasks_set, formats_set = set(tasks), set(formats)
    expected = len(tasks_set) * len(formats_set) * runs
    expected_id = manifest_id(cfg) if "model_digest" in cfg else None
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
                        row.get("manifest_id") != expected_id
                        or key[0] not in tasks_set
                        or key[1] not in formats_set
                        or type(key[2]) is not int
                        or not 0 <= key[2] < runs
                        or type(row["seed"]) is not int
                        or row["seed"] != cfg["seed"] * 1000 + key[2]
                        or not isinstance(row["success"], bool)
                        or type(row.get("wall_ms", 0)) is not int
                        or row.get("wall_ms", 0) < 0
                        or not isinstance(row["steps"], list)
                        or not all(
                            isinstance(step, dict)
                            and step.get("outcome")
                            in ("ok", "done", "invalid_action", "unknown_ref", "no_box", "error", "refused")
                            and all(
                                type(step.get(k, 0)) is int and step.get(k, 0) >= 0
                                for k in ("observation_tokens", "prompt_tokens", "cached_tokens", "completion_tokens")
                            )
                            and isinstance(step.get("outcomes", []), list)
                            for step in row["steps"]
                        )
                        or (not row["steps"] and not row.get("failure_cause"))
                    ):
                        invalid += 1
                        continue
                except (ValueError, TypeError, KeyError, AttributeError):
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
    successes = sum(e["success"] for e in mine)
    total = sum(toks) if all("observation_tokens" in step for step in steps) else None
    usage = {
        key: sum(s[key] for s in steps) if steps and all(key in s for s in steps) else None
        for key in ("prompt_tokens", "cached_tokens", "completion_tokens")
    }
    prompt, cached = usage["prompt_tokens"], usage["cached_tokens"]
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
        "successes": successes,
        "observation_tokens": total,
        "observation_tokens_per_success": total / successes if successes and total is not None else None,
        "wall_ms": sum(e["wall_ms"] for e in mine) if all("wall_ms" in e for e in mine) else None,
        "usage": usage,
        "setup_failures": sum(bool(e.get("failure_cause")) and not e["steps"] for e in mine),
        "refusals": sum(s["outcome"] == "refused" for s in steps),
        "action_errors": sum(s["outcome"] == "error" for e in mine if not e.get("failure_cause") for s in e["steps"]),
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
        "cache_hit_rate": round(cached / prompt, 4) if prompt and cached is not None else None,
        "infra_failures": sum(1 for e in mine if e.get("failure_cause")),
    }


def versions() -> dict:
    import importlib.metadata as md

    def ver(p: str) -> str:
        try:
            return md.version(p)
        except md.PackageNotFoundError:
            return "absent"

    return {p: ver(p) for p in PACKAGES}


def _public_config(cfg: dict) -> dict:
    """Expose aggregate provenance without copying model aliases, endpoints or arbitrary metadata."""
    numeric = ("runs", "seed", "max_steps", "retries", "budget")
    if any(type(cfg[k]) is not int for k in numeric):
        raise ValueError("Invalid benchmark settings")
    versions_in_run = cfg.get("versions", {})
    protocol = cfg.get("protocol")
    return {
        "manifest_id": manifest_id(cfg),
        "pinned": pinned(cfg),
        "runs": cfg["runs"],
        "seed": cfg["seed"],
        "max_steps": cfg["max_steps"],
        "retries": cfg["retries"],
        "suite": "miniwob" if cfg.get("suite") == "miniwob" else "other",
        "budget": {"tokenizer": "o200k", "max_tokens": cfg["budget"]},
        "versions": {
            k: v
            for k, v in versions_in_run.items()
            if k in PACKAGES and isinstance(v, str) and re.fullmatch(r"[0-9]+(?:[.][0-9]+){1,3}", v)
        },
        "protocol": protocol if protocol in ("single-action-v1", "spatial-v4") else "unverified",
    }


def _sizes(cfg: dict) -> list[dict]:
    if cfg.get("spatial"):
        return []
    keys = ("pageon", *BASELINES)
    sizes = []
    for i, size in enumerate(cfg.get("token_sizes", [])):
        if not isinstance(size, dict) or any(type(size.get(k)) is not int or size[k] < 0 for k in keys):
            return []
        sizes.append({"page": f"page-{i + 1}", **{k: size[k] for k in keys}})
    return sizes


def build(run: Path) -> dict:
    cfg = json.loads((run / "config.json").read_text())
    config = _public_config(cfg)
    if any(f not in (*BASELINES, *PAGEON, "pageon_compact") for f in cfg["formats"]):
        raise ValueError("Unknown observation format")
    eps, issues = read_episodes(run, cfg)
    planned = len(cfg["tasks"]) * len(cfg["formats"]) * cfg["runs"]
    # A verdict needs every planned episode and at least 3 runs per task.
    # Older MiniWoB runs predate scope metadata. The published suite had 125 tasks.
    full_suite = cfg.get("full_suite", cfg["suite"] != "miniwob" or len(cfg["tasks"]) == 125)
    full_suite = full_suite is True
    complete = full_suite and not any(issues.values()) and cfg["runs"] >= 3
    cells = [_cell(f, eps) for f in cfg["formats"]]
    task_ids = {t: f"task-{i + 1}" for i, t in enumerate(cfg["tasks"])}
    for cell in cells:
        cell["unknown_refs_by_task"] = {task_ids[t]: n for t, n in cell["unknown_refs_by_task"].items()}
    by = {c["format"]: c for c in cells}
    # Offline corpus sizes omit the live spatial supplement.
    sizes = _sizes(cfg)
    pt = {f: stats.per_task([e for e in eps if e["format"] == f]) for f in cfg["formats"]}
    gate: dict = {"verdict": "INCONCLUSIVE", "rule": "gate-v2", "complete": complete}
    sensitivity = []
    p_arms = [f for f in PAGEON if f in by]
    b_arms = [f for f in BASELINES if f in by]
    if complete and config["pinned"] and p_arms and b_arms:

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
    config["coverage_issues"] = issues
    config["full_suite"] = full_suite
    config["episodes"] = {"planned": planned, "done": len(eps)}
    return {
        "schema": 3,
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
    if not c["pinned"]:
        out.append("- Comparison withheld. Model, native, adapter or fixture identity is unavailable.")
    if not g["complete"]:
        out.append("- Comparison withheld. Require the full suite, three or more repeats and complete paired evidence.")
        out.append("- Coverage issues: " + ", ".join(f"{k}={v}" for k, v in c["coverage_issues"].items()))
    out += [
        "",
        f"Manifest `{c['manifest_id'][:12]}`, budget {c['budget']['max_tokens']}/o200k, "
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
            f"{ratio(x['cache_hit_rate'])} | {x['infra_failures']} |"
        )
    out += [
        "",
        "### Observation cost including failed attempts",
        "",
        "| Format | Successes / episodes | Total tokens | Tokens per success |",
        "| --- | --- | --- | --- |",
    ]
    for x in rep["cells"]:
        total = x["observation_tokens"]
        cost = x["observation_tokens_per_success"]
        display = f"{cost:,.1f}" if cost is not None else "unavailable"
        out.append(
            f"| {x['format']} | {x['successes']} / {x['episodes']} | "
            f"{total if total is not None else 'unavailable'} | {display} |"
        )
    out += ["", "### Action diagnostics", ""]
    for x in rep["cells"]:
        refs = x["unknown_refs_by_task"]
        reasons = ", ".join(f"{key}={value}" for key, value in x["resolution_failures"].items())
        top = ", ".join(f"{task} ({count})" for task, count in list(refs.items())[:5])
        out.append(
            f"- {x['format']}: {x['setup_failures']} setup failures, {x['refusals']} refusals, "
            f"{x['action_errors']} action errors, {x['invalid_replies']} invalid replies, {sum(refs.values())} misses "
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


def compare(first: Path, second: Path) -> dict:
    """Registered two-family contrast. Never select arms by observed success."""
    result = {"verdict": "INCONCLUSIVE", "cells": 0, "models": [], "contrast": ["pageon_full", "playwright_mcp"]}
    expected = dict(
        suite="miniwob",
        full_suite=True,
        protocol="single-action-v1",
        runs=3,
        seed=1,
        max_steps=10,
        temperature=0,
        budget=4000,
        tokenizer="o200k",
        retries=0,
    )
    pairs = []
    for path in (first, second):
        try:
            cfg = json.loads((path / "config.json").read_text())
        except (OSError, ValueError):
            return dict(result, reason="unreadable manifest")
        if (
            not isinstance(cfg, dict)
            or not pinned(cfg)
            or cfg.get("spatial")
            or not isinstance(cfg.get("versions"), dict)
            or not isinstance(cfg.get("tasks"), list)
            or not all(isinstance(t, str) and t for t in cfg["tasks"])
            or any(cfg.get(k) != v or type(cfg[k]) is not type(v) for k, v in expected.items())
            or cfg.get("formats") != [*PAGEON, *BASELINES]
            or len(cfg.get("tasks", [])) != 125
            or any(not isinstance(cfg.get(k), str) or not cfg[k].strip() for k in ("model_family", "quantization"))
        ):
            return dict(result, reason="unqualified settings")
        rows, issues = read_episodes(path, cfg)
        if any(issues.values()) or any(
            len(row["steps"]) > 10
            or type(row.get("reward")) not in (int, float)
            or not 0 <= row["reward"] <= 1
            or row["success"] != (row["reward"] > 0)
            or any(not 0 < step.get("observation_tokens", 0) <= 4000 for step in row["steps"])
            for row in rows
        ):
            return dict(result, reason="invalid or incomplete matrix")
        result["cells"] += len(rows)
        pairs.append((cfg, rows))
    a, b = (cfg for cfg, _ in pairs)
    if (
        a["model_digest"] == b["model_digest"]
        or a["model_family"].strip().casefold() == b["model_family"].strip().casefold()
        or any(a.get(k) != b.get(k) for k in ("tasks", "native_digest", "adapter_digest", "fixture_digest", "versions"))
    ):
        return dict(result, reason="same model family or incompatible runs")
    passed = True
    for cfg, rows in pairs:
        views = [[row for row in rows if row["format"] == fmt] for fmt in result["contrast"]]
        diff, lo, hi = stats.paired_diff(*(stats.per_task(group) for group in views), seed=42)
        costs = [
            _cell(fmt, group)["observation_tokens_per_success"]
            for fmt, group in zip(result["contrast"], views, strict=True)
        ]
        result["models"].append(
            dict(manifest_id=manifest_id(cfg), paired_diff=diff, ci95=[lo, hi], observation_tokens_per_success=costs)
        )
        passed &= lo > 0 and None not in costs and costs[0] <= costs[1]
    if passed:
        result["verdict"] = "PASS"
    return result


def gate_verdict(run: Path) -> str:
    return build(run)["gate"]["verdict"]
