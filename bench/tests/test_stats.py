from pageon_bench import stats


def test_bootstrap_is_deterministic_and_brackets_mean():
    v = [1, 0, 1, 1, 0, 1, 1, 1, 0, 1]
    a = stats.ci(v)
    assert a == stats.ci(v)
    assert a[1] <= a[0] <= a[2]


def test_edges():
    assert stats.ci([1.0] * 20) == (1.0, 1.0, 1.0)
    assert stats.ci([0.0] * 20) == (0.0, 0.0, 0.0)
    m, lo, hi = stats.ci([0.5])
    assert m == lo == hi == 0.5


def test_per_task_nests_runs():
    eps = [{"task": "a", "success": True}, {"task": "a", "success": False}, {"task": "b", "success": True}]
    assert stats.per_task(eps) == {"a": 0.5, "b": 1.0}


def test_paired_diff_uses_shared_tasks():
    d, lo, hi = stats.paired_diff({"a": 1.0, "b": 1.0, "c": 0.0}, {"a": 0.0, "b": 1.0})
    assert d == 0.5 and lo <= d <= hi


def test_missing_token_evidence_cannot_break_a_tie():
    assert stats.verdict(-0.01, 0.02, None) == "INCONCLUSIVE"


def test_synthetic_matrix_reconciles_both_families_without_exporting_page_data(tmp_path, capsys):
    import json

    from pageon_bench import cli, report
    from pageon_bench.formats import FORMATS

    tasks = [f"case-{i}" for i in range(125)]
    count = 0
    for family in ("synthetic-a", "synthetic-b"):
        run = tmp_path / family
        run.mkdir()
        cfg = dict(
            model="PRIVATE/path|<script>",
            model_digest=family[-1] * 64,
            model_family=family,
            quantization="synthetic",
            temperature=0,
            tokenizer="o200k",
            native_digest="1" * 64,
            fixture_digest="2" * 64,
            adapter_digest="3" * 64,
            tasks=tasks,
            formats=FORMATS,
            suite="miniwob",
            runs=3,
            seed=1,
            max_steps=10,
            retries=0,
            budget=4000,
            protocol="single-action-v1",
            full_suite=True,
            versions={"pageon": "0.7.0", "extra": "PRIVATE"},
            endpoint="PRIVATE",
        )
        (run / "config.json").write_text(json.dumps(cfg))
        identity = report.manifest_id(cfg)
        rows = [
            dict(
                manifest_id=identity,
                task=t,
                format=f,
                run_index=i,
                seed=1000 + i,
                success=i != 0,
                reward=float(i != 0),
                wall_ms=2,
                steps=[dict(outcome="ok", observation_tokens=100, reply="PRIVATE", capture="PRIVATE")],
            )
            for t in tasks
            for f in FORMATS
            for i in range(3)
        ]
        log = run / "episodes.jsonl"
        log.write_text("".join(json.dumps(r) + "\n" for r in rows))
        result = report.write(run)
        count += result["config"]["episodes"]["done"]
        assert result["gate"]["complete"]
        assert result["gate"]["verdict"] != "PASS"
        for cell in result["cells"]:
            assert cell["observation_tokens_per_success"] == 150
        for filename in ["report.json", "report.md"]:
            output = (run / filename).read_text()
            assert "PRIVATE" not in output and "<script>" not in output
    assert count == 3750
    a, b = tmp_path / "synthetic-a", tmp_path / "synthetic-b"
    assert report.compare(a, a)["verdict"] == "INCONCLUSIVE"
    tied = report.compare(a, b)
    assert tied["cells"] == 3750 and tied["verdict"] == "INCONCLUSIVE"
    assert tied["models"][0]["ci95"] == [0, 0]
    assert "PRIVATE" not in json.dumps(tied)
    for path in (a, b):
        log = path / "episodes.jsonl"
        rows = [json.loads(line) for line in log.read_text().splitlines()]
        for row in rows:
            if row["format"] == "pageon_full":
                row["success"] = True
                row["reward"] = 1.0
        log.write_text("".join(json.dumps(r) + "\n" for r in rows))
        assert report.compare(a, b)["verdict"] == ("PASS" if path == b else "INCONCLUSIVE")
    assert cli.main(["compare", str(a), str(b)]) == 0
    assert json.loads(capsys.readouterr().out)["cells"] == 3750
    for row in rows:
        if row["format"] == "pageon_full":
            row["steps"][0]["observation_tokens"] = 151
    log.write_text("".join(json.dumps(r) + "\n" for r in rows))
    assert report.compare(a, b)["verdict"] == "INCONCLUSIVE"
    for row in rows:
        if row["format"] == "playwright_mcp":
            row.update(success=False, reward=0)
    log.write_text("".join(json.dumps(r) + "\n" for r in rows))
    no_ratio = report.compare(a, b)
    assert no_ratio["verdict"] == "INCONCLUSIVE"
    assert no_ratio["models"][1]["observation_tokens_per_success"][1] is None
    log.write_text("".join(json.dumps(r) + "\n" for r in [rows[0], *rows[:-1]]))
    assert report.gate_verdict(b) == "INCONCLUSIVE"
    assert report.compare(a, b)["verdict"] == "INCONCLUSIVE"
