"""Ref identity across the native capture API."""

from pathlib import Path

import pageon
import pytest


def test_replacement_cannot_inherit_a_python_target():
    corpus = Path(__file__).resolve().parents[3] / "crates/pageon-agent/tests/corpus/sequences/rerender-same"
    first, second = [pageon.Capture.load(str(corpus / f"step-{i}.capture.json.gz")) for i in (0, 1)]
    episode = pageon.Episode()
    assert 'button e1 "Item 0"' in episode.observe(first)
    target = episode.resolve("e1", first)
    assert isinstance(target.document_generation, int)
    assert not hasattr(target, "relocated")
    view = episode.observe(second)
    with pytest.raises(pageon.RefError) as err:
        episode.resolve("e1", second)
    assert err.value.kind == "stale"
    fresh = next(line.split()[1] for line in view.splitlines() if '"Item 0"' in line)
    new = episode.resolve(fresh, second)
    assert new.document_generation == target.document_generation
    assert new.backend_node_id != target.backend_node_id
