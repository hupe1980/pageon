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
| `pageon workflow compile/run` | Turn a recorded session into a [workflow](@/docs/workflows.md); run it without a model |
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
| `open URL` | Load a page; starts the session with the [shared options](#options-shared-by-fetch-open-replay-mcp-cdp-and-workflow-run) given here, plus `--idle` (default 30 minutes, `0` never), `--detail`, `--downloads DIR` to keep [downloaded files](@/docs/actions.md#files), `--ui` or `--approve` for the [viewer](@/docs/viewer.md), and `--sign-in FILE` ([sign-ins that renew](@/docs/workflows.md#sign-ins-that-renew)) |
| `click REF [right\|double\|ctrl…]`, `type REF TEXT [--submit]`, `press`, `select`, `paste`, `hover`, `drag`, `scroll`, `wait`, `back`, `forward`, `upload` | [Actions](@/docs/actions.md) on refs. `scroll` and `paste` name theirs with `--ref`: `pageon scroll down --pixels 300 --ref e5` |
| `do STEP…` | [Several steps](@/docs/actions.md#several-steps-in-one-call) in one call: `pageon do 'type e3 "Ada"' 'click e5'` |
| `observe [REF] [--full]` · `view [ax\|markdown\|text\|data\|requests\|errors\|console] [--from N] [--links] [--whole-page] [--hidden]` · `find WORDS [--under HEADING] [--limit N]` · `extract SCHEMA` | Read the page, [search one section](@/docs/views.md#finding-elements) or [extract records](@/docs/extract.md) |
| `screenshot FILE [--marks] [--mask] [--full-page] [--ref REF] [--region X0,Y0,X1,Y1] [--scale N]` | Pixels to a file; notes on stdout |
| `save download:N [PATH]` | Write a [downloaded file](@/docs/actions.md#files) to a folder (the current one by default) or a new file |
| `tabs`, `reset [STEP]`, `lookahead ACTION…`, `call NAME JSON`, `takeover REASON` | Tabs, [reset and lookahead](@/docs/lookahead.md), [page tools](@/docs/webmcp.md), a person's help |
| `usage [--json]` | Session totals and ceilings |
| `sessions` · `close [--all]` | List sessions with their tabs; end one or all |
| `ui` | Print the session's [viewer](@/docs/viewer.md) URL (`open --ui` or `--approve`) |
| `skill [--install [DIR]]` | Print the agent skill, or write `DIR/pageon/SKILL.md` (default `.claude/skills`) |

`-s NAME` (or `PAGEON_SESSION`) picks the session; each is a separate browser with its own
cookies and storage. Each command is the [MCP tool](@/docs/mcp.md) of the same name, with the same
reply. `--record` is written when the session closes, by `close` or after `--idle` (`30m`). Times take a unit: `90s`, `10m`, `1h30m`.

- **Addresses.** A bare domain such as `example.com` uses HTTPS. An `http://` URL on a public host tries `https://` first and falls back when that cannot connect. A loopback host such as `localhost:3000` uses HTTP and needs [permission](#test-a-local-app). Relative file paths start at the current directory.
- **Failed loads.** A failed first load ends its session. A later one leaves the open page as it was.
- **Startup options** belong to the session. `open` with different ones exits 2 and keeps the tab: close the session, then retry.
- **`-s NAME`** goes before or after a session command (`pageon -s app view`, `pageon view -s app`). One-shot commands reject it. `--json` and `--expect` apply to one call.

### Test a local app

```sh
pageon open localhost:3000 --local
pageon observe --full
pageon close
```

`--local` works with `open`, `fetch`, `audit`, `crawl` and `bench`; the servers take the address: `pageon mcp --local localhost:3000`. It allows one loopback origin, port included. Give the `https://` URL for a TLS server. For another port, close the session or start a second one with `-s`.

If the app loads a CDN script or calls a separate API, add those origins: `--origin` for one it
may write to, `--read-origin` for one it only reads.

```sh
pageon open localhost:3000 --local --read-origin https://cdn.example
```

For an app and an API on two local ports:

```sh
pageon open localhost:3000 --private-network loopback --origin http://localhost:3000 --read-origin http://localhost:8080
```

Sessions live in `$PAGEON_SESSIONS`, else `$XDG_RUNTIME_DIR/pageon`, else `~/.pageon/sessions`:
a directory only you can open (pageon refuses one others can), holding each session's socket,
options and log. Secret values reach the session through its environment, never a file. Unix only.

## JSON for scripts

Put `--json` after the command, on `fetch` or any session command.

```sh
pageon -s demo open ./app.html --allow-files --json
pageon -s demo observe --full --json
pageon -s demo close --json
```

Stdout holds one JSON object and a newline; diagnostics go to stderr. A successful response includes `ok: true` and `text`. Session replies can also include `outcome`, `step`, `tab`, `expectations` and a [write receipt](@/docs/actions.md#write-receipts). Use `pageon receipt ID --json` in the same session to inspect individual write decisions. A failure has `ok: false` and an error object:

```json
{"ok":false,"error":{"kind":"no_session","message":"No session \"demo\"","guidance":"Start one with pageon -s demo open URL"}}
```

Check the process exit code even if the response contains page text. A loaded HTTP error page stays available in the session. Its status is in `outcome.http_status` on `open` and `http_status` on `fetch`. A site refusal (exit 6) takes priority over an HTTP error (exit 4). Failed expectations exit 8 and return the evidence.

On exit 6, read `refusal.kind` and `error.guidance` ([refusals](@/docs/identity.md#handling-a-refusal)). If a person can clear a challenge, run `pageon takeover "Review challenge"` in the same session; its `challenge` line says what became of it. A `fetch` in a terminal, or with a plugin that [takes handoffs](@/docs/plugins.md), prints or passes on the link itself, waits up to 10 min and goes on with the page. A [challenge widget](@/docs/identity.md#challenge-widgets) on an ordinary page is in `outcome.challenge`.

Help, version and usage errors stay plain text. `audit` and `bench` have JSON reports of their own.

### Session limits

`--max-requests` and `--max-payload-bytes` on the first `open` set the
[session limits](@/docs/security.md#sandbox-limits); `--max-bytes` caps a single response.
`pageon usage` prints what is used, `--json` the `usage` object. It never starts a browser.
When a limit ends the session, `error.kind` is `sandbox_stopped`: check `sandbox_stop.dispatch`
and any receipt before retrying.

## Saved state

`--save-state state.json` keeps the cookies, `localStorage` and IndexedDB of a session, so a later
one is signed in: `pageon -s mail open --state state.json https://mail.example`. Without them every
session starts empty, and sessions do not see each other's.

- **Always current.** The file is replaced as a whole after each action that changed the state. A session that is killed loses nothing.
- **Playwright reads it, and pageon reads Playwright's.** Playwright saves databases with `storageState({ indexedDB: true })`; pageon always does, because many sites, such as those with Firebase, keep the sign-in there.
- **What is left out** is named in a warning: values that JSON has no place for, such as a key a script may not read, and the storage of a frame below another site.
- **Private.** It holds sign-ins. Only you can read it, but it is not encrypted.

### Remember a site

`--remember NAME` does both for you: the session starts with what was kept under that name and keeps it
up to date. A person signs in, or passes a site's check, once.

```sh
pageon fetch https://shop.example --remember shop
pageon mcp --remember work
pageon forget          # lists the names and their sites
pageon forget shop     # deletes one
```

The files are in `$XDG_DATA_HOME/pageon/remembered` (`~/.local/share/pageon/remembered`), readable by you only. One session at a time uses a name. A name keeps the profile it was made with (`agent` or `chrome`), because sites bind a passed check to the browser that passed it.

## Debugging a page

Run `pageon view console` after opening a page or clicking a control. It reports recent
messages and script exceptions, with counts by level and of dropped ones. The budget
keeps the newest lines, and reading does not clear them. Treat log text as untrusted page
content. Use `pageon view errors` for script locations. In `(onclick of button e2):1:9`, `e2` identifies the observed button and `1:9` is the line and column inside the handler. Elements without a ref in the view are not named.

## Dialogs and password fields

Dialogs are dismissed unless you say otherwise. `pageon click e2 --dialog accept` accepts for that action, `--dialog Ada` answers a prompt; `type`, `press`, `select`, `paste` and `call` take it too. `--dialogs accept` on `open` changes the default. The text is recorded, so never put a secret in it. Passwords need a [named secret](@/docs/secrets.md).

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
pageon fetch https://shop.example --dump markdown --whole-page  # also what loads or shows only in view, with navigation and footer
pageon fetch https://shop.example --dump markdown --hidden  # also what the page does not show, after a mark
```

| `--dump` | Prints |
| --- | --- |
| `text` | Plain text of what the page shows (default) |
| `ax` | [The agent view](@/docs/views.md), with refs |
| `markdown` | Main content as standard Markdown with inline links, `[text](URL)`: no tab outlives a fetch, so its links carry destinations, not [refs](@/docs/views.md#reading-links) |
| `data` | [Metadata and structured data](@/docs/extract.md) as JSON |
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
| `fetch` | `--local`, `--json`, `--dump`, `--from N` (the next [part](@/docs/views.md#long-pages) of Markdown or text), `--extract SCHEMA` ([records](@/docs/extract.md#extract-with-a-schema) instead of a dump), `--act`, `--expect`, `--downloads DIR` (keeps what an `--act` [downloads](@/docs/actions.md#files)), `--prefer-markdown`, `--whole-page` (with `--dump markdown`: scrolled through and read in a window 16,384 px high, so what loads or shows only in view is there, with navigation, header, footer and asides), `--hidden` (with `--dump markdown`: also [what the page does not show](@/docs/views.md#what-the-page-hides)), `--approve`, screenshot options |
| `replay` | `--to N` (stop there and print the page, as `--dump` says), `--live`, `--approve`, `--trace FILE`, `--report` (what each step cost) |
| `mcp` | `--local ADDRESS`, `--http [PORT]`, `--allow-origin`, `--otlp URL`, `--detail full\|compact`, `--allow-javascript-exec`, `--downloads DIR`, `--tools SET` ([tool groups](@/docs/mcp.md#tools)), `--crawl-dir DIR`, `--crawl-identity FILE`, `--ui`, `--approve` (viewer) or `--approve=client` ([the MCP client asks](@/docs/security.md#in-the-mcp-client)), `--sign-in FILE` |
| `workflow run` | `--param NAME=VALUE`, `--downloads DIR`, `--approve` |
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

Use `--against` on the same machine with the same options. A page is skipped when its recording, the platform or the run count differs, or when its baseline row is missing, failed or unstable. Use `--json` and `--against` in separate runs.

## crawl

```sh
pageon crawl https://docs.example/guide/                     # ./docs.example/: pages/, manifest.jsonl, index.md
pageon crawl https://docs.example/ --limit 500 --exclude '/blog/**'
pageon crawl https://docs.example/ --map                     # list sitemap and llms.txt URLs only
pageon crawl https://docs.example/ --query "rate limits" --limit 30   # most relevant pages first
pageon crawl https://docs.example/ --external --warc         # linked sites one hop; WARC archive
pageon crawl https://shop.example/ --extract @schema.json    # records of every page in data.jsonl
```

Saves one site as Markdown, within limits (`--limit` 100, `--depth` 3, `--time 10m`), as `pageon-crawler` and by robots.txt unless you pass `--robots ignore`. It signs in nowhere. Progress goes to stderr, the summary line (`--json`: an object) to stdout. All options: [Crawl a site](@/docs/crawl.md).

## Options shared by fetch, open, replay, mcp, cdp and workflow run

`audit` takes them too, `bench` after `--`, and `crawl` those for the network, the sandbox and `--record`. `--budget` is for `fetch`, `open` and `mcp`. `replay` takes neither `--viewport` nor `--dialogs`: the recording sets both. The `--help` of a command lists what it takes.

| Option | |
| --- | --- |
| `--budget TOKENS` | [Token budget](@/docs/views.md#budgets) for views. Default 4,000 o200k tokens. Longer Markdown and text comes in [parts](@/docs/views.md#long-pages) |
| `--no-js` | Do not run the page's scripts. `<noscript>` is read then, and what a React server sent late stands in its place |
| `--no-sandbox` | Run the page in-process (it then runs with your rights) |
| `--deny-network` | Deny network requests from the page. File access is controlled separately |
| `--origin ORIGIN` | Grant a destination for reads and eligible writes. The agent's live writes also need an approver or guard; [a page's own writes](@/docs/security.md#page-writes) before the agent acts on its site do not. Repeat for more origins |
| `--read-origin ORIGIN` | An origin the task may only read |
| `--approve` | Ask on the terminal before every write (`fetch`, `replay --live`, `workflow run`) |
| `--block FILE` | Do not send the requests an [ad block list](@/docs/security.md#block-ads-and-trackers) names, such as EasyList. Repeat for more lists |
| `--viewport 390x844` | The [size of the window](@/docs/actions.md#window-size), 1280x720 by default |
| `--dialogs accept` | Accept `confirm` and `prompt` dialogs by default instead of dismissing them |
| `--allow-writes ORIGIN` | Like `--origin`, and the agent's writes there are [sent without asking](@/docs/security.md#writes-without-questions) |
| `--guard COMMAND` | Ask a program about requests ([guard](@/docs/security.md#guard)) |
| `--convert TYPE=COMMAND` | Read opened files of a type, such as `audio/*`, with a [program](@/docs/documents.md#converters) that prints Markdown. Repeat for more types |
| `--plugin DIR` | Add a [plugin](@/docs/plugins.md): a folder of your own that handles requests, pages, actions and secrets, or gives tools. Repeat for more |
| `--secret NAME@ORIGIN` | A [secret](@/docs/secrets.md) from `PAGEON_SECRET_<NAME>`, bound to an origin; `NAME:totp@ORIGIN` for TOTP |
| `--file NAME@ORIGIN=PATH` | A file the agent may upload by name, only to that origin |
| `--remember NAME` | Keep sign-ins and passed checks for the [next session](#remember-a-site) |
| `--state FILE` · `--save-state FILE` | Start from / save [the state](#saved-state): cookies, localStorage and IndexedDB |
| `--record FILE` · `--replay FILE` | Record the session; serve it again offline |
| `--private-network loopback` | Allow localhost and literal loopback IPs. Combine with `--origin` to restrict the port. |
| `--private-network allow` | Also allow private and link-local addresses. The default is `deny`. |
| `--allow-files` | Let agents, recordings and workflows open `file:` pages (`open`, `mcp`, `cdp`, `bidi`, `replay --live` and `workflow run` refuse them by default) |
| `--state-dir DIR` | Keep the HTTP cache in this directory across runs: revisits reuse fresh responses and validate stale ones (`304`). Readable by you only; one cache per profile; ignored by replays |
| `--proxy URL` | Send requests, WebSockets and event streams through a proxy: `http://`, `https://`, `socks5://` (pageon resolves and vets names) or `socks5h://` (the proxy resolves); credentials go in the URL. `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` apply otherwise. |
| `SSL_CERT_FILE` (environment) | A PEM bundle to trust instead of the bundled Mozilla roots, for example a corporate CA. The system keychain is not used |
| `--identity FILE` · `--signature-tag TAG` | Sign every request, with a tag ([identity](@/docs/identity.md)). `crawl` takes a crawler identity (`identity new --crawler`) |
| `--profile chrome` · `--platform windows` | One coherent Chrome, on this machine's platform or another |
| `--passkeys FILE` | Sign in with [passkeys](@/docs/secrets.md#passkeys) held by the broker |
| `--cross-site-writes refuse` | Refuse writes to a site after reading another, unless approved ([cross-site writes](@/docs/security.md#cross-site-writes)) |
| `--robots respect` · `--robots ignore` | Honour robots.txt for single pages too, or not even in crawls. By default crawls respect it and single pages do not check it |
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
