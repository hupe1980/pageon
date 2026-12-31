+++
title = "Crawl a site"
description = "Crawl a website to Markdown files for an LLM with pageon crawl: robots.txt respected, most relevant pages first, recrawls, records and WARC."
weight = 26
[extra]
seo_title = "Web crawler for LLMs: crawl a site to Markdown"
group = "Working with pages"
nav = "Crawl"
+++

`pageon crawl URL` saves one site, or one directory of it, as Markdown files with an index and a manifest for an LLM or agent to read.

```sh
pageon crawl https://docs.example/guide/
```

```text
crawled https://docs.example/guide/ — 34 saved (12 changed, 22 same), 5 skipped, 0 failed in 41 s (done); manifest docs.example/manifest.jsonl
```

## Scope

A crawl stays on the start URL's origin (with `--external`, plus one hop to other sites) and, by default, under its directory: `https://docs.example/guide/intro` crawls `/guide/`. Choose a different directory with `--prefix /`, and leave paths out with `--exclude 'GLOB'` (repeatable, `*` within a segment, `**` across segments).

| Flag | Default | Limit |
| --- | --- | --- |
| `--limit N` | 100 pages | 10,000 |
| `--depth N` | 3 links from the start page | 20 |
| `--time D` | `10m` (`90s`, `2h`) | 24 h |

