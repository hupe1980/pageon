from pageon_bench.stats import verdict


def test_pass_by_ci():
    assert verdict(0.01, 0.10, r=1.0) == "PASS"


def test_pass_by_tokens():
    assert verdict(-0.01, 0.05, r=0.5) == "PASS"


def test_fail_by_ci():
    assert verdict(-0.10, -0.01, r=0.3) == "FAIL"


def test_fail_by_tokens():
    assert verdict(-0.01, 0.05, r=0.9) == "FAIL"


def test_inconclusive_wide_interval():
    assert verdict(-0.05, 0.08, r=0.9) == "INCONCLUSIVE"
    assert verdict(-0.05, 0.08, r=0.3) == "INCONCLUSIVE"


def test_incomplete_run_is_inconclusive():
    assert verdict(-0.01, 0.05, r=0.9, complete=False) == "INCONCLUSIVE"


def test_incomplete_never_decides():
    assert verdict(0.1, 0.2, r=0.1, complete=False) == "INCONCLUSIVE"
    assert verdict(-0.3, -0.2, r=0.9, complete=False) == "INCONCLUSIVE"


def test_cost_includes_failed_steps_and_failed_episodes():
    from pageon_bench.report import _cell

    def episode(success, *tokens):
        return dict(
            task="test",
            format="pageon_full",
            success=success,
            wall_ms=10,
            steps=[dict(outcome="ok", observation_tokens=n) for n in tokens],
        )

    failed = episode(False, 100)
    failed["steps"][0]["outcome"] = "error"
    rows = [episode(True, 40, 60), episode(True, 100), failed]
    cell = _cell("pageon_full", rows)
    assert cell["successes"] == 2
    assert cell["observation_tokens"] == 300
    assert cell["observation_tokens_per_success"] == 150
    assert cell["wall_ms"] == 30
    assert _cell("pageon_full", [failed])["observation_tokens_per_success"] is None
    del failed["steps"][0]["observation_tokens"]
    assert _cell("pageon_full", rows)["observation_tokens_per_success"] is None


def test_unknown_usage_is_distinct_from_zero_and_refusal():
    from pageon_bench.report import _cell

    base = dict(format="pageon_full", task="case", success=False)
    rows = [
        dict(base, failure_cause="setup", steps=[]),
        dict(base, steps=[dict(outcome="refused", observation_tokens=50)]),
        dict(base, steps=[dict(outcome="error", observation_tokens=40)]),
    ]
    cell = _cell("pageon_full", rows)
    assert cell["usage"]["prompt_tokens"] is None
    assert cell["observation_tokens"] == 90
    assert cell["refusals"] == cell["setup_failures"] == cell["action_errors"] == 1
