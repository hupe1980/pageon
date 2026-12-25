+++
title = "Rust API"
description = "Embed pageon in Rust. Open a tab, inspect controls, act by reference and choose how the browser handles network access and replay."
weight = 15
[extra]
seo_title = "Headless browser library for Rust and AI agents"
group = "Interfaces"
nav = "Rust API"
+++

The `pageon` crate embeds the browser engine in a Rust program: open tabs, read the agent view, act by ref, and choose the network, recording and sandbox. Add it from crates.io.

```sh
cargo add pageon
```

## Sessions and tabs

Run this example from the pageon repository root. The checkout fixture is a trusted local file. `Session` runs in process. Use the [sandbox](@/docs/security.md#the-process-model) for untrusted pages.

```rust
use pageon::{Live, LoadOptions, Session};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = Session::new(Live::default());
    let mut tab = session.open("./bench/fixtures/pages/checkout.html", LoadOptions::default())?;
    println!("{}", tab.observe());
    println!("{}", tab.act("click e7".parse()?)?);
    Ok(())
}
```

A session holds cookies and storage across its tabs. `tab.screenshot(...)`, `tab.view(...)` and
`tab.observe_full()` give pixels and other views.

Web pages never load `file:` URLs. Top-level `file:` loads are allowed by default, for your own
code; when an agent picks the URLs, set `LoadOptions { allow_files: false, .. }` as `pageon mcp`
does. Set `robots: true` to check robots.txt for single pages (off by default). Validate a single origin with `pageon::check_origin`. Both policy builders reject invalid lists. Propagate errors with `?`.

## The environment

Every request, clock reading and random draw goes through one `Env`:

| `Env` | |
| --- | --- |
| `Live` | The network, with pageon's honest headers |
| `Recording::new(Live::default())` | The same, recorded to a JSON file |
| `Replay::load("ep.rec.json")` | Serves recorded responses offline |
| `Policy::new(env).read_write([...])?` | Origin sets, an approver and a guard |
| `Secrets::new(env).with("shop", Secret::value(...).origins([...]))` | The vault |

They compose: `Session::new(&Secrets::new(Policy::new(Live::default())...))`.

Every session keeps an HTTP cache after RFC 9111 in memory, partitioned as in Chrome by top-level
site, frame site and whether another site started the navigation. A response with `No-Vary-Search`
also serves URLs that differ only in the query parameters it names (or their order). `Live::default().with_state_dir(dir)?`
(or `Config::state_dir`) keeps another in `dir` across runs, one file per profile, written only
by the process that owns the `Live`. A `Response` says whether it came from there
(`cache: CacheUse::Fresh` or `Revalidated`), and the request list shows `(cache)` or
`(revalidated)`.

A session also keeps the compiled code of the scripts its pages ran, up to 32 MB in memory. Read
the pages of a site in one session: the next page does not compile the shared scripts again.

## Embedding a configured browser

`pageon::Config` is the session the `pageon` binary assembles from its flags: origin sets,
secrets, staged files, a guard, a recording or replay, the identity and profile. A program that
embeds pageon gets exactly the same stack, and can pass its users' flags through verbatim:

```rust
let config = pageon::Config::new()
    .origin("https://shop.example")
    .secret_spec("shop@https://shop.example")       // PAGEON_SECRET_SHOP holds the value
    .file_spec("cv@https://jobs.example=./cv.pdf")
    .record("session.rec.json");
for warning in config.check()? {
    eprintln!("warning: {warning}");
}
let stdin = std::io::stdin();
pageon::mcp::serve_with(&config, Default::default(), stdin.lock(), std::io::stdout())?;
```

For live writes, pair `.origin(...)` with `.approver(...)` or `.guard(...)`. Use `config.permissions()?` to inspect counts. `Config::run_on` applies live policy to caller-supplied environments. Direct `Policy::new` and raw `Config::network` are lower-level building blocks and do not provide these defaults.

`check()` reports what is wrong and how to fix it; `run(|env| …)` runs any job over the stack
and redacts resolved secret values from recorded text. Keep the file private. [mrun](https://github.com/hupe1980/mrun), a
runner for local models, embeds pageon this way and serves it as `mrun mcp serve browser`.

What pageon defends against, and every known gap, is in
[`pageon::threat_model`](https://docs.rs/pageon/latest/pageon/threat_model/).

## Crawl a site

`pageon::crawl::crawl` runs a [crawl](@/docs/crawl.md) over a configured stack. It always identifies as
`pageon-crawler` and holds writes. It respects robots.txt unless `CrawlOptions::robots` is `false`:

```rust
use std::sync::atomic::AtomicBool;
use pageon::crawl::{crawl, CrawlOptions};

let options = CrawlOptions {
    start: "https://docs.example/guide/".into(),
    out: "docs.example".into(),
    limit: 50,
    ..CrawlOptions::default()
};
let stop = AtomicBool::new(false); // set it to end the crawl cleanly
let summary = crawl(&pageon::Config::new(), &options, None, &mut |p| eprintln!("{} saved", p.saved), &stop)?;
println!("{} saved, {} changed", summary.saved, summary.changed);
```

## Check a URL against local rules

Use `pageon::RequestRules` for offline analysis. It classifies a parsed URL without
contacting the destination. Loading a pack leaves browser traffic and grants unchanged.

```rust
let rules = pageon::RequestRules::parse(
    br#"{"version":1,"rules":[{"host":"shop.example","path":"/ads.js"}]}"#,
)?;
let url = "https://shop.example/ads.js?v=2".parse()?;
assert_eq!(rules.match_index(&url), Some(0));
```

`RequestRules::load(path)` reads a regular file once. Packs accept up to 4,096
rules and 1 MiB of JSON. Use lowercase ASCII DNS names without wildcards, ports or
a final dot. A host matches exactly, across HTTP, HTTPS, WS and WSS. Omitting
`path` matches all paths on that host. An exact path wins over a host-only rule.
Paths are case-sensitive, at most 1,024 bytes and exclude the query and fragment.
The returned index starts at zero. A miss says nothing about permission to send.

For [live filtering](@/docs/security.md#request-rules), pass
`Config::new().request_rules(rules, pageon::RulesMode::Report)` to
`pageon::mcp::serve_with` with the sandbox enabled. Choose `RulesMode::Block`
to refuse matches. Each session has independent counters. Raw network access,
custom environments and direct `Config::run` calls reject a configured pack.

## Host approvals

Use `approval_channel` when a person decides in a separate UI. The browser waits
for the shorter of your timeout and the remaining sandbox command time.

```rust
use pageon::{Config, approval_channel};
use std::time::Duration;

let (approve, prompts) = approval_channel(Duration::from_secs(15));
let config = Config::new().origin("https://shop.example").approver(approve);
let ui = std::thread::spawn(move || {
    for prompt in prompts {
        if prompt.is_pending() {
            // Show prompt.effect() in your UI. Refuse by default.
            prompt.respond(false);
        }
    }
});
// Run the session with config here. Drop every config clone before joining.
drop(config);
ui.join().unwrap();
```

Each prompt accepts one decision. Only send `true` after explicit approval.
A full queue, disconnected UI or dropped prompt refuses the request. Drain expired
prompts so the single queue slot stays available. A successful `respond` means the
decision was queued. Check the action outcome before repeating a write.

### Slow guards

Use `guard_channel` for a policy service or model that might stall. Give the
receiver to your worker. Keep the service call on that worker and set its own
timeout. The browser can stop waiting while the service is still running.

```rust
use pageon::{Config, Verdict, guard_channel};
use std::time::Duration;

let (guard, requests) = guard_channel(Duration::from_secs(2));
let config = Config::new().origin("https://shop.example").host_guard(guard);
let worker = std::thread::spawn(move || {
    for request in requests {
        if request.is_pending() {
            // Replace this default with your policy decision.
            request.respond(Verdict::Deny("no rule matched".into()));
        }
    }
});
drop(config);
worker.join().unwrap();
```

`host_guard` replaces any previous guard, including a command guard. A full queue,
lost reply or timeout denies the request. `Verdict::Ask` requires a separate
approver. `Verdict::Allow` cannot expand the configured origins. Keep denial
reasons safe to show the agent.

## The sandbox

`Sandbox::new(env, SandboxOptions::default())` starts a caged content process; its tabs
(`RemoteTab`) have the same API, and the broker keeps the environment. `lookahead` forks the page
to try actions offline; it needs `SandboxOptions { lookahead: true, .. }`, since by default the cage
denies the content process fork (it starts and ends faster, and can start nothing). Call `sandbox.allow_live_lookahead(true)` before opening a tab only if you accept real read requests during previews.

Set limits before opening the first tab. This example gives each command five seconds
and the sandbox 100 request attempts and 8 MiB of payload across all tabs.
Live streams can increase `payload_bytes_used()` between commands, before the next
poll. The count excludes headers and protocol framing.
Use `sandbox.usage()` to read effective limits and totals together. Match
`pageon::Usage::Active(totals)`, `Stopped { totals, sandbox_stop }` or `Unavailable`.
For an active session, `totals.requests.limit.saturating_sub(totals.requests.used)`
gives the remaining attempts at the time of the read.

Use `sandbox.socket_bytes()` to measure the bytes read and written on every
socket of the session: HTTP fetches, server-sent events and WebSockets, with
headers, TLS records, control frames and read-ahead, in both profiles. For
example, an unencrypted five-byte server message in a single unmasked WebSocket
frame adds seven socket bytes and five payload bytes. Packet headers and
retransmissions are not included. It sets no traffic limit.

```rust
sandbox.set_command_timeout(std::time::Duration::from_secs(5));
sandbox.limit_requests(100);
sandbox.limit_payload_bytes(8 << 20);
let (id, _) = sandbox.open_tab("https://example.com", Default::default())?;
println!("{} requests, {} bytes", sandbox.requests_used(), sandbox.payload_bytes_used());
println!("{}", sandbox.observe_tab(id, false)?);
```

Calling either limit method again can only lower the ceiling. Custom synchronous environments
should clip their own waits to `pageon_env::command_remaining()`. If an approver waits
for user input, check `pageon_env::PayloadBudget::current_stopped()` between waits
and refuse on cancellation. See [sandbox limits](@/docs/security.md#sandbox-limits).

## Cancel a session

Take a control handle before starting work. Pass it to a supervisor or a Stop
button. The callback below can run on another thread while the broker is busy.

```rust
let control = sandbox.control();
let stop = move || control.cancel();
// Call stop() from your cancellation handler.
```

Cancellation stops new admissions, ends the renderer and its forks, interrupts
HTTP exchanges and disconnects live WebSockets and event streams. A WebSocket
can disconnect during the handshake or while its queue is full. The page need
not poll first. Repeated calls are safe, even after the sandbox drops.
A handle cannot keep a session alive or cancel a replacement.

An inline host callback must still return before the broker can finish the
command. Use [bounded decision channels](@/docs/rust.md#host-approvals) for slow
guards and approvals. Check the destination before retrying an interrupted write.

## Embed the MCP server

`McpOptions::tools` picks the tools the client sees (default `Tools::default()`, the `core`
set; `Tools::parse("core,crawl")` or `Tools::all()`).

When embedding MCP, set `McpOptions.max_requests` to `Some(100)` and
`max_payload_bytes` to `Some(8 << 20)` for 100 requests and 8 MiB of payload.
Either option requires sandbox mode.

## Find out why a sandbox stopped

After a command fails, call `sandbox.stop_report()`. A recoverable error leaves
the report empty. A terminal failure preserves the first cause and session totals
for admitted requests and payload bytes. The report excludes URLs and error text.

```rust
if let Some(stop) = sandbox.stop_report() {
    eprintln!("{:?} after {} requests", stop.kind, stop.usage.requests);
    if stop.dispatch == pageon::StopDispatch::Unknown {
        eprintln!("Check the destination before sending another write.");
    }
}
```

Dispatch covers only the interrupted command. A new session cannot tell you
whether an earlier write succeeded.

For profiling, `renderer_id()` returns the renderer PID when available.
`process_id()` identifies the process procage waits for, which can be a helper
on Linux. For diagnostics, `control.signal_renderer(signal)` targets the
renderer alone and fails if the host cannot safely identify it.

## Renderer memory on Linux

Give each renderer and its preview forks one shared budget. The broker and other sandbox instances stay outside that budget. No memory ceiling is enabled by default.

```rust
use pageon::{RunMemoryLimit, Sandbox, SandboxOptions};

let options = SandboxOptions {
    program: Some("/usr/local/bin/pageon".into()),
    run_memory: Some(RunMemoryLimit {
        cgroup: "/sys/fs/cgroup/my-service/renderers".into(),
        mib: 512,
    }),
    ..Default::default()
};
let mut sandbox = Sandbox::new(env, options)?;
println!("{}", sandbox.receipt());
```

Replace the example paths with your binary and an empty cgroup v2 parent delegated to the service. Run the host in a separate subgroup under the same delegation. A relative path starts at the host’s cgroup. Procage enables the memory controller for child groups and disables swap for each run. The parent must allow both operations.

For embedded MCP, set `McpOptions::sandbox_options` with `lookahead: true` (without it `browser_lookahead` fails) and keep `sandbox` enabled. An unavailable limit fails startup. After a renderer error, `sandbox.memory_limit_reached()` reports whether the kernel ended this run for hitting its own limit. Check the effect of any interrupted write before retrying.

`cargo doc --open -p pageon` builds the API reference.
