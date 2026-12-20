+++
title = "Security model"
description = "Learn how pageon isolates pages, checks network requests and handles credentials. Set limits on which sites an agent can reach and what it can send."
weight = 30
[extra]
seo_title = "Browser sandbox and prompt injection defenses"
group = "Safety"
nav = "Security model"
+++

Treat page content as untrusted, even when it looks like an instruction. The sandbox limits the page process. The broker enforces the access rules you configure, even if a model follows a malicious prompt.

## Password entry

Use `secret://NAME` with an origin-bound secret. Typing or pasting a nonempty literal into a
password field fails with `password_requires_secret`. An empty replacement clears the field.
Paste never resolves handles. The refusal omits the submitted text. Keep real credentials out
of prompts, command histories and process arguments. A page can disguise a text input and
can read values legitimately delivered to it. Only authorize trusted origins.

## The process model

```text
agent         MCP · Python · CDP · BiDi · Rust
  │
broker        network · origin policy · vault · guard · recorder
  │           (one versioned JSON-lines channel)
page process  DOM · V8 · layout   [sandboxed]
```

By default, [procage](https://github.com/hupe1980/procage) runs the page in a separate process. The broker handles network requests and file access for the page. The sandbox blocks direct network connections, file writes and launching other programs.

- **Linux** uses Landlock and seccomp. The process can read its binary and selected runtime libraries from standard glibc locations.
- **macOS** uses Seatbelt. The process can read its binary, the root directory listing, system libraries and system settings needed at startup. It can execute its own binary again.

Lookahead runs in a fork of the page process. If the process exits, the session is broken. Start a new session and check the last action’s effects before retrying a write.

Files work like secrets: the operator stages each by name for the origins it may be uploaded
to (`--file NAME@ORIGIN=PATH`), the agent uploads by name, and the broker reads the file only
for an `upload` that names it, once, into a page of a bound origin. No agent, page or protocol
client names a host path (CDP and BiDi clients may pass a staged path). A download uploads only
back to its own site.

The broker does not take the page process's word for what matters. Whether a request may reach
the private network comes from the options the broker itself sent; a secret is handed out only
while the agent's own `type … secret://name` runs, once; a recorded step is the broker's
description of the command it sent. `HttpOnly` cookies — the session cookies, which scripts
never see — live only in the broker: it adds them to requests and takes them out of
responses, so even a compromised page process cannot read them. Saved state and the
Puppeteer, Playwright and BiDi cookie views include them as usual.

`--no-sandbox` runs pages in-process for debugging; they then run with your rights.

## Origin sets

```sh
pageon mcp --origin https://shop.example --read-origin https://cdn.shop.example
```

With origin sets, every request is classified where it leaves:

| Class | Request | Default |
| --- | --- | --- |
| `read` | `GET`, `HEAD`, `OPTIONS` to a task origin | Sent |
| `write` | Any other method to a read-write origin | Sent, or asked if an approver is configured |
| `outside` | Anything to an origin outside the sets, or a write to a read-only origin | Refused |

Realtime connections follow the same classes. Opening a `WebSocket` or an `EventSource` is a
read; every frame a page sends over a WebSocket is a write (`SEND`), so a read-only origin can
stream to the page but refuses its frames, the guard and the approver see each frame, and a
frame that carries a secret leaves only for the secret's origins. A refused frame closes the
connection (code 1008, with the reason). Connections live in the broker, never in the content
process.

`https://*.example.com` admits subdomains, and an origin needs its scheme: `--origin
shop.example` is an error that names the fix (`https://shop.example`). The refusal is reported in the action's outcome and
the request log, and the page sees an ordinary network error.

## Approvals

`pageon fetch --approve` asks on the terminal before every write; `pageon mcp --approve` and
`pageon open --approve` ask in the [viewer](@/docs/viewer.md). From Rust, `Policy::approver`
takes a closure. An approver sees structured metadata about the request (method, URL, origin,
class, labels, the action that caused it), never page text, so a page cannot talk it into
anything.

## Guard

A guard is any program that decides about requests: a script, a rules engine, a local model, a
remote critic.

```sh
pageon mcp --origin https://shop.example --guard ./guard.py
```

pageon writes one JSON effect per line to its stdin, for every request except reads of origins
already contacted:

```json
{"id": 7, "method": "POST", "url": "https://shop.example/orders", "origin": "https://shop.example",
 "class": "write", "labels": ["first-contact"],
 "cause": {"action": "click e12", "target": "button e12 \"Pay now\"", "target_untrusted": true}}
```

It answers one verdict per line, echoing the effect's `id`: `{"id": 7, "verdict": "allow"}`,
`{"id": 7, "verdict": "deny", "reason": "…"}` or `{"id": 7, "verdict": "ask"}` (defer to the
approver). It **fails closed**: a crash, malformed output, a verdict without the asked `id` (an
extra or late answer can never approve another request) or no answer within 10 seconds denies,
from then on. `id` comes first in each line, so a shell guard can read it with
`sed 's/^{"id":\([0-9]*\).*/\1/'`.

What the guard sees is clipped: URLs at 2,048 characters, with vault secrets shown as their
`secret://name` handles; the target line (page text) at 300 characters, marked
`target_untrusted`. A lookahead's reads do not count as contact, so the real first request to
an origin still carries `first-contact`.

Labels help guards decide: `secret:<name>` (the request carries that secret to its own origin),
`first-contact` (no request went to this origin before), `tool:<name>` and `consequential` (a
[WebMCP](@/docs/webmcp.md) tool caused it), `read-from:<site>` (see below).

## Cross-site writes

Browsers keep one site from reading another's data; an agent can carry it across. A forum post
tells the agent to send something to another site, and the agent's write takes it there.

The broker records every site whose content entered a page in the session: documents, frames,
`fetch` and event-stream responses (not scripts, styles or images). Every write then carries a
`read-from:<site>` label for each other site read, for the guard and the approver. With

```sh
pageon mcp --cross-site-writes refuse --approve
```

a write to a site after reading another is refused unless the approver approves it, and the
agent is told which sites it read: `policy: POST https://evil.example/collect after reading
https://forum.example`.

Sites of read-write origins (`--origin`) are trusted sources and not recorded: put identity
providers there, and keep sites that hold other people's content (forums, shared documents) in
the read-only set (`--read-origin`). A third-party frame counts as a read, since its text reaches
the agent; with origin sets, content from outside them never loads.

## The private network

By default, pageon blocks private, loopback and link-local destinations, including cloud
metadata addresses. For a trusted local app, restrict the session to its origin.

```sh
pageon open localhost:3000 --local
```

`--local` fixes the scheme, host and port at startup. A redirect to a second port, an external script or a switch from `localhost` to `127.0.0.1` is refused. A URL alone grants no permission. For MCP, configure `--private-network loopback --origin http://localhost:3000` on the server.

`--private-network loopback` permits direct connections to `localhost`, `127.0.0.0/8` and `[::1]`.
Without an origin restriction, other loopback ports and public sites remain reachable.
Redirects are checked again. A public hostname that resolves to a private address
gets no loopback exception. Explicit proxies cannot carry loopback requests.
For other proxied requests the proxy controls DNS and must enforce its own address policy.

Reserve `--private-network allow` for workflows that also need private or link-local
destinations. An agent cannot change the server's network policy through a tool call.

## Local files

A web page cannot load `file:` URLs: frames, scripts, stylesheets, images, `fetch` and XHR to
the disk are refused and logged as `blocked … file URL from a web page`. Only a page opened
from a file loads the files next to it.

Agents cannot open local pages either: `pageon mcp`, `cdp` and `bidi` refuse `file:` URLs
unless you start them with `--allow-files`. `pageon fetch ./page.html`, typed by you, works as
always.

## Takeover

When an agent hands the page to a person (`browser_takeover`), what the person clicks and
types is theirs: it reaches the page as trusted input but is not reported to the agent or
recorded as a step. The agent sees the page as it is afterwards. The page's own requests are
recorded as usual, so `pageon replay` of such a session diverges at the takeover.

## Frames

A page's documents of one origin share a JavaScript engine and reach each other's windows,
documents and nodes, as in a browser. Documents of other origins run in other engines, so no
object crosses between origins. They see each other's windows only as cross-origin windows,
where `postMessage`, `parent`, `top`, `frames`, `length`, `closed`, `focus`, `blur` and `close`
work and anything else throws `SecurityError`. A frame cannot navigate its parent or the top
page. `postMessage` delivers only to the origin the sender named, with the sender's real origin
on the event. At most 1024 messages wait at once.

`<iframe sandbox>` applies as in browsers. Without `allow-same-origin` the frame's origin is
opaque (`null`): it reaches no other document, its cookie, storage and IndexedDB access throws
`SecurityError`, and its requests carry `Origin: null` and no `SameSite` cookies. Without
`allow-scripts` none of its scripts, inline handlers or `javascript:` URLs run. Forms, popups
and dialogs need `allow-forms`, `allow-popups` and `allow-modals`; a blocked one does nothing
and the console says which flag is missing. Nested frames keep every restriction above them.

## Protocol clients

Puppeteer's and Playwright's helpers (utility worlds) and WebDriver BiDi sandboxes run in
isolated worlds: their own JavaScript over the page's document, so a page that redefines
built-ins cannot change what a client computes.

## What the model sees

- **Quoted text.** All page text in a view is quoted, and so are the URLs, file names, page
  errors and dialog messages in outcomes; a page cannot forge a view or outcome line.
  `pageon fetch` escapes control characters, so page text cannot drive your terminal either.
- **Marks.** Hidden text, invisible input traps and third-party frames are labelled; pageon
  refuses to type into a hidden field.
- **Masked pixels.** `--mask` paints over third-party frames and text a person cannot read.
- **No secrets.** [Secrets](@/docs/secrets.md) never appear in views, screenshots, outcomes,
  protocol messages or recordings. Recordings keep each `HttpOnly` cookie a server set with its
  value replaced (`sid=pageon-redacted; Path=/`), so a shared recording carries no session.

## Known limits

pageon is early, and its [threat model](https://docs.rs/pageon/latest/pageon/threat_model/)
lists every known threat class with its status, including the open ones. The most important:

- **Defaults are permissive.** Without `--origin`, an approver or a guard, every request is
  sent. Configure origin sets for every task that matters.
- **Local endpoints.** The `pageon cdp` and `pageon mcp --http` URLs carry a per-run secret:
  any local process that can read the printed URL can connect. Keep it private.
- **Files at rest.** Recordings and saved state hold cookies and page content. pageon writes
  them readable by you only, but does not encrypt them; keep them private.
- **A compromised page process.** It still decides which origin a typed secret is for (the
  secrets check at egress bounds where it can go), the SameSite context of its requests (a lie
  sends a cookie cross-site, never reveals it), and everything a script can see. The cage is
  the boundary that holds.

Origin sets are the hard boundary. The secrets check at egress catches common encodings, not a
page that splits, reverses or re-encodes a value before sending it to an allowed origin; keep
untrusted third parties out of the origin sets.

Report a vulnerability privately through
[GitHub's advisories](https://github.com/hupe1980/pageon/security/advisories/new).
