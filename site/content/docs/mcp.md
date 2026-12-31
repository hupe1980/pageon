+++
title = "MCP server"
description = "Connect Claude Code, Claude Desktop or Cursor to the pageon MCP server for browser automation: permissions, browser tools, tabs, approvals and tracing."
weight = 11
[extra]
seo_title = "MCP server for browser automation: Claude Code, Cursor"
group = "Interfaces"
nav = "MCP server"
+++

`pageon mcp` is an MCP server that gives an AI agent a sandboxed browser, over stdio or over
Streamable HTTP with `--http`. Set origins, secrets, guards and recording at server startup.
Local `file:` pages are off unless you pass `--allow-files`.

It speaks MCP `2026-07-28` (no handshake) and the `initialize` revisions from `2024-11-05` to
`2025-11-25`. The client's first message decides; there is nothing to configure.

## Add pageon to Claude Code, Claude Desktop or Cursor

```sh
# Claude Code
claude mcp add pageon -- pageon mcp

# Scoped to one site, with a credential the model never sees
PAGEON_SECRET_SHOP=… claude mcp add shop -- pageon mcp \
  --origin https://shop.example --secret shop@https://shop.example --approve
```

Claude Desktop, Cursor and other hosts take the same command in their JSON config:

```json
{
  "mcpServers": {
    "pageon": { "command": "pageon", "args": ["mcp", "--origin", "https://shop.example"] }
  }
}
```

With Node installed, the client can fetch pageon by itself: `"command": "npx", "args": ["-y", "pageon", "mcp"]`.

