"""The examples run as printed, the docs hold them, and every Python block of the docs type-checks."""

from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path
from typing import get_type_hints

import pytest
from pageon import AsyncTab, Tab
from test_browser import BIN, _html

ROOT = Path(__file__).resolve().parents[3]
EXAMPLES = sorted((Path(__file__).parents[1] / "examples").glob("*.py"))
DOCS = [
    ROOT / "README.md",
    ROOT / "bindings" / "python" / "README.md",
    *sorted((ROOT / "site" / "content" / "docs").glob("*.md")),
]
SAYS = {
    "quickstart": ['link e1 "Learn more"', "Example Domains"],
    "records": ["Desk lamp 39.0", 'button e1 "Added"'],
    "several": ["['Example Domain', 'Lamps']"],
}
# What the blocks take for granted, and names of other libraries.
PRELUDE = """\
import asyncio
from typing import Any
from pageon import *
from pageon import Browser, Tab
browser: Browser = Browser()
tab: Tab = browser.tabs[0]
client: Any = None
messages: list[Any] = []
"""


def _blocks(path: Path) -> list[str]:
    return re.findall(r"^```python\n(.*?)^```", path.read_text(encoding="utf-8"), re.S | re.M)


@pytest.mark.skipif(BIN is None, reason="build the binary: cargo build -p pageon")
@pytest.mark.parametrize("example", EXAMPLES, ids=lambda p: p.stem)
def test_an_example_runs_as_printed(example: Path, tmp_path: Path) -> None:
    lamp = (
        "<article><h2>{}</h2><b class=price>{}</b><button onclick=\"this.textContent='Added'\">Add</button></article>"
    )
    more = "<a href=https://iana.example/domains>Learn more</a>"
    pages = [
        _html("https://example.com/", f"<title>Example Domain</title><h1>Example Domain</h1>{more}"),
        _html("https://iana.example/domains", "<h1>Example Domains</h1>"),
        _html(
            "https://shop.example/lamps",
            "<title>Lamps</title>" + lamp.format("Desk lamp", "EUR 39") + lamp.format("Floor lamp", ""),
        ),
    ]
    log = {"version": 1, "user_agent": "", "exchanges": pages, "clock": [1_800_000_000_000] * 256, "random": [1] * 64}
    (tmp_path / "web.json").write_text(json.dumps(log))
    # The example's browser is offline: this stands in for the binary.
    offline = tmp_path / "pageon"
    offline.write_text(f'#!/bin/sh\nexec {shlex.quote(str(BIN))} "$@" --replay={shlex.quote(str(tmp_path))}/web.json\n')
    offline.chmod(0o755)
    env = {**os.environ, "PAGEON_BIN": str(offline)}
    ran = subprocess.run([sys.executable, example], env=env, capture_output=True, text=True, timeout=60)
    assert ran.returncode == 0, ran.stderr
    for said in SAYS[example.stem]:
        assert said in ran.stdout


@pytest.mark.parametrize("example", EXAMPLES, ids=lambda p: p.stem)
def test_an_example_stands_in_the_docs(example: Path) -> None:
    assert any(example.read_text(encoding="utf-8") in _blocks(page) for page in DOCS)


def test_the_types_are_complete_and_the_docs_use_them(tmp_path: Path) -> None:
    pytest.importorskip("pyright")

    def pyright(*args: str) -> dict:
        ran = subprocess.run(
            [sys.executable, "-m", "pyright", "--outputjson", *args], cwd=tmp_path, capture_output=True
        )
        return json.loads(ran.stdout)

    types = pyright("--verifytypes", "pageon", "--ignoreexternal")["typeCompleteness"]
    # The adapter's base class is BrowserGym's, which has no types.
    unknown = [
        s["name"]
        for s in types["symbols"]
        if s["isExported"] and not s["isTypeKnown"] and not s["name"].startswith("pageon.browsergym")
    ]
    assert types["symbols"] and not unknown

    (tmp_path / "pyrightconfig.json").write_text(
        '{"reportUnusedExpression": false, "reportMissingImports": false, "strict": ["examples"]}'
    )
    (tmp_path / "examples").mkdir()
    for example in EXAMPLES:
        (tmp_path / "examples" / example.name).write_text(example.read_text(encoding="utf-8"))
    for page in DOCS:
        for n, block in enumerate(_blocks(page)):
            (tmp_path / f"{page.stem}_{n}.py").write_text(PRELUDE + block)
    found = pyright()["generalDiagnostics"]
    errors = [
        f"{Path(d['file']).name}:{d['range']['start']['line']}: {d['message']}"
        for d in found
        if d["severity"] == "error"
    ]
    assert not errors, "\n".join(errors)


@pytest.mark.parametrize("tab", [Tab, AsyncTab])
def test_frameworks_can_read_the_methods(tab: type) -> None:
    """They build a tool from a method's annotations and docstring at run time."""
    for name, method in vars(tab).items():
        if callable(method) and not name.startswith("_"):
            hints = get_type_hints(method)
            assert "return" in hints and method.__doc__, name
