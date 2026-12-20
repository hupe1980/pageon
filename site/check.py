"""Check the production HTML that GitHub Pages will serve after zola build."""

import json
import tomllib
import xml.etree.ElementTree as ET
from html.parser import HTMLParser
from pathlib import Path

SITE = Path(__file__).resolve().parent
PUBLIC = SITE / "public"
BASE = tomllib.loads((SITE / "config.toml").read_text())["base_url"].rstrip("/") + "/"


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON-LD key {key}")
        result[key] = value
    return result


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.fields = {}
        self.capture = None
        self.headings = 0

    def add(self, name, value):
        if not value or name in self.fields:
            raise ValueError(f"empty or duplicate {name}")
        self.fields[name] = value

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "h1":
            self.headings += 1
        elif tag == "link" and attrs.get("rel") == "canonical":
            self.add("canonical", attrs.get("href"))
        elif tag == "meta":
            key = attrs.get("property", attrs.get("name", ""))
            if key in ("description", "robots") or key.startswith(("og:", "twitter:")):
                self.add(key, attrs.get("content"))
        elif tag == "title" or (tag == "script" and attrs.get("type") == "application/ld+json"):
            self.capture = tag
            self.buffer = []

    def handle_data(self, data):
        if self.capture:
            self.buffer.append(data)

    def handle_endtag(self, tag):
        if tag == self.capture:
            self.add(tag, "".join(self.buffer).strip())
            self.capture = None


def check():
    urls = set()
    seen = {"title": set(), "description": set()}
    for path in sorted(PUBLIC.rglob("index.html")):
        url = BASE + path.relative_to(PUBLIC).as_posix().removesuffix("index.html")
        urls.add(url)
        page = Page()
        try:
            page.feed(path.read_text())
            page.close()
            fields = page.fields
            if page.headings != 1 or "noindex" in fields["robots"].lower():
                raise ValueError("expected one H1 and an indexable page")
            if fields["canonical"] != url or fields["og:url"] != url:
                raise ValueError(f"expected canonical and social URL {url}")
            for key, values in seen.items():
                value = fields[key]
                if value in values or any(fields[prefix + key] != value for prefix in ("og:", "twitter:")):
                    raise ValueError(f"duplicate or inconsistent {key}")
                values.add(value)
            schema = json.loads(fields["script"], object_pairs_hook=unique)
            for item in schema.get("@graph", [schema]):
                if item.get("url", url) != url or (
                    "description" in item and item["description"] != fields["description"]
                ):
                    raise ValueError("structured data disagrees with page metadata")
        except (ValueError, KeyError) as error:
            raise SystemExit(f"{path}: {error}") from error

    sitemap = {node.text for node in ET.parse(PUBLIC / "sitemap.xml").iterfind(".//{*}loc")}
    if BASE not in urls or urls != sitemap:
        raise SystemExit(f"check site root and sitemap entries: {sorted(urls ^ sitemap)}")
    print(f"Checked metadata and sitemap for {len(urls)} pages")


if __name__ == "__main__":
    check()
