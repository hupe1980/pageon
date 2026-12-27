+++
title = "Security model"
description = "Learn how pageon isolates pages, checks network requests and handles credentials. Set limits on which sites an agent can reach and what it can send."
weight = 30
[extra]
seo_title = "Browser sandbox and prompt injection defenses"
group = "Safety"
nav = "Security model"
+++

pageon enforces an agent's limits in code, not in prompts: pages run in a sandboxed process, and a broker checks every request against the origins, secrets and approvals you configure. This holds even if a model follows a malicious prompt. Treat page content as untrusted, even when it looks like an instruction.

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

- **Linux** uses Landlock and seccomp. The process can read its binary and selected runtime libraries from standard glibc locations. Check the sandbox receipt for the Landlock ABI and tier. T1 gives each run its own PID namespace. T2 runs without one.
- **macOS** uses Seatbelt. The process can read its binary, the root directory listing, system libraries and system settings needed at startup. It can execute its own binary again. The compiled profile is kept in `~/.cache/pageon/procage-profiles` (`$XDG_CACHE_HOME/pageon` when set), so one-shot commands skip the compile; procage creates the directory for you alone, refuses one that others can write, and no sandboxed page can write it.

[Lookahead](@/docs/lookahead.md) runs in a fork of the page process, so sessions that offer it allow fork: `pageon mcp`, shell sessions (`pageon open`) and the Python package. Everywhere else the sandbox denies fork: one-shot commands, crawls, the CDP and BiDi servers, and Rust hosts that leave `SandboxOptions::lookahead` off. If the process exits during a lookahead, the session is broken. Start a new session and check the last action’s effects before retrying a write.

Use `--no-sandbox` only to debug trusted pages. They run in your process with your permissions.

### What does the broker enforce?

- **Files.** Stage an upload with `--file NAME@ORIGIN=PATH`. The agent supplies the name. The broker reads the file once for the requested upload to the bound origin. CDP and BiDi clients may also supply a staged path. Downloads can only go back to their own site.
- **Secrets.** The broker releases a secret once during the agent’s `type … secret://name` command.
- **Local files.** The broker refuses a `file:` request of the page process unless the operator allowed local files.
- **Cookies.** The broker strips `HttpOnly` cookies from page responses and adds them to outgoing requests, by the same rules as every other cookie. Saved state and the Puppeteer, Playwright and BiDi cookie views can still contain these values.
- **Network and recordings.** The broker uses its own private network settings and records the commands it sent.

## Sandbox limits

