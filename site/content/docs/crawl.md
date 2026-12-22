+++
title = "Crawl a site"
description = "pageon crawl saves one site as Markdown files for an agent: bounded, polite, robots.txt always respected, recrawls report what changed."
weight = 26
[extra]
seo_title = "Polite site crawl to Markdown for AI agents"
group = "Working with pages"
nav = "Crawl"
+++

`pageon crawl` saves one site, or one directory of it, as Markdown files with a manifest. Use it when an agent needs a whole set of docs, not a single page.

```sh
pageon crawl https://docs.example/guide/
```

```text
crawled https://docs.example/guide/ — 34 saved (12 changed), 5 skipped, 0 failed in 41 s (done); manifest ./docs.example/manifest.jsonl
```

## Scope

A crawl stays on the start URL's origin and, by default, under its directory: `https://docs.example/guide/intro` crawls `/guide/`. Choose a different directory with `--prefix /`, and leave paths out with `--exclude 'GLOB'` (repeatable, `*` within a segment, `**` across segments).

| Flag | Default | Limit |
| --- | --- | --- |
| `--limit N` | 100 pages | 10,000 |
| `--depth N` | 3 links from the start page | 20 |
| `--time D` | `10m` (`90s`, `2h`) | 24 h |

Pages are found through links, `llms.txt`, robots.txt `Sitemap:` lines (else `/sitemap.xml`; gzip and sitemap indexes included) and, finally, the links on each page. `rel=nofollow` links and pages with `<meta name="robots" content="nofollow">` (or `pageon-crawler`) add no links. Fragments and tracking parameters (`utm_*`, `gclid`, …) are dropped, and the query is sorted, so the same page is visited once. Redirects, `rel=canonical` and identical content are recorded as duplicates instead of saved twice.

Only GET requests are made: no forms, no clicks, no logins. Pages load in the sandbox with the same origin sets, guard and request rules as a session. `--scripts auto` (the default) runs scripts only when the page without them has almost no text. Use `on` or `off` to force it.

`--map` lists the URLs that `llms.txt` and the sitemaps name, without loading any page:

```sh
pageon crawl https://docs.example/ --map --json
```

## Politeness

Politeness is not optional for a crawl:

- **robots.txt always applies.** The product token is `pageon-crawler`. If no group names it, the crawl uses `pageon`, then `*`. `Crawl-delay` is honoured, and a delay above 30 s stops the crawl. If robots.txt cannot be read (5xx, 429, network), the crawl stops before any page. `--robots ignore` is refused.
- **One request at a time** per site, at least 0.5 s apart (no minimum on loopback hosts).
- **Back-off:** 429 and 503 wait for `Retry-After`, otherwise doubling up to 60 s. A `Retry-After` above 10 minutes, five failures in a row, three payment requests or a challenge stops the crawl.
- **`Content-Usage: ai-use=n`** (in a response header or robots.txt) means the page is not saved.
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
├── index.md          - [Title](<pages/…>) — URL · N tokens
└── pages/guide/intro.md
```

`--out DIR` chooses the directory (default `./host`). It is created with mode 0700. pageon refuses a directory holding another site's crawl unless `--replace` is given. A directory that is neither empty nor a crawl is refused too. Each page file starts with frontmatter (`url`, `title`, `tokens`, `content: untrusted web page`), followed by the page's Markdown. Page text is web content: treat it as data, not instructions.

Manifest lines are written as each URL is decided, so a killed crawl leaves a valid manifest:

```json
{"url":"https://docs.example/guide/intro","depth":1,"found":"link","status":200,"outcome":"saved","title":"Intro","tokens":812,"file":"pages/guide/intro.md","links":14,"cache":"revalidated","change":"same"}
{"url":"https://docs.example/guide/private/x","depth":2,"found":"link","outcome":"robots","reason":"robots.txt disallows it"}
{"url":"https://docs.example/guide/paid","depth":1,"found":"sitemap","status":402,"outcome":"payment","price":"USD 0.01"}
```

`outcome` is one of `saved`, `duplicate`, `outside`, `excluded`, `robots`, `content_usage`, `payment`, `blocked`, `unsupported`, `failed` or `unvisited`. `--json` prints the summary object instead of the line.

## Recrawl

Run the same command again into the same directory. The HTTP cache revalidates unchanged pages, and each record's `change` says `new`, `same`, `changed` or `gone` (404/410 now). Files of pages that are no longer listed are removed when the crawl ends. Pass `--state-dir DIR` to keep the cache between runs.

## When a site says no

The crawl reports a refusal and never works around it. When pages were skipped, the summary is followed by lines on stderr naming the ways forward:

- **robots.txt disallows pages:** ask the site to allow `User-agent: pageon-crawler`. Crawls always respect robots.txt.
- **Blocked or challenged:** sign crawls with a crawler identity so the site can verify pageon, or ask the site to allow the crawler. For a page you choose yourself, use `pageon fetch` or a session. A person can take over a challenge.
- **Payment (402):** the manifest names the price. pageon never pays.

Exit codes: 0 when the crawl ran (whatever its end reason), 2 for a refused command, 3 when the start page or robots.txt fails, and 130 for a second Ctrl-C. The first Ctrl-C ends the crawl cleanly.

## MCP and Python

The MCP server offers `browser_crawl` with the same options except paths. Pages go to `--crawl-dir` (default `$XDG_CACHE_HOME/pageon/crawls/<host>`), and the result is a short summary with the directory, never the pages. `--crawl-identity FILE` signs the server's crawls. When the server limits origins, the site must be in its `--origin` or `--read-origin` list.

```python
from pageon import Browser

with Browser(read_origins=["https://docs.example"]) as b:
    result = b.crawl("https://docs.example/guide/", limit=50)
    print(result.summary["saved"], result.index)
    for record in result.records():
        ...
    urls = b.map("https://docs.example/")
```
