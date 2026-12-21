"""Regression checks for offline engine comparisons."""

import json
from types import SimpleNamespace

import pytest

from pageon_bench import engines


@pytest.mark.parametrize("as_json", [True, False])
def test_failure_keeps_successful_engine_results(monkeypatch, tmp_path, as_json, capsys):
    def fail(*args):
        raise RuntimeError("browser unavailable")

    monkeypatch.setattr(engines, "har_of", lambda _: ("https://example.org", {}))
    monkeypatch.setattr(engines, "_chromium", fail)
    stats = {"ms": 10, "cpu_s": 0.1, "memory_mb": 20, "chars": 17}
    monkeypatch.setattr(engines, "_pageon", lambda *_: stats)
    args = SimpleNamespace(recordings=[tmp_path / "ep.json"], pageon="pageon", runs=1, json=as_json)
    assert engines.main(args) == 1
    output = capsys.readouterr().out
    assert "browser unavailable" in output
    if as_json:
        assert json.loads(output)[0]["pageon"] == stats
    else:
        assert "10 ms" in output


def test_large_view_counts_characters_from_renamed_binary(tmp_path):
    binary = tmp_path / "candidate"
    binary.write_text('#!/bin/sh\nwhile [ $# -gt 0 ]; do last=$1; shift; done\ncat "$last"\n')
    binary.chmod(0o700)
    view = tmp_path / "view"
    view.write_text("é" * 250_000)
    assert engines._pageon(str(binary), str(view), tmp_path / "ep.json")["chars"] == 250_000