[mrun](https://github.com/hupe1980/mrun), a runner for local models, has pageon built in:
`mrun mcp add browser` gives its chats a browser, and `mrun mcp serve browser` serves it to any
MCP client. It embeds pageon as a library (see [Rust](@/docs/rust.md#embedding-a-configured-browser)).

### Over HTTP

```sh
pageon mcp --http 8931 --origin https://shop.example
# MCP endpoint: http://127.0.0.1:8931/mcp/3f9c…   (on stderr)
claude mcp add --transport http pageon http://127.0.0.1:8931/mcp/3f9c…
```

The endpoint serves `2026-07-28` on 127.0.0.1 only, at a path with a per-run token: keep the
printed URL private. Requests from web pages (with an `Origin`) are refused unless
`--allow-origin` names them. Replies are JSON, or a short event stream when a call sends
progress. Clients on older revisions use stdio.

### Cancel a call

A call ends early on `notifications/cancelled`, or over HTTP when its client closes the connection. The step
that runs ends first (at most 30 s of page work). No further step, page or question begins, and an
open [live view](#handing-over-to-a-person) closes. The next reply says what had run:

```text
note: the last call, browser_act, was cancelled; 1 of its 2 steps had run
```

### For programs

A reply holds text and pictures, complete for a model. A program that calls the tools itself
gets the same as fields with `pageon mcp --structured`: `structuredContent` with `outcome`,
`observation`, `error`, `receipt`, `tab`, `step`, `permissions` and `cost`. Leave it off for a
model: some clients, Claude Code among them, then give the model only the fields, without the
marks around page text.

### OpenTelemetry

```sh
pageon mcp --otlp http://localhost:4318
```

Every tool call becomes a SERVER span on your collector (Langfuse, Phoenix, Tempo, …):
`tools/call browser_click`, with the OpenTelemetry MCP attributes (`gen_ai.tool.name`,
`mcp.method.name`, `error.type`, …) and `pageon.url.origin`, under
the client's `params._meta.traceparent`. Spans carry no arguments, results or page text; a
collector that is down costs a call nothing.

## Limits and permissions

The operator sets limits and permissions when starting the server; the agent cannot change them.

| To | Start `pageon mcp` with |
| --- | --- |
| Test an app on this machine | `--local localhost:3000`: the agent reads there and reaches no other private address. Add `--allow-writes http://localhost:3000` for the forms it submits, or `--approve` to be asked |
| Cap a session | `--max-requests 100 --max-payload-bytes 8388608`, shared by tabs, previews and crawls. `browser_tabs {"action":"usage"}` reads what is used |
| Block ads | `--block easylist.txt` ([ad block lists](@/docs/security.md#block-ads-and-trackers)) |
| Let the agent sign in | `--secret NAME@ORIGIN`: passwords are typed only as `secret://NAME` ([secrets](@/docs/secrets.md)) |
| Start with a phone's window | `--viewport 390x844`. The agent changes it with the step `resize 1280x720` in `browser_act` |
| Get downloaded files | `--downloads DIR`: the reply names the [path of each file](@/docs/actions.md#files), which the agent opens with its own tools |
| Accept page dialogs | `--dialogs accept`. The default dismisses them, and acting tools take a `dialog` answer for one call |
| Stay signed in across runs | `--save-state state.json`, and `--state state.json` on later runs ([saved state](@/docs/cli.md#saved-state)). Works with `--http` too |

A [sandbox stop](@/docs/security.md#sandbox-limits) returns `isError: true` and
the error. Check dispatch and any receipt before repeating a write. `browser_open` starts a
new process unless the operator's limit ended the session.

If `browser_open` or `browser_tabs` fails before loading the new document and the sandbox remains active, the previous tab keeps its refs, form values and history. Read the error before retrying.

Both `browser_open` and `browser_tabs` with action `new` accept bare hosts. A local host uses HTTP and other domains use HTTPS. Relative paths require `--allow-files` and use the server’s working directory.

If a request needs a new permission, the tool error asks the operator to change
the server configuration. See [network access](@/docs/security.md#the-private-network).

## Tools

Call `browser_tabs` with `{"action":"list"}` to read the permissions. The agent's live writes need an explicit origin and an approver or guard; a page's own writes before the agent acts on its site are [sent](@/docs/security.md#page-writes). The first view of a site says in its last line where writes are limited, for example `@writes to this site are held (POST and the like; links and GET forms work)`.

`browser_find {"query":"product 7"}` counts elements named by all the words apart from those that match only with the text around them (table row, list item, heading), and from partial matches, which it lists only when nothing matches them all. It finds text that is no control too. Check the first result and its flags before acting. Use [section search](@/docs/views.md#search-one-section) to narrow the results.

Call `browser_view` with `{"kind":"markdown"}` to read. The reply text sits between `<page-data origin="…" id="…">` markers with a random id ([content boundaries](@/docs/security.md#what-the-model-sees)). For `[Guide][e7]`, call `browser_click` with `{"ref":"e7"}` in the same tab. To inspect destinations, use `{"kind":"markdown","links":true}`. Other view kinds reject the `links` field.

`--tools` chooses which tools the client sees; every tool definition costs the model tokens on
each connection. The default is `core`. Name sets, groups or single tools, comma-separated:
`--tools core,crawl`, `--tools read`, `--tools all`.

| Group | Tools | In `core` |
| --- | --- | --- |
| `read` | `browser_open`, [`browser_observe`](@/docs/views.md#budgets), [`browser_find`](@/docs/views.md#finding-elements), `browser_view` (`markdown` and `text`, with `from` to read on in a [long page](@/docs/views.md#long-pages), `links` for addresses, `whole_page` for navigation and footer, and `hidden` for [what the page does not show](@/docs/views.md#what-the-page-hides), `requests`, `errors`, `console`, and `data` with an optional [`schema`](@/docs/extract.md)), `browser_tabs` (`new`, `select`, `close`, `list`, `usage`), `browser_screenshot` | yes |
| `act` | [`browser_act`](@/docs/actions.md#several-steps-in-one-call), `browser_click`, `browser_type`, `browser_press`, `browser_select`, `browser_paste`, `browser_hover`, `browser_drag`, `browser_scroll`, `browser_wait`, `browser_back`, `browser_forward`, `browser_upload` | yes |
| `recover` | `browser_receipt` (the [write decisions](@/docs/actions.md#write-receipts) of a write that is not confirmed), `browser_reset`, `browser_lookahead` | yes |
| `page` | `browser_call_tool` ([page tools](#page-tools-webmcp)) | yes |
| `people` | `browser_takeover` | yes |
| `workflow` | `browser_workflow_save` (`{"playwright": true}` adds a [Playwright test](@/docs/workflows.md#export-to-playwright)), `browser_workflow_run` | no |
| `crawl` | [`browser_crawl`](@/docs/crawl.md#mcp-and-python) saves a site as Markdown files under `--crawl-dir`; `query` visits the most relevant pages first, `external` adds linked sites one hop, `warc` archives every exchange, `extract` writes records to `data.jsonl`, `{"map": true}` lists its URLs | no |

| `--tools` | Tools | About this many o200k tokens of `tools/list` |
| --- | --- | --- |
| `read` | 6 | 900 |
| `core` | 24 | 2,730 |
| `all` | 27 | 3,230 |

A call to a tool outside the set fails before it runs, naming the value that adds it
(`--tools core,crawl`). The server's instructions mention only listed tools. The command line,
Python and TypeScript always have every tool.

Workflow runs can submit forms, and a takeover lets a person act on the live page: both are annotated as potentially destructive. Reset cannot reverse effects on a server.

Every action answers with its [outcome](@/docs/actions.md#outcomes), what changed on the page,
and its step number. A failure is an `isError` result with a `kind` and guidance on what to do
next. So is a call with an unknown or mistyped argument, which runs nothing and names the arguments the tool takes.

```text
ok click e12 · 1 request(s) · settled idle after 40 ms
@diff v3→v4
+ # "Your cart" after:e8
+ button e31 "Checkout" after:e30
~ link e9 "Cart (1)"
step 4
```

An action whose page is still working is `unknown` instead of `ok`, with the wait that lets it
finish ([outcomes](@/docs/actions.md#outcomes)). `browser_observe {"detail": "compact"}` leaves text runs out of this and later views (see
[detail levels](@/docs/views.md#detail-levels)); `pageon mcp --detail compact` starts that way.

## Several tabs

Every tool acts on the current tab. `browser_tabs {"action": "new", "url": …}` opens another
(at most 8) and makes it current; `select` switches back with what changed there since the agent
last looked; `close` closes one; `list` shows them. Handles are `t1`, `t2`, … and never reused.
While several tabs are open, every reply ends with its tab (`step 7 · tab t2`).
Refs belong to their tab.

### Popups and sign-in windows

A window that the agent's click opens (`window.open`, `target=_blank`) loads as a tab in the
background, and the reply says how to go there:

```text
ok click e4 · popup opened as tab t2 "https://id.example/login"
browser_tabs {"action": "select", "tab": "t2"}
```

The two pages can talk, as in a browser. When a "Sign in with …" window has finished and closes
itself, the page that opened it is current again, signed in. One click opens one window. Further
ones, and those a page opens without a click, are only reported with their URL.

`browser_reset` brings back every tab under its handle and goes to the tab of the step.
`browser_workflow_save` refuses steps in a second tab: a workflow has one.

## Going back and looking ahead

- **`browser_reset {}`** undoes the last step; `{"step": k}` goes back to any step. The page is
  rebuilt exactly from the session's own recording: nothing is sent again, so an order placed
  later is not placed twice, and the refs are the ones the agent had then. If a step cannot be
  rebuilt, the reply says which, and the page stays as it is.
- **`browser_lookahead {"actions": ["click e12"]}`** tries actions on a fork of the page and
  returns a prediction. Check `pending` for held writes and `unavailable` for missing resources. See
  [lookahead](@/docs/lookahead.md).

## What each call costs in tokens and time

With `--structured` every reply carries `cost`: `tokens` (o200k, of the reply text), `wall_ms`
and `virtual_ms` (the page's clock while it settled). Recordings keep it per step:
`pageon replay FILE --report` prints totals and p50/p95/p99 ([what a run cost](@/docs/replay.md#what-a-run-cost)).

## Sign-ins and supervision

`--sign-in login.flow.json` signs the session in again when an action finds it signed out
([sign-ins that renew](@/docs/workflows.md#sign-ins-that-renew)). `--ui` serves the
[viewer](@/docs/viewer.md), and `--approve` makes writes wait for a person there.
`--approve=client` asks in your MCP client's own dialog instead (form elicitation;
[approvals in the MCP client](@/docs/security.md#in-the-mcp-client)).

## Screenshots for vision models

`browser_screenshot {"marks": true}` returns the image with every visible control labelled by
its ref, plus a legend, so a vision model can answer `click e14`. `{"mask": true}` paints over
third-party frames and text a person cannot read.

## Handing over to a person

`browser_takeover {"reason": "Please solve the CAPTCHA"}` serves a live view of the tab at a
loopback URL and returns when the person presses Done. What the person types stays theirs: it
is not shown to the agent or recorded as a step. After that the session may hold the person's sign-in, so [a page's own writes](@/docs/security.md#page-writes) are held. pageon never solves CAPTCHAs itself, and the
agent's own actions never reach a [challenge widget](@/docs/identity.md#challenge-widgets).

After Done, the reply says what became of a challenge: cleared, still present (do not submit;
ask the person again), or the site still refuses after one reload. When the client goes away, the takeover ends.

The URL goes to the person, never to the model: a client that supports MCP URL elicitation
shows the link to its user (on `2026-07-28` as a multi-round-trip request: the call returns
`input_required`, and the client retries once its user has the link; declining closes the view);
other clients get it in the progress notification's `_meta.url`, and the operator on stderr.
To send it elsewhere, take the handoff in [your own code](@/docs/handlers.md#hand-over-to-your-people) or a [plugin](@/docs/plugins.md#approvals-and-handoffs); `--live-url` makes the view reachable from other devices.
Tool results never contain it, so a hijacked model cannot hand the live view to a page. While a
person has the page, the agent's other calls wait; a call made before the person starts closes
the view.

## Claude's and OpenAI's tools

Applications that call a model themselves can have `pageon mcp` run Anthropic's browser and
computer toolsets and OpenAI's computer tool: `pageon/toolset/definition` and
`pageon/toolset/run` sit beside MCP and are never in `tools/list`. See
[Claude & OpenAI tools](@/docs/toolsets.md).

## Page tools (WebMCP)

Tools a page registers with `window.toolManager.registerTool` (or the legacy `document.modelContext.registerTool`) appear first in the
observation, with the origin and script that registered them. `browser_call_tool {"name":
"searchFlights", "arguments": {...}}` calls one. Page tools do not become MCP
tools named by the page; see [WebMCP](@/docs/webmcp.md).