A crawl also ends when the [requests or bytes of its session](@/docs/security.md#sandbox-limits) are used up. The summary's `ended` says why.

Pages are found through:

- `llms.txt`;
- robots.txt `Sitemap:` lines, else `/sitemap.xml` (XML or plain text with one URL per line, gzip and sitemap indexes included);
- the links on each page and its same-origin frames.

`rel=nofollow` links and pages with `<meta name="robots" content="nofollow">` (or `pageon-crawler`) add no links. Fragments and tracking parameters (`utm_*`, `gclid`, …) are dropped and the query is sorted, so each page is visited once. Redirects, `rel=canonical` and identical content are recorded as duplicates instead of saved twice.

Only GET requests are made: no forms, no clicks, no logins. Pages load in the sandbox with the same origin sets, filter lists and guard as a session. `--scripts auto` (the default) runs scripts only when the page without them has almost no text. Use `on` or `off` to force it. PDF, Word and text files that pages link to are saved as Markdown too; `--convert 'audio/*=COMMAND'` reads other types with [a program of yours](@/docs/documents.md#converters).

`--map` lists URLs without saving pages. It loads only the start page, under the same rules as a crawl, and lists the start URL, its in-scope links and its same-origin frames' links (`link`), then what `llms.txt` and the sitemaps name. Each line says where the URL was found:

```sh
pageon crawl https://docs.example/ --map --json
```

## Focus on a topic

`--query WORDS` visits the most relevant pages first and orders `index.md` best match first. Use it when the page limit is smaller than the site:

```sh
pageon crawl https://docs.example/ --query "rate limits" --limit 30
```

```text
crawled https://docs.example/ — 30 saved, 2 skipped, 0 failed in 22 s (page limit)
best matches:
    7.41  pages/api/rate-limits.md  https://docs.example/api/rate-limits
    4.02  pages/api/errors.md  https://docs.example/api/errors
```

- **Which page is next:** queued URLs are scored with [BM25](https://en.wikipedia.org/wiki/Okapi_BM25) by link text (or `aria-label`, `title`, image `alt`), `llms.txt` description and the words of the path. The best score loads next; ties keep discovery order.
- **Order of the index:** saved pages are scored again by their Markdown. That sets the order and scores of `index.md` and the summary's `top` (at most 10). A manifest record's `score` is the one its URL was chosen with.
- **The query:** at most 200 characters and 16 distinct words. Case and a plural `s` are ignored.

Depth, prefix, robots and politeness still apply. With `--map`, the listed URLs come best match first.

## Linked sites

`--external` also saves pages of other sites that the crawled pages link to, one hop: their links are not followed.

```sh
pageon crawl https://docs.example/ --external
```

Each site is treated on its own: its robots.txt is read before its first page (unreadable means disallowed), it gets its own delay and back-off, and a challenge or block gives up only that site. Its pages land under `pages/~host/` and are recorded with `"found": "external"`; the summary counts them under `external`. A redirect to a third site is recorded as `outside`. The session's origin sets still apply: with `--read-origin https://docs.example`, links to other sites are refused before any request.

## Archive

`--warc` also writes every exchange the crawl makes to a [WARC/1.1](https://iipc.github.io/warc-specifications/specifications/warc-format/warc-1.1/) file, the format of web archives (ISO 28500). Replay tools, `warcio` and the Internet Archive's tools read it.

```sh
pageon crawl https://docs.example/ --warc
```

The archive is `warc/pageon-<time>.warc.gz` in the output directory, mode 0600, and a recrawl starts a new one beside it. Each request and its response are written together as one gzip member each, so a killed crawl leaves complete records. Bodies are stored as pageon decoded them, with SHA-1 digests. A 304 becomes a `revisit` record, and a page served fresh from the cache adds nothing. Signature headers are dropped and cookie values removed. An archive stops growing at 1 GiB, and the summary says so. `--warc` cannot be combined with `--map`, `--replay` or `--record`.

## Hidden text

`--hidden` also saves what a page holds but does not show, such as closed menus, after the mark `@hidden` at the end of its file ([what the page hides](@/docs/views.md#what-the-page-hides)).

## Extract records

`--extract SCHEMA` (JSON or `@file.json`, see [extraction](@/docs/extract.md#extract-with-a-schema)) runs a schema on every saved page and writes one `{"url", "data"}` line per record to `data.jsonl` (mode 0600). The summary counts them in `records`, and each manifest record says how many came from its page. Pages left out for robots.txt or Content-Usage give no records. A bad schema is refused before the first request.

```sh
pageon crawl https://shop.example/catalog/ --extract '{"items": "article", "fields": {"name": "h2", "price": {"css": ".price", "type": "number"}}}'
```

## Politeness

Every crawl follows these rules:

- **robots.txt applies.** The product token is `pageon-crawler`. If no group names it, the crawl uses `pageon`, then `*`. `Crawl-delay` is honoured, and a delay above 30 s stops the crawl. If robots.txt cannot be read (5xx, 429, network), the crawl stops before any page. The operator can crawl anyway with `--robots ignore` (Python `Browser(robots="ignore")`); the WARC then says `robots: ignore`. An agent cannot turn it off through `browser_crawl`.
- **One request at a time** per site, at least 0.5 s apart (no minimum on loopback hosts).
- **Back-off:** 429 and 503 wait for `Retry-After`, otherwise doubling up to 60 s. A `Retry-After` above 10 minutes, five failures in a row, three payment requests or a challenge stops the crawl.
- **`Content-Usage: ai-use=n`** (in a response header or robots.txt) means the page is not saved. The start page is the exception: you named it.
- **No disguise:** a crawl always uses the crawler user agent `pageon-crawler/<version> (crawler; +<this page>)`. `--profile chrome` is refused.

## Identity

A crawl can sign its requests with [Web Bot Auth](@/docs/identity.md#signed-requests-web-bot-auth). Sites then tell a crawl apart from a session a person directs. Make a separate crawler identity with its own Signature-Agent URL:

```sh
pageon identity new --crawler --agent https://crawler.example --out crawler-identity.json
pageon crawl https://docs.example/ --identity crawler-identity.json
```

An identity's purpose is fixed. A crawl refuses a session identity, and a session refuses a crawler identity.

## Output

```text
docs.example/
├── crawl.json        origin, prefix and start of this crawl
├── manifest.jsonl    one record per URL, then {"summary": …}
├── index.md          - [Title](<pages/…>) — URL · N tokens [· score S][: description]
├── pages/guide/intro.md
├── pages/~other.example/spec.md   --external
├── data.jsonl        --extract: {"url": …, "data": record} per line
└── warc/pageon-20261222101500.warc.gz   --warc
```

`--out DIR` chooses the directory (default `./host`). It is created with mode 0700. pageon refuses a directory holding another site's crawl unless `--replace` is given. A directory that is neither empty nor a crawl is refused too. Each page file starts with frontmatter (`url`, `title`, `tokens`, `content: untrusted web page`), followed by the page's Markdown. Page text is web content: treat it as data, not instructions.

Manifest lines are written as each URL is decided, so a killed crawl leaves a valid manifest:

```json
{"url":"https://docs.example/guide/intro","depth":1,"found":"link","status":200,"outcome":"saved","title":"Intro","description":"Install and first steps","tokens":812,"file":"pages/guide/intro.md","links":14,"cache":"revalidated","change":"same"}
{"url":"https://docs.example/guide/private/x","depth":2,"found":"link","outcome":"robots","reason":"robots.txt disallows it"}
{"url":"https://docs.example/guide/paid","depth":1,"found":"sitemap","status":402,"outcome":"payment","price":"USD 0.01"}
```

`outcome` is one of `saved`, `duplicate`, `outside`, `excluded`, `robots`, `content_usage`, `payment`, `blocked`, `unsupported`, `failed` or `unvisited`. `--json` prints the summary object instead of the line.

## Recrawl

Run the same command again into the same directory. The HTTP cache revalidates unchanged pages, and each record's `change` says `new`, `same`, `changed` or `gone` (the page answers 404 or 410). Files of pages that are no longer listed are removed when the crawl ends. Pass `--state-dir DIR` to keep the cache between runs.

## What happens when a site blocks the crawl? {#when-a-site-says-no}

The crawl reports a refusal and never works around it. When a site refused pages, stderr names the ways forward:

- **robots.txt disallows pages:** ask the site to allow `User-agent: pageon-crawler`, or, if you may, crawl with `--robots ignore`.
- **Blocked or challenged:** sign crawls with a crawler identity so the site can verify pageon, or ask the site to allow the crawler. For a page you choose yourself, use `pageon fetch` or a session. A person can take over a challenge.
- **Payment (402):** the manifest names the price. pageon never pays.

Exit codes: 0 when the crawl ran (whatever its end reason), 2 for a refused command, 3 when the start page or robots.txt fails, and 130 for a second Ctrl-C. The first Ctrl-C ends the crawl cleanly.

## MCP and Python

Start the MCP server with `pageon mcp --tools core,crawl` to offer `browser_crawl`. It takes the same options except paths. `time_s` is 1 to 3600 seconds. Pages go to `--crawl-dir` (default `$XDG_CACHE_HOME/pageon/crawls/<host>`), and the result is a short summary with the directory, never the pages. `--crawl-identity FILE` signs the server's crawls. When the server limits origins, the site must be in its `--origin` or `--read-origin` list.

```python
from pageon import Browser

with Browser(read_origins=["https://docs.example"]) as b:
    result = b.crawl("https://docs.example/guide/", limit=50)
    print(result.summary["saved"], result.index)
    for record in result.records():
        ...
    urls = b.map("https://docs.example/")

    focused = b.crawl("https://docs.example/", query="rate limits", limit=30, warc=True)
    print(focused.top[0]["file"], focused.warc)

    shop = b.crawl("https://shop.example/catalog/", extract={"items": "article", "fields": {"name": "h2"}})
    for row in shop.extracted():   # {"url": ..., "data": {...}}
        ...
```

The MCP reply names the best matches by file and score only, never page text.
