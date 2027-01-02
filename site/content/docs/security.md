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

| To | Use |
| --- | --- |
| Limit the sites an agent reaches | [`--origin` and `--read-origin`](#origin-sets) |
| Approve each write yourself | [`--approve`](#approvals) |
| Let the agent write to your own test server | [`--allow-writes`](#writes-without-questions) |
| Decide with a program | [`--guard`](#guard) |
| Test an app on this machine | [`--local`](#the-private-network) |
| Keep passwords from the model | [`--secret`](@/docs/secrets.md) |
| Cap requests and data | [`--max-requests`, `--max-payload-bytes`](#sandbox-limits) |
| Block ads and trackers | [`--block`](#block-ads-and-trackers) |
| Refuse or change by a rule of your own | [Plugins](@/docs/plugins.md) |

## Password entry

Type passwords as `secret://NAME`, a [secret](@/docs/secrets.md) bound to its origin. Typing or pasting a nonempty literal into a password field fails with `password_requires_secret`, and the refusal omits the text. An empty replacement clears the field. Paste never resolves handles.

Keep real credentials out of prompts, command histories and process arguments. A page can disguise a text input and read values legitimately delivered to it, so only authorize trusted origins.

## The process model

```text
agent         MCP · CLI · Python · TypeScript · Rust · CDP · BiDi
  │
broker        network · origin policy · vault · guard · recorder
  │           (one versioned JSON-lines channel)
page process  DOM · V8 · layout   [sandboxed]
```

By default, [procage](https://github.com/hupe1980/procage) runs the page in a separate process. The broker handles its network requests and file access. The sandbox blocks direct network connections, file writes and launching other programs.

- **Linux** uses Landlock and seccomp. The process can read its binary and selected runtime libraries from standard glibc locations. The sandbox receipt names the Landlock ABI and tier: T1 gives each run its own PID namespace, T2 runs without one. On T2, a hijacked page process could still change the permissions of files you own, but not read or write them.
- **macOS** uses Seatbelt. The process can read its binary, the root directory listing, system libraries and system settings needed at startup, and can execute its own binary again. The compiled profile is kept in `~/.cache/pageon/procage-profiles` (`$XDG_CACHE_HOME/pageon` when set), a directory for you alone: one that others can write is refused, and no sandboxed page can write it.

[Lookahead](@/docs/lookahead.md) forks the page process, so only sessions that offer it may fork: `pageon open`, the Python and TypeScript packages, and `pageon mcp` with `--tools core,lookahead` or `all`. One-shot commands, crawls and the CDP and BiDi servers may not; a Rust host chooses with `SandboxOptions::lookahead`. If the process exits during a lookahead, start a new session and check the last action's effects before retrying a write.

Use `--no-sandbox` only to debug trusted pages. They run in your process with your permissions.

### What does the broker enforce?

- **Files.** The agent uploads a file by the name you staged with `--file NAME@ORIGIN=PATH`. The broker reads it once, for that upload to the bound origin. CDP and BiDi clients may also supply a staged path. Downloads can only go back to their own site.
- **Secrets.** The broker releases a secret once, during the agent's `type … secret://name` command.
- **Local files.** The broker refuses a `file:` request of the page process unless the operator allowed local files.
- **Cookies.** The broker strips `HttpOnly` cookies from page responses and adds them to outgoing requests. Saved state and the Puppeteer, Playwright and BiDi cookie views can still contain these values.
- **Network and recordings.** The broker uses its own private network settings and records the commands it sent.

## Limit which sites an agent can reach {#origin-sets}

`--origin` allows reads, and writes that an approver or guard accepts; `--read-origin` allows reads only. With either set, every other origin is refused.

```sh
pageon mcp --origin https://shop.example --read-origin https://cdn.shop.example --approve
```

Without them, a session reads any public site, pages send [their own writes](#page-writes), and the agent's writes are refused. To allow the agent's writes, grant the destination with `--origin` and configure `--approve` or a trusted [guard](#guard). A read can still disclose data in the URL or change server state, so restrict destinations whenever possible.

Destinations are checked at the broker, including redirect hops. Use `--deny-network` for file-only tasks.

| Class | Request | Default |
| --- | --- | --- |
| `read` | `GET`, `HEAD`, `OPTIONS`, [`QUERY`](https://datatracker.ietf.org/doc/html/rfc10008) to a task origin, and a `POST` that [only asks](#queries) | Sent |
| `write` | Any other method, and a read that asks for one in `X-HTTP-Method-Override` or a header like it | Requires an `--origin` grant and approval or an allowing guard |
| `write`, the page's own | A write a page sends by itself before the agent acts on its site | Sent, unless the session carries the user's identity ([below](#page-writes)) |
| `outside` | Anything to an origin outside the sets, or a write to a read-only origin | Refused |

**Origin syntax.** An HTTP(S) scheme, a host and an optional port; a single trailing slash is allowed. `https://*.example.com` includes the apex and subdomains. HTTPS grants cover WSS on the same host and port, HTTP grants cover WS. Credentials, paths, query strings, fragments and overlapping read-only and write grants are rejected before startup. The limit is 256 rules in total and 2,048 UTF-8 bytes per rule.

An `invalid_origin` error names the list and zero-based index. `pageon tabs list --json`, MCP `browser_tabs` with `{"action":"list"}` and Python `browser.permissions()` give the mode, grant counts and approval settings, without the origins.

**Realtime connections.** Opening a `WebSocket` or an `EventSource` is a read; every frame a page sends over a WebSocket is a write (`SEND`). A read-only origin can stream to the page but refuses its frames, the guard and the approver see each frame, and a frame that carries a secret leaves only for the secret's origins. A refused frame closes the connection (code 1008, with the reason). Connections live in the broker, never in the page process.

### A `POST` that only asks {#queries}

Searches and lists are often loaded by `POST`, since the question is too long for an address. These count as reads, with a body of at most 256 KiB:

- GraphQL requests in JSON whose documents hold `query` operations and fragments only. A `mutation` or `subscription` anywhere, a stored document named without its text, any other member in the body, or an address that names an operation or a method (`?query=`, `?id=`, `?_method=`) makes it a write;
- the search calls of Algolia, and in JSON those of Meilisearch, Typesense, Elasticsearch and OpenSearch.

A server decides what it does with a request, for these as for a `GET`.

### A page's own writes {#page-writes}

Pages send writes on their own, such as a feed that loads its next items with a `POST`, or analytics. pageon sends such a write when all of these hold:

- the agent has not acted on the page's site in this session: no click, key, typing, upload, script (`javascript_exec`, CDP `Runtime.evaluate`, BiDi `script.*`) or tool call. Looking, hovering, scrolling, waiting and navigating are not acting. An act counts for every site loaded until then; a page of another site that opens later is untouched;
- the session carries none of the user's identity: no vault secret, no passkeys, no imported state (`--state`, CDP or BiDi cookies), and no person has used it in a takeover. A script that a CDP or BiDi client adds to every new page holds them too;
- it is not a crawl;
- it goes to a public address. With `--local` or the private network allowed, only to the site of the page and of the document that sends it, so that a public page cannot change a router or a development server.

A beacon (`navigator.sendBeacon`) is a write like any other, but nobody is asked about one: it is sent where a write is sent without a question, and counted as not sent otherwise. Pages use beacons for statistics and cannot read an answer.

Holding these writes would keep nothing back: the page may send the same data in the address of a `GET`. To refuse them, name the task's [origins](#origin-sets) or [block trackers](#block-ads-and-trackers).

Once the agent has acted on a site, every write of its pages and frames needs a grant and a decision. The broker keeps that record, but the page's process says which page sends a request, so a hijacked process could name another site. Origin sets, block lists, the private network and `HttpOnly` cookies do not depend on it. An approver or guard still sees a page's own writes, labelled `background`.

### When a page needs a held request {#held}

`held:SITE` in the [header of a view](@/docs/views.md#the-header) names the sites whose requests were refused; an action's outcome names each refused request (`POST "algolia.net/query" held`). Some pages load results with a `POST` that nothing marks as a read. To let it through, name every origin the page needs, since origin sets hold for all requests, and decide about the writes:

```sh
pageon open "https://news.example/search?q=rust" --origin https://news.example \
  --origin "https://*.search.example" --read-origin https://cdn.example --approve
```

`pageon fetch URL --dump requests` lists each request with the reason it was refused. Refusals by a block list, robots.txt or
CORS are not in the header.

## Block ads and trackers

`--block FILE` refuses the requests that an ad block list names. pageon reads the syntax of Adblock Plus, in which [EasyList and EasyPrivacy](https://easylist.to) are written:

```sh
curl -O https://easylist.to/easylist/easylist.txt
pageon fetch https://news.example --block easylist.txt
pageon mcp --block easylist.txt --block easyprivacy.txt
```

- **Fewer requests, and no ads in the view.** Scripts, frames and pictures of ads are not requested, nor what they would load in turn.
- **Pages the agent opens are never refused**, also when a click leads to an advertiser.
- **A list can only refuse.** Its exceptions (`@@`) apply to its own rules, never to [origin sets](#origin-sets) or approvals. It is asked after the origin sets, and before the guard and the approver.
- **Refusals are visible.** `pageon view requests` shows each one with its rule: `blocked (filter: ||ads.example^)`. Outcomes count them.
- **Bring your own list.** pageon ships none and downloads none. A file that is no list ends the command before the first request.
- **Not a boundary.** A script or frame says itself what it is requested for, so a hostile page can dodge a list's rules by type. To keep a page away from an address, use origin sets.
- Rules that hide elements (`##.ad`) are not read: ads a site serves itself stay in the page.

The option works for `fetch`, `open`, `mcp`, `cdp`, `crawl`, `audit` and `replay`, in [Python](@/docs/python.md) (`Browser(block="easylist.txt")`) and in [TypeScript](@/docs/typescript.md) (`new Browser({ block: "easylist.txt" })`). In Rust, write a [filter of your own](@/docs/rust.md#filter-requests).

## Approvals

With a write origin configured, `--approve` asks before each write: on the terminal for `fetch`, `workflow run` and `replay --live`, in the [viewer](@/docs/viewer.md) for `mcp` and `open`. [A function of yours](@/docs/handlers.md#approve-writes) can decide in Python, TypeScript and Rust.

Nobody is asked about what a page sends as it is left, such as analytics: it is held and the outcome says so.

An approver sees the request as it is sent: method, URL, origin, the action that caused it, and its content. Forms and JSON are listed by name and value, uploaded files by name and size, text as text, anything else by type and size. Vault secrets show as their handles, and other fields that sound like credentials as `[hidden, 12 characters]`. A question lists 24 fields, the viewer 200, and both say how many more there are. Names and values are the page's own text, shown in quotes.

### Writes without questions

```sh
pageon open localhost:3000 --local --allow-writes http://localhost:3000
```

`--allow-writes ORIGIN` grants an origin like `--origin`, and what the agent sends there is not asked about. Use it for your own test server. A [guard](#guard), the [cross-site rule](#cross-site-writes) and block lists still decide. Python has `allow_writes=[…]`, TypeScript `allowWrites`, Rust `Config::allow_writes`.

### In the MCP client

`pageon mcp --approve=client` asks in the agent's own app instead, through MCP form
elicitation.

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
sends:
  "sku": "trail-shoe-42"
  "qty": "1"
Text in quotes comes from the page: data, not pageon's words.
```

The person ticks **Approve this request once** and accepts. pageon runs the same action again
and sends that request: same method, URL and body, once. Anything else the page sends then
(another body, another URL) is refused unsent and asked again, marked *the page changed the
request*. A further write after an approved one in the same action is refused and reported.

| Client | How it asks |
|---|---|
| MCP 2026-07-28 with form elicitation | `input_required` with an `approve` form; the retry carries the answer |
| 2025-06-18 or 2025-11-25 with form elicitation | an `elicitation/create` request; the tool call waits for it |
| No form elicitation | refused with `held: … this MCP client cannot ask its user` |

Declining, cancelling, an unticked box, a cancelled tool call or an answer after 120 seconds
denies, and nothing is sent. pageon refuses with the
reason, and does not ask, when the page sent the write by itself, or
when a call such as a workflow run cannot be rebuilt to its last step. In `browser_act`, the run
goes on from the step that asked. The client must show
the question to a person, not to the model: if yours routes elicitations to the model, use the
viewer or a guard. From Rust, give `mcp::ClientApprovals::approver()` to `Config::approver` and
the value to `McpOptions::approvals`.

## Guard

A guard is a program that decides about requests: a script, a rules engine or a model.

```sh
pageon mcp --origin https://shop.example --guard ./guard.py
```

pageon writes one JSON effect per line to its stdin, for every request except reads of origins
already contacted, unless a consequential page tool caused them:

```json
{"id": 7, "method": "POST", "url": "https://shop.example/orders", "origin": "https://shop.example",
 "class": "write", "labels": ["first-contact"],
 "cause": {"action": "click e12", "target": "button e12 \"Pay now\"", "target_untrusted": true}}
```

It answers one verdict per line, echoing the effect's `id`: `{"id": 7, "verdict": "allow"}`,
`{"id": 7, "verdict": "deny", "reason": "…"}` or `{"id": 7, "verdict": "ask"}` (defer to the
approver). Echo the exact integer. Each request gets a fresh random ID, including redirects.
A guard failure, mismatched ID, reply over 8,192 bytes including the newline or a timeout
(default 10 seconds) denies the request and ends the program; the next request starts it again.
After three failures in a row every request is denied. A guard never gets the content of a request. The timeout covers writing to the guard
and reading its reply. A shell guard can read the leading ID with
`sed 's/^{"id":\([0-9]*\).*/\1/'`.

URLs are cut at 2,048 characters, with vault secrets shown as their `secret://name` handles, and
the target line (page text) at 300 characters, marked `target_untrusted`. A lookahead's reads do not count as contact, so the real first request to
an origin still carries `first-contact`.

| Label | Meaning |
| --- | --- |
| `secret:<name>` | The request carries that secret to its own origin |
| `first-contact` | No request went to this origin before |
| `background` | [A page's own write](#page-writes) |
| `tool:<name>`, `consequential` | A [WebMCP](@/docs/webmcp.md) tool caused it |
| `read-from:<site>` | The session read [another site's content](#cross-site-writes) |

## Cross-site writes

Browsers keep one site from reading another's data; an agent can carry it across, for example when a
forum post tells it to send something to another site.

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

Use `--local` for an app on this machine. By default, pageon blocks private, loopback and link-local destinations, including cloud metadata addresses.

```sh
pageon open localhost:3000 --local --approve     # a shell session
pageon mcp --local localhost:3000 --approve      # an MCP server
```

`--local` grants one origin, with its scheme, host and port fixed at startup. A redirect to a second port, an external script or a switch from `localhost` to `127.0.0.1` is refused. `--approve` lets the agent submit forms: without it or a guard, its writes are refused. `--origin` and `--read-origin` add named origins (`--local --read-origin https://cdn.example`); every other loopback port and private address stays refused.

| `--private-network` | Reaches |
| --- | --- |
| `deny` (default) | Public addresses only |
| `loopback` | Also `localhost`, `127.0.0.0/8` and `[::1]`, on every port unless origins restrict it |
| `allow` | Also private and link-local destinations |

- Redirects are checked again. A public hostname that resolves to a private address gets no loopback exception.
- Loopback requests never go through a proxy. Through an `http://`, `https://` or `socks5h://` proxy, the proxy resolves names and must enforce its own address policy. With `socks5://` pageon resolves and vets every destination itself, so the private-network policy holds through the proxy.
- An agent cannot change the server's network policy through a tool call.

## Early connections and caches

- **Early connections.** pageon connects early to the other origins a page names (stylesheets, scripts, `rel=preconnect` links), at most 6 per document and 16 per command, and only where the policy would let the read through without asking: inside the origin sets, past block lists and filters, and, with a guard, to origins already contacted. The same address and proxy rules apply. Nothing is sent on the connection until the page makes a request.
- **HTTP cache on disk** (`--state-dir`). Only the broker writes it, never the sandboxed renderer. Its file is readable by you alone, a damaged or foreign file is ignored, and a directory others can write to is refused.
- **Compiled scripts.** Kept in the renderer's memory for one session, never on disk, and separated by top-level and script origin, so a site cannot tell by timing what another site loaded. Opaque origins use none.

## HTTPS and certificates

pageon verifies every HTTPS certificate against its bundled Mozilla roots, in both profiles, and never reads the system keychain. To trust a corporate CA, set `SSL_CERT_FILE` to a PEM bundle; it replaces the bundled roots.

A navigation to `http://` on a public host name tries `https://` first and falls back to `http://` when that cannot connect. IP addresses, `localhost`, reserved names and explicit ports load as given. A form that posts to `http://` is sent once, to the address it names.

Redirects follow the Fetch standard: a script's `Authorization` header stays with the origin it was sent to, and a cross-origin redirect must pass the CORS check of the server that sends it.

## Local files

- **Web pages** cannot load `file:` URLs: frames, scripts, stylesheets, images, `fetch` and XHR to the disk are refused and logged as `blocked … file URL from a web page`. A page opened from a file may show and run any file you can read, as in Chrome, but its scripts cannot read their contents.
- **Agents** cannot open local pages: `pageon mcp`, `cdp` and `bidi` refuse `file:` URLs unless you start them with `--allow-files`, and so do `pageon replay --live` and `pageon workflow run` for pages a file names.
- **You** can: `pageon fetch ./page.html` works.

pageon writes only files you name: recordings, saved state, screenshots, traces, and
[downloads](@/docs/actions.md#files) in the folder you give. Only you can read them, and each is
written whole or not at all. A download never replaces a file. Its content is the site's:
pageon neither opens nor scans it.

## Takeover

When an agent hands the page to a person (`browser_takeover`), what the person clicks and types reaches the page as trusted input but is not reported to the agent or recorded as a step. The agent sees the page as it is afterwards. The page's own requests are recorded as usual, so `pageon replay` of such a session diverges at the takeover.

What the person sends with a click or a key to the site of the page they see, such as a sign-in form, needs no grant: it is their own decision. Origin sets, guards and approvers still apply, and everything the page sends afterwards on its own is held.

The live view listens on `127.0.0.1` only. Its link holds 128 random bits, works until the takeover ends, and serves the first browser that opens it: that page gets a key, without which nothing is shown or taken. If you [make it reachable](@/docs/handlers.md#reach-the-live-view-from-outside), use HTTPS and send the link to one person: until they open it, whoever has it can.

## Frames

- **Same origin.** Documents share a JavaScript engine and reach each other's windows, documents and nodes, as in a browser.
- **Other origins.** Documents run in other engines, so no object crosses. They see each other only as cross-origin windows, where `postMessage`, `parent`, `top`, `frames`, `length`, `closed`, `focus`, `blur` and `close` work and anything else throws `SecurityError`.
- **Navigation.** A document sends frames inside it to another page, and the tab only from the same origin or during a click. A sandbox takes the tab away too, unless it has `allow-top-navigation`. A form in a frame passes the same write rules as one in the page. One action loads at most 32 pages into frames.
- **`postMessage`** delivers only to the origin the sender named, with the sender's real origin on the event. At most 1024 messages wait at once.
- **Storage of embedded sites.** What a frame of another site stores, sends over a `BroadcastChannel` or locks belongs to it under this top-level site only, as in Chrome. A widget cannot recognise a visitor from one site on the next that way.
- **`<iframe sandbox>`** applies as in browsers, and nested frames keep every restriction above them. Without `allow-same-origin` the frame's origin is opaque (`null`): it reaches no other document, its cookie, storage, lock and IndexedDB access throws `SecurityError`, its channels reach only its own workers, and its requests carry `Origin: null` and no `SameSite` cookies. Without `allow-scripts` none of its scripts, inline handlers or `javascript:` URLs run. Forms, popups and dialogs need `allow-forms`, `allow-popups` and `allow-modals`; the console says which flag is missing.

## A page's content security policy {#page-policy}

A page's `Content-Security-Policy`, from the header or a `<meta>`, applies as in Chrome: a script injected into a site that forbids it does not run in the agent's session.

- **Code.** Inline and external scripts, `on…` handlers, `javascript:` addresses, `eval`, string timers and WebAssembly need what `script-src` asks for: a nonce, a hash, a host or `'strict-dynamic'`.
- **Requests.** `connect-src`, `img-src`, `frame-src`, `worker-src`, `form-action` and `base-uri` decide before a request leaves, and again at every redirect. `upgrade-insecure-requests` sends subresources over HTTPS.
- **Sandbox.** `sandbox` in the header holds a page as `<iframe sandbox>` holds a frame: no scripts, forms or storage of its site unless it allows them.
- **Heirs.** `srcdoc` and empty frames, `about:blank` tabs and workers from `blob:` or `data:` have the policy of the page that made them. A worker from an address has the policy its script came with.
- **Errors.** `pageon view errors` shows what was refused, in Chrome's words, and the page gets `securitypolicyviolation`.
- **Integrity.** A script that is not what its `integrity` attribute says does not run.
- **The client's code** is not held: evaluations and init scripts of CDP and BiDi clients work on every page. Only a CDP client can turn the policy off (`Page.setBypassCSP`), for the documents it loads afterwards.

Some directives have [no effect](@/docs/platform.md#not-supported).

## Other rules of a site {#site-rules}

- **Framing.** A page whose `frame-ancestors`, or else `X-Frame-Options`, forbids a page around it is not loaded in a frame. The view marks the frame `state:refused` with the address to open instead.
- **Referrer.** `Referrer-Policy`, `<meta name="referrer">`, `referrerpolicy` and `rel="noreferrer"` decide how much of a page's address its requests carry. The default is the origin only for other sites.
- **Types.** Pictures, audio, video and CSV never run as scripts. With `X-Content-Type-Options: nosniff`, scripts and styles need the right type.
- **Cookies.** Names, and values without a name, that start with `__Host-` or `__Secure-` need what the prefix promises.

## Protocol clients

Puppeteer's and Playwright's helpers (utility worlds) and WebDriver BiDi sandboxes run in isolated worlds: their own JavaScript over the page's document, so a page that redefines built-ins cannot change what a client computes.

## Crawls

A [crawl](@/docs/crawl.md) runs with the session's origin sets, filters, guard and sandbox, and adds limits of its own:

- **Reads only.** Every write is held, and crawls take no secrets, files, passkeys or saved state.
- **Polite by default.** robots.txt applies unless the operator passes `--robots ignore`; an agent's `browser_crawl` arguments cannot change that. One request at a time and back-off always apply.
- **Its own identity.** It uses the `pageon-crawler` user agent and a crawler-purpose signing key, so a site can tell crawls from sessions.
- **Bounded input.** Sitemaps are capped at 50 MB decoded, 50,000 URLs and 10 files, the frontier at 50,000 URLs, a page at 2,000 links and a `--query` at 200 characters and 16 words.
- **Contained output.** The directory is created 0700 and files 0600. Symlinked or foreign directories are refused, and file names are sanitized under `pages/`. Each page is marked `content: untrusted web page`. MCP clients choose no paths, and the MCP reply names files and scores only.
- **Other sites, one hop.** `--external` applies each linked site's own robots.txt and delay. Its links are never followed, and the session's origin sets refuse it before any request.
- **Archives.** A `--warc` archive holds the page bodies, headers and URLs of every exchange, which can be sensitive. Refused requests, signature headers and cookie values are not in it. The file is 0600, never pruned, and capped at 1 GiB.

## Sandbox limits

| Limit | Default | Change it with |
| --- | --- | --- |
| Work of the page per step | 30 s | [Rust](@/docs/rust.md#the-sandbox); `fetch --timeout` |
| Time per step in all | 60 s | [Rust](@/docs/rust.md#the-sandbox) |
| Requests per step | 10,000 | Fixed |
| Payload per step, both directions | 256 MiB | Fixed |
| Requests per session | None | `--max-requests`, `Browser(max_requests=…)` |
| Payload per session, both directions | None | `--max-payload-bytes`, `Browser(max_payload_bytes=…)` |
| Renderer memory | None | [Rust on Linux](@/docs/rust.md#renderer-memory-on-linux) |

The options work for `open` and `mcp` and need the sandbox. All tabs, previews and crawls (`browser_crawl`) share the session's limits.

```sh
pageon mcp --max-requests 100 --max-payload-bytes 8388608
```

- **Time.** When the page has worked for 30 s, no further task of it starts and open requests fail. The step answers with the page as it is, the outcome has `busy`, and the next step goes on from there. DNS, connection setup, HTTP and guards use this time; what a person takes to approve does not. A step that does not answer within 60 s ends the page's process. A custom synchronous callback in a Rust host can hold the broker until it returns: use a [guard channel](@/docs/rust.md#slow-guards) or an [approval channel](@/docs/rust.md#host-approvals), and [cancel a session](@/docs/rust.md#cancel-a-session) from a supervisor.
- **Limits of a step.** Requests past them fail with `limit: …`, and the next step may send again.
- **Requests.** Each fetch, redirect hop, stream open and frame send counts, including denied attempts, fixture lookups and robots.txt. A navigation or reset keeps the count. The attempt after the session's last one ends the session before dispatch. Zero blocks even the first fetch.
- **Payload.** Request bodies, decoded response bodies, local file contents and stream messages count; headers, framing and transport buffers do not. The first chunk that exceeds the rest stops the session with `payload_limit` and is not counted. Zero allows empty bodies.
- **DNS.** Each process allows 32 outstanding system lookups. On `DNS lookup capacity reached`, check the host resolver and reduce concurrent navigation.

**When a page's process ends,** because it did not answer, ran out of memory or crashed, the session goes on: the next `open` starts a new process, and its reply says what is gone. That is every tab, storage, and the cookies that scripts can read, unless the session saves its state to a file (`--save-state`); a recording ends there. After a session limit, start a new session. If a write may have left the browser, check the destination before retrying: a server can complete the action without sending a reply.

### Read the usage

`pageon usage --json` reads the counters without a page request:

```json
{"state":"active","requests":{"used":2,"limit":100},"payload_bytes":{"used":312,"limit":8388608},"socket_bytes":0}
```

`limit` is `null` when the operator set none.

| `state` | Meaning |
| --- | --- |
| `active` | Totals and limits. At the limit, local work can continue; another request stops the session |
| `stopped` | Frozen totals, and `usage.sandbox_stop` from the failed step, until the next `open` |
| `unavailable` | No counters: an in-process session or pending teardown. If the broker has closed, keep the original error |

`socket_bytes` counts what crossed the session's sockets, with headers, framing and TLS. It measures the same traffic as `payload_bytes` from below, so never add the two.

The call that stops the sandbox reports `sandbox_stopped` with the reason:

```json
{"kind":"request_limit","usage":{"requests":0,"payload_bytes":0},"dispatch":"none"}
```

`usage` covers the session, `dispatch` the interrupted command only. If `dispatch` is `unknown`, inspect the destination before retrying. The [write receipt](@/docs/actions.md#write-receipts) has other writes of the same tool call.

### Streams and memory

WebSocket messages and server-sent events count when they arrive, even if the page never reads them. Each stream queues up to eight events, then pageon pauses reading. A stream that exceeds the allowance is cut at once, and the next command or reply reports it.

A stalled stream can hold bytes that are not counted yet: for 16 streams at most 67 MiB with the agent profile and 97 MiB with the Chrome profile, plus the system's socket buffers. `socket_bytes` shows what arrived. To cap wire traffic, use a separate network limit.

The payload allowance does not cap process memory. The memory limit for Rust hosts covers tabs and preview forks and requires a delegated cgroup v2 parent; macOS, in-process MCP and hosts without delegation reject it. The broker needs its own resource controls.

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
  block. The command line, the Python and TypeScript packages and `pageon mcp --structured`
  get the raw value.
- **Visible text.** Markdown holds what the page renders, and the name of a shown icon link
  (escaped, at most 100 characters). Hidden text comes only
  [on request](@/docs/views.md#what-the-page-hides), after all visible text and a mark the
  page cannot write.
- **Marks.** Hidden text, invisible input traps and third-party frames are labelled; pageon
  refuses to type into a hidden field. One rule decides what is hidden, for views, data,
  expectations and actions: off-screen, clipped, filtered away, transparent, in the colour of what lies behind it,
  smaller than 4 px or without a box. Text over a picture or a gradient counts as seen, and so
  does text that something covers.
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

**Origin sets are the hard boundary.** The secrets check at egress catches common encodings, not a
page that splits, reverses or re-encodes a value before sending it to an allowed origin; keep
untrusted third parties out of the origin sets.

Report a vulnerability privately through
[GitHub's advisories](https://github.com/hupe1980/pageon/security/advisories/new).
