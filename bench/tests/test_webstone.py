"""Webstone summaries offline: every cell, both totals, causes, and nothing private kept."""

from pageon_bench import webstone


def row(provider, case, category, passed, ok=True, error_type=None, chars=100):
    return {
        "case_id": case,
        "track": category,
        "category": category,
        "url": f"https://{case}.test/",
        "provider": provider,
        "ok": ok,
        "passed": passed,
        "error_type": error_type,
        "content_chars": chars,
        "excluded": False,
    }


ROWS = [
    row("pageon", "a", "static", True),
    row("chromium", "a", "static", True),
    row("pageon", "b", "dynamic", False, chars=0),
    row("chromium", "b", "dynamic", True),
    row("pageon", "c", "access-restricted", False, ok=False, error_type="access_refused"),
    row("chromium", "c", "access-restricted", False, ok=False, error_type="access_refused"),
]


def test_every_cell_and_both_totals():
    s = webstone.summarize(ROWS, {"default": True})
    p = s["engines"]["pageon"]
    assert s["headline"] and s["label"] is None
    assert p["categories"]["static"] == {"tasks": 1, "passed": 1, "percent": 100.0}
    assert p["total"] == {"tasks": 3, "passed": 1, "percent": 33.3}
    assert p["total_without_restricted"] == {"tasks": 2, "passed": 1, "percent": 50.0}
    assert p["causes"] == {"empty content": 1, "refused": 1}
    # Only b failed for pageon alone; c failed for both.
    assert s["pageon_only"] == {
        "pageon": [
            {
                "cause": "empty content",
                "count": 1,
                "tasks": [{"case_id": "b", "track": "dynamic", "url": "https://b.test/"}],
            }
        ]
    }
    md = webstone.markdown(s, {"date": "2026-12-23", "host": "test"})
    assert "| access-restricted |" in md and "Total without access-restricted" in md


def test_engines_are_compared_by_pairs():
    s = webstone.summarize(ROWS, {"default": True})
    assert s["paired"]["pageon"]["without_restricted"] == {"tasks": 2, "wins": 0, "losses": 1, "p": 1.0}
    assert "0 won, 1 lost of 2" in webstone.markdown(s, {})
    # 44 to 37 is chance; 40 to 10 is not.
    assert webstone.sign_test(44, 37) > 0.5
    assert webstone.sign_test(40, 10) < 0.001
    assert webstone.sign_test(0, 0) == 1.0


def test_a_non_default_run_has_no_headline():
    s = webstone.summarize(ROWS, {"default": False})
    assert not s["headline"]
    assert "not a headline" in s["label"]
    assert "not a headline" in webstone.markdown(s, {})
    assert s["engines"]["pageon"]["total"]["tasks"] == 3
    assert s["engines"]["pageon"]["total_without_restricted"]["tasks"] == 2


def test_task_lines_keep_no_headers_cookies_or_bodies():
    record = {
        "case_id": "a",
        "category": "static",
        "url": "https://a.test/",
        "provider": "pageon",
        "started_at": "2026-12-23T00:00:00Z",
        "elapsed_ms": 812.4,
        "ok": True,
        "status_code": 200,
        "error_type": None,
        "title": "A",
        "final_url": "https://a.test/",
        "artifact_path": "artifacts/a.md",
        "metrics": {"content_chars": 1234, "matched_snippets": ["the page's own words"]},
        "provider_metadata": {"headers": {"set-cookie": "sid=s3cret"}, "content": "<html>body</html>"},
    }
    line = webstone.scrub(record, passed=True, track="risk_control")
    assert line["track"] == "access-restricted"
    assert tuple(line) == webstone.FIELDS
    text = repr(line)
    for private in ("s3cret", "set-cookie", "<html>", "artifacts/", "the page's own words"):
        assert private not in text
    assert line["passed"] and line["content_chars"] == 1234 and line["elapsed_ms"] == 812


def test_causes():
    assert webstone.cause(row("pageon", "x", "static", True)) is None
    assert webstone.cause(row("pageon", "x", "static", False, ok=False, error_type="robots_disallowed")) == "robots"
    assert webstone.cause(row("pageon", "x", "static", False, ok=False, error_type="timeout")) == "timeout"
    assert (
        webstone.cause(row("pageon", "x", "static", False, ok=False, error_type="navigation_error")) == "engine error"
    )
    assert webstone.cause(row("pageon", "x", "static", False)) == "wrong region"


def test_tasks_the_harness_refuses_are_named_beside_the_totals():
    s = webstone.summarize(ROWS, {"default": True})
    refused = {"tasks": ["x", "y"], "reasons": ["resource evidence binding is missing"]}
    md = webstone.markdown(s, {"unrunnable": refused})
    assert "2 tasks the pinned harness refuses for every engine (resource evidence binding is missing)" in md


def test_the_linear_line_break_pattern_finds_the_same_matches():
    import random
    import re
    import time

    from pageon_bench.webstone import FAST_BREAK, SLOW_BREAK, LinearRe

    rnd = random.Random(1)
    for _ in range(100_000):
        text = "".join(rnd.choice("  \t\\\nab|") for _ in range(rnd.randrange(24)))
        assert re.sub(SLOW_BREAK, "#", text) == LinearRe.sub(SLOW_BREAK, "#", text), repr(text)
        assert [m.span() for m in re.finditer(SLOW_BREAK, text)] == [m.span() for m in re.finditer(FAST_BREAK, text)]
    started = time.monotonic()
    LinearRe().sub(SLOW_BREAK, "#", (" " * 100_000 + "|") * 5)
    assert time.monotonic() - started < 1
