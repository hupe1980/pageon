# pageon-env

The network, clock and randomness of the pageon browser engine, live, recorded or replayed. Engine
code gets all three only through the `Env` trait, which has three implementations:

| Implementation | What it does |
| --- | --- |
| `Live` | HTTP/1.1 and HTTP/2 through [`pageon-transport`](https://crates.io/crates/pageon-transport), with an honest pageon user agent (or, with feature `chrome`, as the pinned Chrome); redirects are not followed, so the engine records every hop. Refuses the private network unless a request allows it: URL literals, and every DNS answer (no rebinding). Proxies from `HTTP(S)_PROXY`/`ALL_PROXY`/`NO_PROXY` or `Live::with_proxy` |
| `Recording` | Wraps an environment and records responses and actions as private JSON |
| `Replay` | Looks up unused fixture responses by method and URL offline |

## HTTP cache

`pageon_env::cache` is the HTTP cache (RFC 9111): keyed like Chrome by top-level site, frame
site, cross-site navigation and URL; fresh reuse, `ETag`/`Last-Modified` validation,
`stale-while-revalidate`, `Vary` and `No-Vary-Search`. A session keeps one on its virtual clock,
so replays see the same hits. `Live::with_state_dir` persists the live one.

## Write your own `Env`

Wrap any implementation to intercept, mock, block or rewrite requests.
[`pageon-net`](https://crates.io/crates/pageon-net) applies the browser's rules (cookies, CORS, egress) on top.

`Env::begin` starts an exchange without waiting, and `Env::arrivals` returns the answers as they
come in. `Env::fetch_all` sends several requests and returns all answers in order. A custom `Env`
needs none of these: by default the engine falls back to `Env::fetch`, one request at a time.

A custom synchronous `Env` can use `command_remaining()` to shorten blocking waits.
Pass that duration explicitly to worker threads. A cancelled sandbox marks the active
recording incomplete, so strict replay rejects it.

## Live requests

`Live` builds its transport on first use, so file reads need no CA bundle. A setup failure (an unreadable `SSL_CERT_FILE`) returns `NetError::Network`; after fixing it, create a new `Live`. Connections are reused only within one address grant and top-level site.

Set `Request::loopback_only` only for an authorized literal loopback URL or `localhost`.
The live transport connects directly, never through a proxy, and pins localhost to loopback
addresses.

`Live` accepts regular files for local pages. It checks the response size on
each read and charges file bytes to the active `PayloadBudget` before appending
them. A blocked filesystem call can still delay cancellation.

## Recordings

Use `Log::load` for v2 sessions. It checks final stream counts, step boundaries,
request identities and a 64 MiB import budget before playback. `Log::load_with_limit`
changes the decoded budget only. The JSON file cap stays at 64 MiB.
Use `Recording::save` for a snapshot or `finish_to` to consume the recording without
cloning its bodies. `save_with_limit` accepts a smaller encoded byte ceiling.
An interrupted or oversized recording leaves the previous file intact.

`Recording::resume` in offline mode checks each request against the next exchange.
Set `Request::source` when embedding a document engine. The context fingerprint
covers the origin, frame, document generation, destination and selected headers.
Requests labelled with a vault secret or carrying an authorization header leave no replayable identity. A fingerprint cannot authenticate a recording. `Replay::load` also accepts v1 for fixture lookup.

## Budgets and cancellation

Cancelling a shared `PayloadBudget` interrupts HTTP exchanges, event streams
and WebSockets, including pending upgrades and full receive queues. Custom callbacks can check `PayloadBudget::current_stopped()`
between waits. Use `current_stop_reason()` to distinguish host cancellation
from payload exhaustion.

HTTP, WebSocket and event stream handshakes share a pool of up to 32 system DNS
lookups per process. Abandoning a lookup releases the session immediately. Its
slot stays occupied until the OS returns. Local grants bypass DNS.

## WebSockets and event streams

Realtime connections (`WebSocket`, server-sent events) go through `Env::stream` too: `Live` connects to
the address it vetted, recordings keep each message with the virtual time it was delivered at,
and `Replay` serves them offline in order. The sandbox charges live data before queueing.
A full eight-event queue pauses the next decoded read. WebSocket sends still work.
Replay pays on delivery. `PayloadBudget::socket_bytes()` measures every socket read and write
of the session (HTTP, event streams, WebSockets, control traffic and TLS included) in both
profiles. A stalled stream holds at most the HTTP/2 stream window (agent: pinned 1 MiB; chrome:
Chrome's 6 MiB) plus 64 KiB below its charged queue.

## Identity

`Live` speaks for one of two identities:
- **`agent`** (default): an honest pageon user agent; with an `Identity`, every request is signed
  with Web Bot Auth (RFC 9421, Ed25519) so sites can verify who is calling;
- **`chrome`** (feature `chrome`): one pinned Chrome on a desktop platform (the host's by
  default), coherent across the TLS ClientHello, HTTP/2 settings, headers and client hints, for
  requests, event streams and WebSockets alike.

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
