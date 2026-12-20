import json

import pytest

from pageon_bench import report
from pageon_bench.agent import SYSTEM, parse


def test_single_action():
    assert "e12" not in SYSTEM and "{x}" not in SYSTEM
    assert parse("click e1\nclick e2").ident == "e1"


def test_diagnostics():
    rows = [
        {
            "task": "grid",
            "format": "pageon_full",
            "success": False,
            "steps": [
                {"outcome": "unknown_ref", "outcomes": ["ok", "unknown_ref"], "reply": "PRIVATE"},
                {"outcome": "invalid_action"},
                {"outcome": "no_box"},
            ],
        }
    ]
    cell = report._cell("pageon_full", rows)
    assert cell["unknown_refs_by_task"] == {"grid": 1}
    assert cell["after_prior_action"] == cell["invalid_replies"] == cell["no_box"] == 1
    assert "PRIVATE" not in json.dumps(cell)


def matrix(run):
    cfg = dict(
        model="local",
        model_hash="abc",
        suite="test",
        tasks=["test"],
        formats=["pageon_full", "browsergym"],
        runs=3,
        seed=1,
        max_steps=10,
        retries=1,
        budget=4000,
        tool_version="test",
    )
    (run / "config.json").write_text(json.dumps(cfg))
    return [
        dict(task="test", format=f, run_index=i, seed=1000 + i, success=f == "pageon_full", steps=[{"outcome": "ok"}])
        for f in cfg["formats"]
        for i in range(3)
    ]


@pytest.mark.parametrize(
    "fault", ["missing", "duplicate", "extra", "seed", "infra", "corrupt", "wrong-task", "bad-result"]
)
def test_gate_rechecks_matrix(tmp_path, fault):
    rows = matrix(tmp_path)
    log = tmp_path / "episodes.jsonl"
    log.write_text("".join(json.dumps(r) + "\n" for r in rows))
    assert report.write(tmp_path)["gate"]["verdict"] == "PASS"
    if fault == "missing":
        rows.pop()
    elif fault == "duplicate":
        rows[-1] = rows[0]
    elif fault == "extra":
        rows.append(rows[0])
    elif fault == "seed":
        rows[0]["seed"] = 42
    elif fault == "infra":
        rows[0]["failure_cause"] = "failure"
    elif fault == "wrong-task":
        rows[0]["task"] = "other"
    elif fault == "bad-result":
        rows[0]["success"] = "false"
    log.write_text("".join(json.dumps(r) + "\n" for r in rows) + ("{" if fault == "corrupt" else ""))
    assert report.gate_verdict(tmp_path) == "INCONCLUSIVE"
    assert not report.build(tmp_path)["sensitivity"]


def test_subset_cannot_decide(tmp_path):
    rows = matrix(tmp_path)
    config = tmp_path / "config.json"
    cfg = json.loads(config.read_text())
    cfg["full_suite"] = False
    config.write_text(json.dumps(cfg))
    (tmp_path / "episodes.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    assert report.gate_verdict(tmp_path) == "INCONCLUSIVE"


def test_resolution_reasons_are_bounded():
    steps = [{"outcome": "unknown_ref", "resolution": r} for r in ["covered", "stale", "unknown", "PRIVATE"]]
    cell = report._cell("pageon_full", [dict(task="test", format="pageon_full", steps=steps, success=False)])
    assert cell["resolution_failures"] == {"covered": 1, "stale": 1, "unknown": 1, "unclassified": 1}
    assert "PRIVATE" not in json.dumps(cell)


def test_spatial_gate_excludes_offline_text_ratios(tmp_path):
    rows = matrix(tmp_path)
    for row in rows:
        row["success"] = True
    config = tmp_path / "config.json"
    cfg = json.loads(config.read_text())
    cfg.update(spatial=True, protocol="spatial-v2", token_sizes=[{"pageon": 1, "browsergym": 10}])
    config.write_text(json.dumps(cfg))
    (tmp_path / "episodes.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    result = report.build(tmp_path)
    assert result["gate"]["verdict"] == "INCONCLUSIVE"
    assert result["gate"]["token_ratio_real_pages"] is None
    assert result["token_sizes"] == []
