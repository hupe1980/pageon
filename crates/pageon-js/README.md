# pageon-js

pageon runs JavaScript in V8 15.8 (rusty_v8 158.1.0). The loader creates an engine when a page needs scripting.
The engine manages realms, DOM bindings, input events and a virtual clock.

Use `pageon_js::v8_version()` to check the linked engine version. CDP reports this value as `Browser.getVersion().jsVersion`.

## How a page runs

Classic scripts normally execute where the parser finds them. Deferred scripts and modules
run after parsing. The loader handles dynamic imports, import maps and scripts added through
the DOM. It dispatches `DOMContentLoaded` and `load`, then advances virtual time to settle
pending work.

The engine dispatches input events and applies default actions such as following links and
submitting forms. The caller receives navigation, popup and dialog outcomes. A confirm or
prompt is dismissed by default. An explicit action answer applies to the target realm
during that action.

Requests pass through [pageon-net](../pageon-net) for cookies, CORS and network policy.
If a fetch is blocked, the page gets a `TypeError`. The request log gives the reason.
Unhandled promise rejections appear in page errors.

## DOM bindings

`cargo xtask idl` generates `src/generated.rs` from the pinned WebIDL files and
`idl/allowlist.toml`. It builds V8 templates, inheritance, brand checks, argument
conversions, reflected attributes, event handlers and constants.

## Startup snapshot

`snapshot::create()` builds a V8 startup snapshot: every interface template and one Window
context with the interfaces and the platform prelude in it, with no per-realm state. `pageon`
makes it at build time and installs it with `snapshot::install`; a document's context then
starts from it in 0.4 ms instead of 1.4 ms. The generator emits the external-reference table
(`generated::external_refs`); hand-written callbacks are listed beside `dom::hooks::template`.
Without an installed snapshot engines build everything per isolate, as before.

`idl/SOURCE` names where each file comes from. `webmcp.idl` is the WebMCP draft's IDL at
the pinned commit, verbatim: xtask's `webmcp_idl_is_the_pinned_draft` checks its SHA-256, and
`scripts/webmcp-drift.sh` shows what the draft changed since (`cargo xtask webmcp-idl FILE`
extracts the IDL of a draft). `webmcp-legacy.idl` keeps the members Chrome's origin trial
still serves.

Implement custom behavior in `src/dom/` and list the member in the allowlist. A missing
implementation fails compilation. Omitted APIs stay absent so feature detection works.
See [web platform support](https://hupe1980.github.io/pageon/docs/platform/) for coverage
and limitations.

## Time and limits

The environment supplies the clock and random seed. A 300 ms timer advances on the
page clock without a 300 ms wall-clock sleep. The watchdog uses wall time.

| Limit | Default | When reached |
| --- | --- | --- |
| Time per task | 10 s wall time | The task ends with `time-limit`. Later scripts can run. |
| Heap | 256 MiB | Scripting stops with `memory-limit`. |
| Tasks per settle | 10,000 | Settling stops and reports pending timers. |
| Settle window | 1,000 ms virtual | Later timers stay pending. |

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