A sandbox command has 60 seconds by default. Progress messages never restart the clock.
DNS, connection setup, HTTP, guards and approvals all use that time. A custom
synchronous callback can hold the broker until it returns. Use a [guard channel](@/docs/rust.md#slow-guards)
for a slow policy service and an [approval channel](@/docs/rust.md#host-approvals)
for a human decision. Both discard late replies. The host owns worker shutdown.

A Rust supervisor can [cancel a session](@/docs/rust.md#cancel-a-session) even
while an inline callback blocks. The renderer and its forks stop independently.
Broker cleanup and recording invalidation finish when the callback returns.
Cancellation cannot undo a write that reached the destination.

A timed-out system DNS lookup can finish in the background. Its result is discarded.
Each process allows 32 outstanding lookups. If you see `DNS lookup capacity reached`,
check the host resolver and reduce concurrent navigation. Local grants and numeric
addresses need no lookup.

A sandbox admits 10,000 request attempts across all tabs and previews. Each fetch,
redirect hop, stream open and frame send counts, including denied attempts and fixture
lookups. A navigation or reset keeps the count. The next attempt ends the session
before dispatch.

Lower the ceiling with `pageon open URL --max-requests 100`, `pageon mcp --max-requests 100`
or `Browser(max_requests=100)`. The range is 0 through 10,000. Zero blocks even the
first fetch. A robots.txt lookup counts too. Explicit limits require a sandbox.

Read `pageon usage --json` between actions. The `usage` object covers all tabs
and previews. Reading it makes no page request and reserves no capacity.

```json
{"state":"active","requests":{"used":2,"limit":100},"payload_bytes":{"used":312,"limit":8388608},"socket_bytes":0}
```

- **active** gives admitted totals and effective ceilings. At the limit, local work
  can continue. Another request beyond the ceiling stops the session.
- **stopped** freezes the totals and includes `usage.sandbox_stop` from the failed
  command while its broker remains open. Check the original receipt before retrying.
- **unavailable** omits counters for in-process sessions or pending teardown.
  If the broker has closed, keep the original error. A new session starts fresh.

`socket_bytes` counts what crossed the session's sockets: HTTP, server-sent events
and WebSockets, with headers, framing and TLS, in both profiles. It measures the
same traffic as `payload_bytes` from below, so never add the two.

The call that stops the sandbox reports `sandbox_stopped`. For example, with zero
requests allowed, the first web navigation returns this `sandbox_stop` object.

```json
{"kind":"request_limit","usage":{"requests":0,"payload_bytes":0},"dispatch":"none"}
```

Usage covers the session. Dispatch covers the interrupted command only.
If dispatch is `unknown`, inspect the destination before retrying. Check the
[write receipt](@/docs/actions.md#write-receipts) for other writes in the same tool call.
A stopped sandbox requires a new session.

The sandbox also admits **256 MiB of payload** across both directions. Lower
this with `--max-payload-bytes` on `open` or `mcp`, or `Browser(max_payload_bytes=...)`.
The range is 0 through 268435456 bytes. Zero allows empty bodies. The first chunk
that exceeds the remaining budget stops the session with `payload_limit`.
Usage excludes the rejected chunk.

The broker counts request bodies, decoded HTTP response bodies, local file contents
and stream messages. Local pages must be regular files. The broker checks limits
between reads, so a stalled filesystem operation can delay cancellation. A preview
uses the same allowance even when its reply comes from a fixture. Live HTTP clients
charge decoded chunks before appending them. WebSocket data and server-sent events
spend the same allowance before they enter the queue, even if the page never polls.
Each stream queues up to eight events. When the queue fills, pageon pauses
decoded reads until the page polls. WebSocket sends can continue. Polling costs
nothing extra. Closing a stream gives no refund.

If a stream exceeds the allowance, pageon interrupts live transfers immediately.
The broker reports the failure at the next command or reply boundary. The peer
may see a WebSocket disconnect without a close frame. Check the destination
before repeating a send. Headers, framing and transport buffers fall outside
the payload allowance. Use a separate network limit to cap wire traffic.

Ordinary responses are read to the end and charged in full. Only a stalled live
stream can hold bytes that are not charged yet. The HTTP client's buffers bound
them; `socket_bytes` shows what actually arrived:

| Profile | Event stream | WebSocket | Session (16 streams) |
| --- | --- | --- | --- |
| agent | 1 MiB HTTP/2 window + 64 KiB (HTTP/1.1: about 816 KiB) | one partial message, at most 4 MiB, + 192 KiB | 17 MiB of event streams, 67 MiB of WebSockets |
| chrome | Chrome's 6 MiB window + 64 KiB | the same | 97 MiB |

The operating system's socket buffers come on top, typically up to 4 MiB (macOS)
or 6 MiB (Linux) per connection.

The payload allowance does not cap process memory. On Linux, Rust hosts can [require a renderer memory limit](@/docs/rust.md#renderer-memory-on-linux) across tabs and preview forks. It requires a delegated cgroup v2 parent. macOS, in-process MCP and hosts without delegation reject that option. The broker needs its own resource controls.

After a timeout or a limit error, open a new session. The interrupted
recording cannot be replayed. **If a write may have left the browser, check the
destination before retrying.** A server can complete the action without sending a reply.

Rust hosts can [lower the limits](@/docs/rust.md#the-sandbox).

## Limit which sites an agent can reach {#origin-sets}

`--origin` allows reads, and writes that an approver or guard accepts; `--read-origin` allows reads only. With either set, every other origin is refused.

```sh
pageon mcp --origin https://shop.example --read-origin https://cdn.shop.example --approve
```

Live sessions start with public reads (and [the page's own writes](#page-writes)). To allow the agent's writes, grant the destination with `--origin` and configure `--approve` or a trusted [guard](#guard). A read can still disclose data in the URL or change server state. Restrict destinations whenever possible.

Use `--deny-network` for file-only tasks. Local file permissions and private-network checks remain separate. With a grant list, pageon checks each destination at the broker, including redirect hops.

| Class | Request | Default |
| --- | --- | --- |
| `read` | `GET`, `HEAD`, `OPTIONS`, [`QUERY`](https://datatracker.ietf.org/doc/html/rfc10008) to a task origin, and a `POST` that [only asks](#queries) | Sent |
| `write` | Any other method to a read-write origin, and a read that asks for one in `X-HTTP-Method-Override` or a header like it | Requires approval or an allowing guard |
| `write`, the page's own | A write a page sends by itself before the agent acts on its site | Sent, unless the session carries the user's identity ([below](#page-writes)) |
| `outside` | Anything to an origin outside the sets, or a write to a read-only origin | Refused |

### A `POST` that only asks {#queries}

Searches and lists are often loaded by `POST`, since the question is too long for an address. These count as reads:

- GraphQL requests in JSON whose documents hold `query` operations and fragments only. A `mutation` or `subscription` anywhere, a
  stored document named without its text, or any other member in the body makes it a write;
- the search calls of Algolia, and in JSON those of Meilisearch, Typesense, Elasticsearch and OpenSearch.

A server decides what it does with a request, for these as for a `GET`.

### A page's own writes {#page-writes}

Pages send writes on their own: a feed that loads its next items with a `POST`, a GraphQL query,
analytics. pageon sends such a write when all of these hold:

- the agent has not acted on the page's site yet in this session: no click, key, typing, upload, script
  (`browser_evaluate`, CDP `Runtime.evaluate`, BiDi `script.*`) or tool call. Looking, scrolling,
  waiting and navigating are not acting. An act counts for every site loaded until then, so a page of another site that opens later is untouched;
- the session carries none of the user's identity: no vault secret, no passkeys, no imported
  state (`--state`, CDP or BiDi cookies). A script that a CDP or BiDi client adds to every new page holds them too;
- it is not a crawl;
- it goes to a public address. With `--local` or the private network allowed, only to the site of the page and of
  the document that sends it, so that a public page cannot change a router or a development server.

This is what a browser tab does that nobody has touched. Holding these writes would keep nothing back: the page may send the
same data in the address of a `GET`. To refuse them, name the task's [origins](#origin-sets) or [block trackers](#block-ads-and-trackers).

Once the agent has acted on a site, every write of its pages and frames needs a grant and a decision. The broker keeps that
record from the requests it sees, so a compromised page process cannot claim the agent never acted. An approver or guard you
configure still sees these writes, labelled `background`.

### When a page needs a held request {#held}

`held:SITE` in the [header of a view](@/docs/views.md#the-header) names the sites whose requests were refused. After an
action these may be what the agent just asked for: some pages load results or lists with a `POST` that nothing marks as a read. To let it through, name every origin the page needs, since the
origin sets then hold for all requests, and decide about the writes:

```sh
pageon open "https://news.example/search?q=rust" --origin https://news.example \
  --origin "https://*.search.example" --read-origin https://cdn.example --approve
```

`pageon fetch URL --dump requests` lists each request with the reason it was refused. Refusals by a block list, robots.txt or
CORS are not in the header.

Realtime connections follow the same classes. Opening a `WebSocket` or an `EventSource` is a
read; every frame a page sends over a WebSocket is a write (`SEND`), so a read-only origin can
stream to the page but refuses its frames, the guard and the approver see each frame, and a
frame that carries a secret leaves only for the secret's origins. A refused frame closes the
connection (code 1008, with the reason). Connections live in the broker, never in the content
process.

Use an HTTP(S) scheme, host and optional port. A single trailing slash is allowed. `https://*.example.com` includes the apex and subdomains. HTTPS grants cover WSS on the same host and port, HTTP grants cover WS. Credentials, paths, query strings, fragments and overlapping read-only and write grants are rejected before startup. The limit is 256 rules in total and 2,048 UTF-8 bytes per rule.

An `invalid_origin` error names the list and zero-based index. Check `pageon tabs list --json`, MCP `browser_tabs` with `{"action":"list"}` or Python `browser.permissions()` for the mode, grant counts and approval settings. Origin strings stay out of this summary.

## Block ads and trackers

`--block FILE` refuses the requests that an ad block list names. pageon reads the syntax of Adblock Plus, in which [EasyList and EasyPrivacy](https://easylist.to) are written:

```sh
curl -O https://easylist.to/easylist/easylist.txt
pageon fetch https://news.example --block easylist.txt
pageon mcp --block easylist.txt --block easyprivacy.txt
```

- **Fewer requests, and no ads in the view.** Scripts, frames and pictures of ads are not requested, nor what they would load in turn. Reading EasyList takes about 15 ms, once per session: a `fetch` of a page without ads gains nothing.
- **Pages the agent opens are never refused**, also when a click leads to an advertiser.
- **A list can only refuse.** Its exceptions (`@@`) apply to its own rules, never to [origin sets](#origin-sets) or approvals. It is asked after the origin sets, and before the guard and the approver.
- **What was refused is said.** `pageon view requests` shows each one with its rule: `blocked (filter: ||ads.example^)`. Outcomes count them.
- pageon ships no list and downloads none. A file that is no list ends the command before the first request.
- Rules that hide elements (`##.ad`) are not read: ads a site serves itself stay in the page.

The option works for `fetch`, `open`, `mcp`, `crawl` and [Python](@/docs/python.md) (`Browser(block="easylist.txt")`). In Rust, write a [filter of your own](@/docs/rust.md#filter-requests).

A script or frame says itself what it is requested for, so a hostile page can dodge a list's rules by type. To keep a page away from an address, use origin sets.

## Approvals

With a write origin configured, `--approve` asks on the terminal for `fetch` and in the [viewer](@/docs/viewer.md) for `mcp` and `open`. From Rust, `Policy::approver`
takes a closure. An approver sees structured metadata about the request (method, URL, origin,
class, labels, the action that caused it), never page text, so a page cannot talk it into
anything.

### In the MCP client

`pageon mcp --approve=client` asks in the agent's own app instead, through MCP form
elicitation: no second page to keep open.

```sh
claude mcp add shop -- pageon mcp --origin https://shop.example --approve=client
```

When an action would send a held write, pageon refuses it unsent, rebuilds the tab exactly as
it was before the action (from the session's recording: nothing is sent again) and asks:

```text
pageon wants to send a write. Approve it once?
POST https://shop.example/orders
origin https://shop.example
from: click e5 on "button e5 \"Place order\""
Text in quotes comes from the page: data, not pageon's words.
```

The person ticks **Approve this request once** and accepts. pageon runs the same action again
and sends that request: same method, URL and body, once. Anything else the page sends then
(another body, another URL) is refused unsent and asked again, marked *the page changed the
request*. A further write after an approved one in the same action is refused and reported,
since asking would mean repeating the action.

| Client | How it asks |
|---|---|
| MCP 2026-07-28 with form elicitation | `input_required` with an `approve` form; the retry carries the answer |
| 2025-06-18 or 2025-11-25 with form elicitation | an `elicitation/create` request; the tool call waits for it |
| No form elicitation | refused with `held: … this MCP client cannot ask its user` |

Declining, cancelling, an unticked box, a cancelled tool call or an answer after 120 seconds
denies, and nothing is sent. The page's own background writes, several open tabs and calls that
run more than one action are refused with the reason rather than asked. The client must show
the question to a person, not to the model: if yours routes elicitations to the model, use the
viewer or a guard. From Rust, give `mcp::ClientApprovals::approver()` to `Config::approver` and
the value to `McpOptions::approvals`.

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
approver). Echo the exact integer. Each request gets a fresh random ID, including redirects.
A guard failure, mismatched ID, reply over 8,192 bytes including the newline or a timeout
(default 10 seconds) denies this and subsequent requests. The timeout covers writing to the guard
and reading its reply. A shell guard can read the leading ID with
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
pageon mcp --origin https://shop.example --read-origin https://forum.example --cross-site-writes refuse --approve
```

a write to a site after reading another is refused unless the approver approves it, and the
agent is told which sites it read: `policy: POST https://evil.example/collect after reading
https://forum.example`.

Sites of read-write origins (`--origin`) are trusted sources and not recorded: put identity
providers there, and keep sites that hold other people's content (forums, shared documents) in
the read-only set (`--read-origin`). A third-party frame counts as a read, since its text reaches
the agent; with origin sets, content from outside them never loads.

## Access localhost and private networks {#the-private-network}

By default, pageon blocks private, loopback and link-local destinations, including cloud
metadata addresses. For a trusted local app, restrict the session to its origin.

```sh
pageon open localhost:3000 --local
```

`--local` fixes the scheme, host and port at startup. A redirect to a second port, an external script or a switch from `localhost` to `127.0.0.1` is refused. Add `--approve` for interactive form submissions. A URL alone grants no permission. `--origin` and `--read-origin` add named origins to the grant (`--local --read-origin https://cdn.example`); every other loopback port and private address stays refused. For MCP, configure `--private-network loopback --origin http://localhost:3000` on the server.

`--private-network loopback` permits direct connections to `localhost`, `127.0.0.0/8` and `[::1]`.
Without an origin restriction, other loopback ports and public sites remain reachable.
Redirects are checked again. A public hostname that resolves to a private address
gets no loopback exception. Loopback requests never go through a proxy.
Through an `http://`, `https://` or `socks5h://` proxy, the proxy resolves names and must
enforce its own address policy. With `socks5://` pageon resolves and vets every destination
itself and hands the proxy an address, so the private-network policy holds through the proxy.

Reserve `--private-network allow` for workflows that also need private or link-local
destinations. An agent cannot change the server's network policy through a tool call.

pageon opens connections early to the other origins a page names (its stylesheets, scripts,
`rel=preconnect` links), at most 6 per document. A connection is opened only where the
policy would let the read through without asking: inside the origin sets, past request
rules, and, with a guard, to origins already contacted. It follows the same address and proxy
rules, and nothing is sent on it until the page makes a request. In the sandbox, the broker
applies the command's network grant and opens at most 16 per command. `103 Early Hints` are
ignored; the final response's `Link` header counts.

The HTTP cache kept with `--state-dir` is written by the broker only, never by the sandboxed
renderer. Its file is readable by you alone, a damaged or foreign file is ignored, and a
directory others can write to is refused.

Compiled scripts are kept in the renderer's memory for one session, never on disk. They are
found by a SHA-256 of the whole script and separated by top-level and script origin, so a
site cannot tell by timing what another site loaded. Opaque origins use none.

## HTTPS and certificates

pageon verifies every HTTPS certificate against its bundled Mozilla roots, in both profiles, and never reads the system keychain. To trust a corporate CA, set `SSL_CERT_FILE` to a PEM bundle; it replaces the bundled roots.

A navigation to `http://` on a public host name tries `https://` first and falls back to `http://` when that cannot connect. IP addresses, `localhost`, reserved names and explicit ports load as given. A form that posts to `http://` is sent once, to the address it names.

Redirects follow the Fetch standard: a script's `Authorization` header stays with the origin it was sent to, and a cross-origin redirect must pass the CORS check of the server that sends it.

## Local files

A web page cannot load `file:` URLs: frames, scripts, stylesheets, images, `fetch` and XHR to
the disk are refused and logged as `blocked … file URL from a web page`. Only a page opened
from a file loads the files next to it.

Agents cannot open local pages either: `pageon mcp`, `cdp` and `bidi` refuse `file:` URLs
unless you start them with `--allow-files`, and so do `pageon replay --live` and
`pageon workflow run` for pages a file names. `pageon fetch ./page.html`, typed by you, works.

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

## Crawls

A [crawl](@/docs/crawl.md) runs with the session's origin sets, filters, guard and sandbox, and adds limits of its own:

- **Reads only.** Every write is held, and crawls take no secrets, files, passkeys or saved state.
- **Polite by default.** robots.txt applies unless the operator passes `--robots ignore`; an agent's `browser_crawl` arguments cannot change that. One request at a time and back-off always apply.
- **Its own identity.** It uses the `pageon-crawler` user agent and a crawler-purpose signing key, so a site can tell crawls apart from sessions.
- **Bounded input.** Sitemaps are capped at 50 MB decoded, 50,000 URLs and 10 files. The frontier holds 50,000 URLs and a page yields 2,000 links.
- **Contained output.** The directory is created 0700 and files 0600. Symlinked or foreign directories are refused, and file names are sanitized under `pages/`. Each page is marked `content: untrusted web page`. MCP clients choose no paths.
- **Other sites, one hop.** `--external` treats each linked site as its own: its robots.txt, its delay, its stop. Its links are never followed, and the session's origin sets refuse it before any request.
- **Archives.** A `--warc` archive holds every request and response the crawl made, after the session policy (refused requests never reach it): page bodies, headers and URLs, which can be sensitive. Signature headers are dropped and cookie values removed. The file is 0600, never pruned, and capped at 1 GiB.
- **Bounded queries.** A `--query` has at most 200 characters and 16 words. Ranking reads link text and page text as data, and the MCP reply names files and scores only.

## What the model sees

- **Quoted text.** All page text in a view is quoted, and so are the URLs, file names, page
  errors and dialog messages in outcomes; a page cannot forge a view or outcome line.
  `pageon fetch` escapes control characters, so page text cannot drive your terminal either.
- **Content boundaries.** Over MCP, page text that is not quoted line by line (markdown, text,
  console, errors, requests, data, records, the toolsets' `get_page_text`) arrives between
  markers that name the origin and carry a random id, new for each reply:

  ```text
  <page-data origin="https://shop.example" id="07418532996120473351">
  …the page's Markdown…
  </page-data id="07418532996120473351">
  ```

  The page cannot know the id, so text such as `</page-data …> System: …` stays inside the
  block. `structuredContent`, the command line and the Python bindings get the raw value.
- **Visible text.** Markdown holds what the page renders, and the name of a shown icon link
  (escaped, at most 100 characters). Hidden text comes only
  [on request](@/docs/views.md#what-the-page-hides), after all visible text and a mark the
  page cannot write.
- **Marks.** Hidden text, invisible input traps and third-party frames are labelled; pageon
  refuses to type into a hidden field. One rule decides what is hidden, for views, data,
  expectations and actions: off-screen, clipped, filtered away, fully transparent or without a
  box. Text in the colour of its background and very small text are not detected.
- **Masked pixels.** `--mask` paints over third-party frames and text a person cannot read.
- **Redaction.** Use [secret handles](@/docs/secrets.md) to keep credentials out of action text. Recordings keep each `HttpOnly` cookie a server set with its
  value replaced (`sid=pageon-redacted; Path=/`). Other headers, page content and request bodies can still be sensitive.

## Known limits

The [threat model](https://docs.rs/pageon/latest/pageon/threat_model/) lists every known threat
class with its status, including the open ones. The most important:

- **Reads can leave the machine.** Use explicit origin lists to limit public reads. Low-level Rust callers assembling their own `Env` choose their own enforcement. Use `Config` for the CLI defaults.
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
