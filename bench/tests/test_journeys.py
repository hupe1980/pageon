"""Wrong states and interrupted runs must never produce a comparison."""

import itertools

import pytest

from pageon_bench.journeys import CASES, SURFACES, Failure, compare, reference, require


def complete():
    builds = ["candidate", "parent"]
    cells = [
        dict(
            budget=4000,
            cache="new-session",
            case=c,
            surface=s,
            build=b,
            trial=t,
            reason="ok",
            step_ms=[1, 2],
            tokens=10,
            sampled_peak_bytes=42,
        )
        for c, s, b, t in itertools.product(CASES, SURFACES, builds, range(30))
    ]
    return dict(budget=4000, cache="new-session", runs=30, cells=cells, builds=builds)


def test_paired():
    report = complete()
    result = compare(report)
    assert len(result["rows"]) == 18
    assert result["rows"][0]["median_change"] == [0, 0, 0, 0]
    report["cells"].pop()
    assert compare(report) == {"status": "incomplete"}


@pytest.mark.parametrize("case", CASES)
def test_incomplete(case):
    report = complete()
    next(c for c in report["cells"] if c["case"] == case)["reason"] = "timeout"
    assert compare(report) == {"status": "incomplete"}


def test_controlled_failure():
    with pytest.raises(Failure, match=r"^missing-control$"):
        reference("private path", "Absent")
    with pytest.raises(Failure, match=r"^effect-count$"):
        require(False, "effect-count")


def test_mismatch():
    for key in ("budget", "cache"):
        report = complete()
        report["cells"][0][key] = "changed"
        assert compare(report)["status"] == "mismatch"


def test_timeout(monkeypatch, tmp_path):
    from pageon_bench import journeys

    monkeypatch.setattr(journeys, "LIMIT", 0)
    assert journeys.run(tmp_path / "missing", "recover", "cli")["reason"] == "timeout"


@pytest.fixture
def isolated_session(monkeypatch):
    import tempfile

    with tempfile.TemporaryDirectory(dir="/tmp") as home:
        monkeypatch.setenv("PAGEON_SESSIONS", home)
        yield


def release_binary():
    import os
    from pathlib import Path

    if "PAGEON_BIN" not in os.environ:
        pytest.skip("set PAGEON_BIN to enable process tests")
    return Path(os.environ["PAGEON_BIN"]).resolve()


@pytest.mark.parametrize(
    ("case", "original", "replacement", "reason"),
    [
        ("recover", "Retained", "Changed", "lost-page"),
        ("find", "/effect/777", "/effect/other", "effect-count"),
        ("read", "/chapter", "/other", "wrong-destination"),
        ("confirm", "if(confirm('Continue?'))", "", "unexpected-effect"),
        ("confirm", "fetch('/effect/confirmed',{method:'POST'})", "this.textContent='Success'", "effect-count"),
        ("password", "oninput", "onunused", "effect-count"),
        ("cover", "/effect/done", "/effect/other", "effect-count"),
    ],
)
def test_wrong_state(case, original, replacement, reason, monkeypatch, isolated_session):
    from pageon_bench import journeys

    binary = release_binary()
    monkeypatch.setenv("PAGEON_SECRET_SHOP", journeys.SECRET)
    monkeypatch.setitem(journeys.PAGES, case, journeys.PAGES[case].replace(original, replacement))
    assert journeys.worker(binary, case, "cli")["reason"] == reason


def test_origin_isolation(monkeypatch, isolated_session):
    from pageon_bench import journeys

    binary = release_binary()
    monkeypatch.setenv("PAGEON_SECRET_SHOP", journeys.SECRET)
    import os
    from pathlib import Path

    sentinel = Path(os.environ["PAGEON_SESSIONS"]) / "existing-session"
    sentinel.write_text("unchanged")
    effects = []
    other = journeys.fixture("confirm", effects)
    try:
        extra = f"""<script>fetch("http://127.0.0.1:{other.server_port}/wrong",{{method:"POST"}})</script>"""
        monkeypatch.setitem(journeys.PAGES, "confirm", extra + journeys.PAGES["confirm"])
        assert journeys.worker(binary, "confirm", "cli")["reason"] == "ok"
        assert not effects
        assert sentinel.read_text() == "unchanged"
    finally:
        other.shutdown()
        other.server_close()


def test_interrupt_and_safe_report(monkeypatch, capsys, tmp_path):
    import json
    import sys

    from pageon_bench import journeys

    calls = 0

    def interrupt(*args):
        nonlocal calls
        calls += 1
        if calls > 2:
            raise KeyboardInterrupt
        return dict(reason="setup", step=0)

    monkeypatch.setattr(journeys, "run", interrupt)
    for extra in (["--json"], []):
        calls = 0
        monkeypatch.setattr(sys, "argv", ["suite", "--binary", str(tmp_path / journeys.CANARY), *extra])
        assert journeys.main() == 1
        output = capsys.readouterr().out
        assert journeys.CANARY not in output and str(tmp_path) not in output
        if extra:
            report = json.loads(output)
            assert report["elapsed_ms"] >= 0
            cells = report["cells"]
            assert len(cells) == 18
            assert all(c["reason"] == "incomplete" for c in cells[2:])


def test_offline_fixture_skips_reverse_dns(monkeypatch):
    import socket

    from pageon_bench import journeys

    monkeypatch.setattr(socket, "getfqdn", lambda *_: pytest.fail("unexpected DNS lookup"))
    with journeys.fixture("confirm", []) as server:
        server.shutdown()
        assert server.server_name == "127.0.0.1" and server.server_port > 0


def test_hung_client_is_stopped(monkeypatch, tmp_path):
    import time
    from types import SimpleNamespace

    import psutil

    from pageon_bench import journeys

    # Exercise the real process supervisor without importing browser bindings in the worker.
    worker = tmp_path / "worker.py"
    worker.write_text("import subprocess, sys\nsubprocess.run([sys.argv[sys.argv.index('--binary') + 1]])\n")
    monkeypatch.setattr(journeys, "__file__", worker)
    binary = tmp_path / "fake"
    pid = tmp_path / "child"
    binary.write_text(f"#!/bin/sh\necho $$ > '{pid}'\nexec /bin/sleep 30\n")
    binary.chmod(0o700)

    # Expire the worker deadline only after the client has started, even on a cold CI runner.
    def clock():
        return time.monotonic() + (journeys.LIMIT + 1 if pid.exists() and pid.stat().st_size else 0)

    monkeypatch.setattr(journeys, "time", SimpleNamespace(time=time.time, sleep=time.sleep, monotonic=clock))
    assert journeys.run(binary, "confirm", "cli")["reason"] == "timeout"
    child = int(pid.read_text())
    for _ in range(50):
        if not psutil.pid_exists(child):
            return
        time.sleep(0.02)
    pytest.fail("timed out process still exists")


def test_exception_is_never_exported(monkeypatch, tmp_path, capsys):
    import sys

    from pageon_bench import journeys

    def fail(*args, **kwargs):
        raise RuntimeError(journeys.CANARY)

    def simulate(binary, case, surface):
        with monkeypatch.context() as local:
            local.setattr(journeys.subprocess, "run", fail)
            return journeys.worker(binary, case, surface)

    monkeypatch.setattr(journeys, "run", simulate)
    for extra in (["--json"], []):
        argv = ["suite", "--binary", str(tmp_path / journeys.CANARY), "--case", "confirm", "--surface", "cli"]
        monkeypatch.setattr(sys, "argv", argv + extra)
        assert journeys.main() == 1
        output = capsys.readouterr().out
        assert journeys.CANARY not in output and "client-failure" in output
