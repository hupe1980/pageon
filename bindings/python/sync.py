"""Writes ``pageon/_sync`` from ``pageon/_async``: the same API without ``async``.

In ``bench``, after an edit of ``_async``: ``uv run python ../bindings/python/sync.py``. With ``--check``
it writes nothing and exits with 1 when ``_sync`` is stale.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

PACKAGE = Path(__file__).resolve().parent / "python" / "pageon"
SOURCE = PACKAGE / "_async" / "__init__.py"
TARGET = PACKAGE / "_sync" / "__init__.py"
RUFF = Path(__file__).resolve().parents[2] / "bench" / "pyproject.toml"

RULES = [
    (
        r'"""The asyncio API\..*?"""',
        '"""The API for threads and scripts. Generated from ``pageon._async`` by ``sync.py``: do not edit."""',
    ),
    (r"; an async one starts with its first use", ""),
    (r"# sync: ", ""),
    (r"Awaitable\[Json \| None\]", "Json | None"),
    (r"Awaitable\[(None|bool)\] \| ", ""),
    (r"import Awaitable, ", "import "),
    (r"__a(enter|exit)__", r"__\1__"),
    (r"\bawait AsyncPipe\.start\(", "Pipe("),
    (r"\b(async|await) ", ""),
    (r"\basyncio\b", "threading"),
    (r"\bsettle\b", "settled"),
    (r"\bAsync(?=(BrowserTool|Browser|Tab|Toolset|Pipe)\b)", ""),
]


def generate() -> str:
    text = SOURCE.read_text(encoding="utf-8")
    for pattern, new in RULES:
        text, found = re.subn(pattern, new, text, flags=re.S)
        assert found, f"{pattern} no longer occurs in {SOURCE}"
    for step in (["check", "-q", "--select", "I", "--fix-only"], ["format", "-q"]):
        args = [sys.executable, "-m", "ruff", *step, "--config", str(RUFF), "--stdin-filename", str(TARGET), "-"]
        text = subprocess.run(args, input=text, capture_output=True, text=True, check=True).stdout
    return text


if __name__ == "__main__":
    text = generate()
    if "--check" in sys.argv:
        sys.exit(TARGET.read_text(encoding="utf-8") != text and f"{TARGET} is stale: run {Path(__file__).name}")
    TARGET.parent.mkdir(exist_ok=True)
    TARGET.write_text(text, encoding="utf-8")
