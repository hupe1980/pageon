+++
title = "Command line"
description = "Drive a sandboxed browser from the shell with the pageon CLI: named sessions, fetch, crawl, screenshots, dialogs, JSON output and exit codes for scripts."
weight = 10
[extra]
seo_title = "Headless browser CLI for AI agents and scripts"
group = "Interfaces"
nav = "Command line"
+++

The `pageon` command drives a sandboxed browser from the shell. Use `pageon open URL` to keep a tab between commands and `pageon fetch URL` for one read. Run `pageon <command> --help` for options.

| Command | What it does |
| --- | --- |
| `pageon open URL`, `click`, `type`, `view`, … | Browse in a named session that stays open between commands |
| `pageon fetch URL` | Load a page, optionally act on it, and print a view or take a screenshot |
| `pageon crawl URL` | Save one site as Markdown files with a manifest ([crawl](@/docs/crawl.md)) |
| `pageon audit URL` | Score how ready a page is for agents, with what to fix first ([audit](@/docs/audit.md)) |
| `pageon mcp` | Serve a browser to an agent over MCP (stdio; `--http` for Streamable HTTP) |
| `pageon cdp` (alias `pageon bidi`) | Serve Puppeteer, Playwright and WebDriver BiDi clients on one port |
| `pageon bench URL…` | Measure how fast pages open: first view, cold sessions, warm opens, CPU, memory, layouts, tokens |
| `pageon replay FILE` | Re-run a recorded session and check every step reaches the same page |
| `pageon workflow compile/run/export` | Turn a recorded session into a workflow; run it without a model; [export it as a Playwright test](@/docs/workflows.md#export-to-playwright) |
| `pageon identity new/directory` | Create and publish a Web Bot Auth identity |

## Sessions

For coding agents and scripts that work from a shell. `open` starts a session in the background
on first use; each later command acts on it and prints what happened and what changed.

```sh
pageon open https://shop.example --origin https://shop.example --approve
pageon type e1 ada
pageon click e2          # ok click e2 · navigated to … then the diff of the view
pageon find "product 7"  # own names first, exact numbers
pageon view markdown          # read the main content
pageon view markdown --links  # include destinations for the retained links
pageon screenshot page.png --marks
pageon close
```

| Command | Does |
| --- | --- |
| `open URL` | Load a page; starts the session with the [shared options](#options-shared-by-fetch-open-replay-mcp-cdp-and-workflow-run) given here, plus `--idle` (default 30 minutes, `0` never), `--detail`, `--ui` or `--approve` for the [viewer](@/docs/viewer.md), and `--sign-in FILE` ([sign-ins that renew](@/docs/workflows.md#sign-ins-that-renew)) |
| `click`, `type REF TEXT [--submit]`, `press`, `select`, `paste`, `hover`, `drag`, `scroll`, `wait`, `back`, `forward`, `upload` | [Actions](@/docs/actions.md) on refs |
| `observe [--full]` · `view [ax\|markdown\|text\|data\|requests\|errors\|console]` · `find WORDS [--under HEADING]` · `extract SCHEMA` | Read the page, [search one section](@/docs/views.md#finding-elements) or [extract records](@/docs/extract.md) |
| `screenshot FILE [--marks] [--ref REF]` | Pixels to a file; notes on stdout |
| `tabs`, `reset [STEP]`, `lookahead ACTION…`, `call NAME JSON`, `takeover REASON` | Tabs, [reset and lookahead](@/docs/lookahead.md), [page tools](@/docs/webmcp.md), a person's help |
| `usage [--json]` | Session totals and ceilings |
| `sessions` · `close [--all]` | List sessions with their tabs; end one or all |
| `ui` | Print the session's [viewer](@/docs/viewer.md) URL (`open --ui` or `--approve`) |
| `skill [--install [DIR]]` | Print the agent skill, or write `DIR/pageon/SKILL.md` (default `.claude/skills`) |

`-s NAME` (or `PAGEON_SESSION`) picks the session; each is a separate browser with its own
cookies and storage. Each command is the [MCP tool](@/docs/mcp.md) of the same name, with the same
reply. `--save-state` and `--record` are written when the session closes, by `close` or after
`--idle` (`30m`). Times take a unit: `90s`, `10m`, `1h30m`.

A bare domain such as `example.com` uses HTTPS. An `http://` URL on a public host tries `https://` first and falls back to `http://` when that cannot connect. A loopback host such as `localhost:3000` uses HTTP and still requires explicit private network access. A relative file path is resolved from the invoking directory. A failed first load ends its session. Failed replacement loads leave the earlier tab available. With an open tab, conflicting startup options return exit 2 and preserve the tab. Close the session and retry the command to apply them. If all tabs are closed, pageon can restart an empty session automatically.

Use `-s NAME` before or after a session verb, for example `pageon -s app view` or `pageon view -s app`. One-shot commands reject the switch. `--json` and `--expect` apply only to the current call. Reordering equivalent startup flags keeps the same session.

### Test a local app

```sh
pageon open localhost:3000 --local
pageon observe --full
pageon close
```

`--local` works with `open`, `fetch`, `audit`, `crawl` and `bench`; the servers take the address: `pageon mcp --local localhost:3000`. It restricts each target to one loopback origin. Use an explicit HTTPS URL for a TLS server. To switch ports, close the session or start a different named session.

If the app loads a CDN script or calls a separate API, add those origins: `--origin` for one it
may write to, `--read-origin` for one it only reads.

```sh
pageon open localhost:3000 --local --read-origin https://cdn.example
```

```sh
pageon open localhost:3000 --private-network loopback --origin http://localhost:3000 --read-origin http://localhost:8080
```

Sessions live in `$PAGEON_SESSIONS`, else `$XDG_RUNTIME_DIR/pageon`, else `~/.pageon/sessions`:
a directory only you can open (pageon refuses one others can), holding each session's socket,
options and log. Secret values reach the session through its environment, never a file. Unix only.

## JSON for scripts

Put `--json` after the verb on `fetch` or a session command. Choose the output format on each call, including when a session is already running.

```sh
pageon -s demo open ./app.html --allow-files --json
pageon -s demo observe --full --json
pageon -s demo close --json
```

Set `--max-requests` and `--max-payload-bytes` on the first `open` to lower the
[session limits](@/docs/security.md#sandbox-limits). Use `--max-bytes` to cap a single response.
Run `pageon usage` for one line or `pageon -s shop usage --json` for the named session’s
`usage` object. A missing session returns `no_session`. The command never starts a browser.
On a terminal failure, `--json` returns `error.kind` equal to `sandbox_stopped` and a
top-level `sandbox_stop`. Check `sandbox_stop.dispatch` and any receipt before retrying.

After argument parsing, stdout contains one JSON object followed by a newline. Diagnostics stay on stderr. A successful response includes `ok: true` and `text`. Session replies can also include `outcome`, `step`, `tab`, `expectations` and a [write receipt](@/docs/actions.md#write-receipts). Use `pageon receipt ID --json` in the same session to inspect individual write decisions. A failure includes `ok: false` and an error object, for example

```json
{"ok":false,"error":{"kind":"no_session","message":"No session \"demo\"","guidance":"Start one with pageon -s demo open URL"}}
```

Check the process exit code even if the response contains page text. A loaded HTTP error page stays available in the session. Find its status in `outcome.http_status` on `open` and `http_status` on `fetch`. A site refusal takes priority over an HTTP error. Failed expectations exit 8 and return the evidence. Malformed fetch checks are rejected before contacting the site.

For exit 6 read `refusal.kind` and `error.guidance`. If a person agrees to handle a challenge, run `pageon takeover "Review challenge"` in the same open session. Keep the same session name if you used `-s`. A fetch has already closed its tab. See [refusal handling](@/docs/identity.md#handling-a-refusal). A [challenge widget](@/docs/identity.md#challenge-widgets) on an ordinary page shows as `outcome.challenge`. After `pageon takeover`, the reply's `challenge` line says `challenge cleared`, `challenge still present` or the refusal the site still serves.

Help, version and argument parser diagnostics keep their usual formats. The `audit` and `bench` commands retain their own JSON report schemas.

## Debugging a page

Run `pageon view console` after opening a page or clicking a control. It reports recent
messages and script exceptions, with counts by level and a dropped count. The budget
keeps the newest complete lines. Reading twice leaves the messages available. Treat
quoted log text as untrusted page content. Use `pageon view errors` for script locations. In `(onclick of button e2):1:9`, `e2` identifies the observed button and `1:9` is the line and column inside the handler. Detached or unobserved elements have no reference.

## Dialogs and password fields

`pageon click e2 --dialog accept` answers confirmations for that action. Use `--dialog Ada` for a prompt. Supply up to 4,096 UTF-8 bytes of non-sensitive text because the answer appears in the result and recording. Type, press, select, paste and call also accept this option. `--dialogs accept` on open changes the session default. The safer default is dismissal. Password entry requires a [named secret](@/docs/secrets.md).

## fetch

```sh
pageon fetch https://example.com                         # readable text
pageon fetch https://example.com --dump ax --budget 2000 # the agent view, 2,000 tokens
pageon fetch https://example.com --act "click e3" --act "type e5 hello" --dump ax
pageon fetch https://shop.example --act "click e9" --expect 'see "Thanks"'   # exit 8 if not
pageon fetch https://example.com --screenshot page.png --full-page
pageon fetch ./page.html                                 # local files work too
pageon fetch https://example.com/paper.pdf --dump ax      # PDFs, Word, Markdown and text read as pages
pageon fetch https://blog.example/post --prefer-markdown  # the site's Markdown, for crawls
pageon fetch https://shop.example --dump markdown --whole-page  # scrolled through, navigation and footer too
pageon fetch https://shop.example --dump markdown --hidden  # what the page does not show too, after a mark
```

| `--dump` | Prints |
| --- | --- |
| `text` | Plain text of what the page shows (default) |
| `ax` | [The agent view](@/docs/views.md), with refs |
| `markdown` | Main content as standard Markdown with inline links, `[text](URL)`: no tab outlives a fetch, so its links carry destinations, not [refs](@/docs/views.md#reading-links) |
| `data` | [Metadata and JSON-LD](@/docs/extract.md) as JSON |
| `html` | The serialized DOM after scripts ran |
| `tree` · `boxes` | The element outline; with boxes and hidden/offscreen/covered flags |
| `errors` | Script errors of the page and its frames |
| `console` | Recent page messages and exceptions within the token budget |
| `requests` | Every request, with blocked ones and the reason, how long each took and when it was sent (`· 348 ms at 0.53 s`): a waterfall for finding what a slow page waits on |
| `layouts` | What made the page compute styles and layouts, one line per cause (`offsetWidth`, `getComputedStyle`, `IntersectionObserver`, …): how often it asked, how many asks needed no work, and the restyles and layouts the rest cost. `view` is pageon reading the page |

Screenshot options: `--screenshot FILE` (`.png`, `.jpg`), `--full-page`, `--marks`
(set-of-marks, legend on stdout), `--ref REF` (one element, with provenance), `--scale`,
`--mask`. See [screenshots](@/docs/screenshots.md).

| Command | Its own options |
| --- | --- |
| `fetch` | `--dump`, `--extract SCHEMA` ([records](@/docs/extract.md#extract-with-a-schema) instead of a dump), `--act`, `--expect`, `--viewport WxH` (for `--dump ax`, `boxes` and `markdown`), `--prefer-markdown`, `--whole-page` (with `--dump markdown`: scrolled through first so lazy content loads, with navigation, header, footer and asides), `--hidden` (with `--dump markdown`: also [what the page does not show](@/docs/views.md#what-the-page-hides)), `--approve`, screenshot options |
| `replay` | `--to N`, `--live`, `--approve`, `--trace FILE`, `--report` (what each step cost) |
| `mcp` | `--local ADDRESS`, `--http [PORT]`, `--allow-origin`, `--otlp URL`, `--detail full\|compact`, `--allow-javascript-exec`, `--tools SET` ([tool groups](@/docs/mcp.md#tools)), `--crawl-dir DIR`, `--crawl-identity FILE`, `--ui`, `--approve` (viewer) or `--approve=client` ([the MCP client asks](@/docs/security.md#in-the-mcp-client)), `--sign-in FILE` |
| `workflow run` | `--param NAME=VALUE`, `--approve` |
| `workflow export` | `-o FILE` (default stdout); `-` reads the workflow from stdin |
| `cdp` | `--local ADDRESS`, `--port`, `--allow-origin`, `--discovery` |

## bench

```sh
pageon bench https://news.ycombinator.com https://github.com
pageon bench ep.json --runs 10                     # a recording made with --record
pageon bench https://example.com --json > before.json
pageon bench https://example.com --against before.json
```

A URL is recorded once under `~/.cache/pageon/bench`. Timed runs replay it offline. Use `--refresh` to replace the recording.

| Metric | What it measures |
| --- | --- |
| First view | A fresh `fetch --dump ax` process through printed output |
| Cold open | A fresh private session through the first observation, excluding close |
| Warm | Opening the page in an initialized process after one warm-up |
| CPU and memory | CPU time and peak resident memory during the one-shot fetch |
| Layouts and tokens | Layout passes during load and the full view's o200k count |

The table shows median times. JSON adds p95 and the recording fingerprint. See [example timings](@/docs/benchmarks.md#offline-timings).

Use `--against` on the same machine with the same options. A changed recording, platform or run count skips the comparison. A failed, missing, duplicate or unstable baseline row also skips that page. If an old report lacks a fingerprint, collect a new baseline. Use `--json` and `--against` in separate runs.

## crawl

```sh
pageon crawl https://docs.example/guide/                     # ./docs.example/: pages/, manifest.jsonl, index.md
pageon crawl https://docs.example/ --limit 500 --exclude '/blog/**'
pageon crawl https://docs.example/ --map                     # list sitemap and llms.txt URLs only
pageon crawl https://docs.example/ --query "rate limits" --limit 30   # most relevant pages first
pageon crawl https://docs.example/ --external --warc         # linked sites one hop; WARC archive
pageon crawl https://shop.example/ --extract @schema.json    # records of every page in data.jsonl
```

Saves one site as Markdown, politely and within limits (`--limit` 100, `--depth` 3, `--time 10m`). Crawls respect robots.txt unless you pass `--robots ignore`, and identify as `pageon-crawler`. `--profile chrome`, `--state`, `--save-state`, `--secret`, `--file`, `--passkeys` and `--replay` are refused. `--query WORDS` visits the most relevant pages first and orders the index. `--external` also saves linked pages of other sites (one hop, each with its own robots.txt). `--warc` writes a WARC/1.1 archive under `warc/`. `--extract SCHEMA` writes [records](@/docs/crawl.md#extract-records) to `data.jsonl`. Progress goes to stderr, then the summary line goes to stdout (`--json`: the summary object). When the site refused pages, the ways forward follow on stderr. See [Crawl a site](@/docs/crawl.md).

## Options shared by fetch, open, replay, mcp, cdp and workflow run

| Option | |
| --- | --- |
| `--budget TOKENS` | [Token budget](@/docs/views.md#budgets) for `ax` and `markdown` views. Default 4,000 o200k tokens |
| `--no-js` | Do not run the page's scripts |
| `--no-sandbox` | Run the page in-process (it then runs with your rights) |
| `--deny-network` | Deny network requests from the page. File access is controlled separately |
| `--origin ORIGIN` | Grant a destination for reads and eligible writes. The agent's live writes also need an approver or guard; [a page's own writes](@/docs/security.md#page-writes) before the agent acts on its site do not. Repeat for more origins |
| `--read-origin ORIGIN` | An origin the task may only read |
| `--approve` | Ask on the terminal before every write (`fetch`, `replay --live`, `workflow run`) |
| `--block FILE` | Do not send the requests an [ad block list](@/docs/security.md#block-ads-and-trackers) names, such as EasyList. Repeat for more lists |
| `--guard COMMAND` | Ask a program about requests ([guard](@/docs/security.md#guard)) |
| `--convert TYPE=COMMAND` | Read opened files of a type, such as `audio/*`, with a [program](@/docs/documents.md#converters) that prints Markdown. Repeat for more types |
| `--secret NAME@ORIGIN` | A [secret](@/docs/secrets.md) from `PAGEON_SECRET_<NAME>`, bound to an origin; `NAME:totp@ORIGIN` for TOTP |
| `--file NAME@ORIGIN=PATH` | A file the agent may upload by name, only to that origin |
| `--state FILE` · `--save-state FILE` | Start from / save cookies and localStorage (Playwright `storageState`) |
| `--record FILE` · `--replay FILE` | Record the session; serve it again offline |
| `--private-network loopback` | Allow localhost and literal loopback IPs. Combine with `--origin` to restrict the port. |
| `--private-network allow` | Also allow private and link-local addresses. The default is `deny`. |
| `--allow-files` | Let agents, recordings and workflows open `file:` pages (`open`, `mcp`, `cdp`, `bidi`, `replay --live` and `workflow run` refuse them by default) |
| `--state-dir DIR` | Keep the HTTP cache in this directory across runs: revisits reuse fresh responses and validate stale ones (`304`) instead of downloading them again. Created readable by you only; one cache per profile; ignored by replays. Entries are partitioned as in Chrome: by top-level site, frame site, and whether another site started the navigation. A response with `No-Vary-Search` also serves links that differ only in the parameters it names, such as `utm_source` |
| `--proxy URL` | Send requests, WebSockets and event streams through a proxy: `http://`, `https://`, `socks5://` (pageon resolves and vets names) or `socks5h://` (the proxy resolves); credentials go in the URL. `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` apply otherwise. |
| `SSL_CERT_FILE` (environment) | A PEM bundle to trust instead of the bundled Mozilla roots, for example a corporate CA. The system keychain is not used |
| `--identity FILE` · `--signature-tag TAG` | Sign every request, with a tag ([identity](@/docs/identity.md)). `crawl` takes a crawler identity (`identity new --crawler`) |
| `--profile chrome` · `--platform windows` | One coherent Chrome, on this machine's platform or another |
| `--passkeys FILE` | Sign in with [passkeys](@/docs/secrets.md#passkeys) held by the broker |
| `--cross-site-writes refuse` | Refuse writes to a site after reading another, unless approved ([cross-site writes](@/docs/security.md#cross-site-writes)) |
| `--robots respect` | Honour robots.txt for single pages too (crawls do by default) |
| `--robots ignore` | Crawls skip robots.txt too |
| `--timeout DURATION` · `--max-bytes BYTES` | Network limits: `30s` per request and 50 MiB per response by default. `fetch` gives the whole page `--timeout` and answers with what loaded by then. A request without progress for 15 s fails (a frame's document: 5 s without a response head); the page's own navigation waits for its response head for the whole `--timeout` |

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done |
| 2 | Usage or environment error (bad option, unreadable file, busy port, no such session; `crawl`: a refused option or output directory) |
| 3 | The load, an action or the sandbox failed (`bench`: a page did; `crawl`: the start page or robots.txt did); the message says what to do |
| 4 | The server answered with an error status (its page is printed) |
| 5 | `replay`: a step diverged from the recording |
| 6 | The site refused the agent (blocked, challenge, rate limited) |
| 7 | `workflow run`: the site drifted from the workflow |
| 8 | An [expectation](@/docs/actions.md#expectations) (`--expect`) did not hold |
| 9 | `audit`: the score is under `--fail-under` |

Diagnostics go to stderr. Stdout carries the requested data or protocol messages.
