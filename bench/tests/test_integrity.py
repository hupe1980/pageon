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
        model_digest="a" * 64,
        native_digest="1" * 64,
        fixture_digest="2" * 64,
        adapter_digest="3" * 64,
        protocol="single-action-v1",
        versions={"pageon": "0.7.0"},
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
        dict(
            manifest_id=report.manifest_id(cfg),
            task="test",
            format=f,
            run_index=i,
            seed=1000 + i,
            success=f == "pageon_full",
            steps=[{"outcome": "ok"}],
        )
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
    for row in rows:
        row["manifest_id"] = report.manifest_id(cfg)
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
    for row in rows:
        row["manifest_id"] = report.manifest_id(cfg)
    (tmp_path / "episodes.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    result = report.build(tmp_path)
    assert result["gate"]["verdict"] == "INCONCLUSIVE"
    assert result["gate"]["token_ratio_real_pages"] is None
    assert result["token_sizes"] == []


def test_model_timeout_preserves_the_observation(monkeypatch, tmp_path):
    from pageon_bench import runner

    class Timeout:
        def act(self, messages):
            raise TimeoutError("PRIVATE")

    rec = runner.EpisodeRecord("task", "pageon_full", 0, 1000)
    monkeypatch.setattr(runner, "_count", lambda _: 123)
    with pytest.raises(TimeoutError):
        runner.model_step(Timeout(), [], "PRIVATE", "step.gz", rec)
    assert rec.steps == [dict(outcome="error", observation_tokens=123, capture="step.gz")]


def test_alias_and_adapter_drift_cannot_resume(tmp_path):
    rows = matrix(tmp_path)
    cfg = json.loads((tmp_path / "config.json").read_text())
    for key in [
        "model_digest",
        "adapter_digest",
        "native_digest",
        "fixture_digest",
        "protocol",
        "seed",
        "budget",
        "versions",
    ]:
        changed = dict(cfg, **{key: "b" * 64})
        assert not report.can_resume(cfg, changed)
    assert report.can_resume(cfg, dict(cfg, started="later"))
    assert not report.can_resume(dict(cfg, model_digest=None), dict(cfg, model_digest=None))
    (tmp_path / "episodes.jsonl").write_text(json.dumps(rows[0]) + "\n")
    valid, issues = report.read_episodes(tmp_path, cfg)
    assert len(valid) == 1 and issues["missing"] == len(rows) - 1
    assert report.read_episodes(tmp_path, dict(cfg, model_digest="c" * 64))[1]["invalid"] == 1


def test_interrupted_run_resumes_only_the_missing_cell(tmp_path, monkeypatch):
    from pageon_bench import cli, runner

    fixtures = tmp_path / "miniwob/miniwob/html/miniwob"
    fixtures.mkdir(parents=True)
    (fixtures / "example.html").write_text("fixture")
    monkeypatch.setattr(cli, "CACHE", tmp_path)
    monkeypatch.delenv("MINIWOB_URL", raising=False)
    monkeypatch.setattr(cli, "check_endpoint", lambda _: None)
    monkeypatch.setattr(runner, "Model", lambda *_: None)
    monkeypatch.setattr(runner, "all_tasks", lambda: ["test"])
    monkeypatch.setattr(report, "token_sizes", lambda: [])
    calls = []

    def play(task, fmt, cfg, i, model, out):
        calls.append(i)
        if calls == [0, 1]:
            raise KeyboardInterrupt
        return runner.EpisodeRecord(task, fmt, i, 1000 + i, steps=[dict(outcome="done", observation_tokens=20)])

    monkeypatch.setattr(runner, "play", play)
    run = tmp_path / "run"
    args = ["run", "--run-dir", str(run), "--runs", "2", "--formats", "pageon_full", "--model-digest", "a" * 64]
    assert cli.main(args) == 130
    assert cli.main(args) == 0
    assert cli.main(args) == 0
    assert calls == [0, 1, 1]
    assert report.build(run)["config"]["episodes"] == {"done": 2, "planned": 2}
    with pytest.raises(SystemExit, match="identical"):
        cli.main([*args[:-1], "b" * 64])
    (fixtures / "example.html").write_text("changed")
    with pytest.raises(SystemExit, match="identical"):
        cli.main(args)
