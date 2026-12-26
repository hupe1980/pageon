"""Writes the docs as Markdown into public/ after zola build: one file beside each page, and all in llms-full.txt."""

import re
import tomllib
from pathlib import Path

SITE = Path(__file__).resolve().parent
PUBLIC = SITE / "public"
CONFIG = tomllib.loads((SITE / "config.toml").read_text())
BASE = CONFIG["base_url"].rstrip("/")


def link(match):
    page = "" if match[1] == "_index" else match[1] + "/"
    return f"({BASE}/docs/{page}{match[2] or ''})"


def main():
    pages = []
    for path in (SITE / "content/docs").glob("*.md"):
        _, meta, text = path.read_text().split("+++", 2)
        meta = tomllib.loads(meta)
        if path.stem == "_index":
            continue
        text = re.sub(r"\(@/docs/([\w-]+)\.md(#[\w-]+)?\)", link, text.strip())
        if "@/" in text:
            raise SystemExit(f"{path}: a link that Markdown readers cannot follow")
        text = f"# {meta['title']}\n\n> {meta['description']}\n\n{text}\n"
        (PUBLIC / "docs" / path.stem / "index.md").write_text(text)
        group = CONFIG["extra"]["doc_groups"].index(meta["extra"]["group"])
        source = f"Source: {BASE}/docs/{path.stem}/\n\n"
        pages.append((group, meta["weight"], text.replace("\n\n", f"\n\n{source}", 1)))
    (PUBLIC / "llms-full.txt").write_text("\n".join(text for *_, text in sorted(pages)))
    print(f"Wrote {len(pages)} pages as Markdown")


if __name__ == "__main__":
    main()
