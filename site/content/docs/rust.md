+++
title = "Rust API"
description = "Embed pageon in Rust. Open a tab, inspect controls, act by reference and choose how the browser handles network access and replay."
weight = 16
[extra]
seo_title = "Headless browser library for Rust and AI agents"
group = "Interfaces"
nav = "Rust API"
+++

The `pageon` crate embeds the headless browser engine in a Rust program: open tabs, read the agent view, act by ref, and choose the network, recording and sandbox.

```sh
cargo add pageon
```

## Sessions and tabs

Run this example from the pageon repository root. The checkout fixture is a trusted local file. `Session` runs in process. Use the [sandbox](@/docs/security.md#the-process-model) for untrusted pages.

```rust
use pageon::{Live, LoadOptions, Session};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = Session::new(Live::default());
    let page = "./bench/fixtures/pages/checkout.html";
    let mut tab = session.open(page, LoadOptions::default().for_target(page))?;
    println!("{}", tab.observe());
    println!("{}", tab.act("click e7".parse()?)?);
    Ok(())
}
```

A session holds cookies and storage across its tabs. `tab.screenshot(...)`, `tab.view(...)` and
`tab.observe_full()` give pixels and other views. The window is 1280×720: set `LoadOptions::viewport`
(`"390x844".parse()?`), or change it with `tab.act("resize 390x844".parse()?)`.

Web pages never load `file:` URLs, and opening one is off by default. For a file you name yourself, use `LoadOptions::default().for_target(path)`; never use it for a URL an agent picked. `robots: true` checks robots.txt for single pages.

## The environment

Every request, clock reading and random draw goes through one `Env`:

| `Env` | |
| --- | --- |
| `Live` | The network, with pageon's honest headers |
| `Recording::new(Live::default())` | The same, recorded to a JSON file |
| `Replay::load("ep.rec.json")` | Serves recorded responses offline |
| `Policy::new(env).read_write([...])?` | Origin sets, an approver and a guard |
| `Secrets::new(env).with("shop", Secret::value(...).origins([...]))` | The vault |
| `Converters::new(env, converter)` | [Programs](@/docs/documents.md#converters) that turn opened files into Markdown |

They compose: `Session::new(&Secrets::new(Policy::new(Live::default())...))`.

Every session keeps an HTTP cache (RFC 9111) in memory, partitioned by site as in Chrome. `Live::default().with_state_dir(dir)?` or `Config::state_dir` keeps one in `dir` across runs. `Response::cache` (`CacheUse::Fresh`, `Revalidated`) and the request list (`(cache)`, `(revalidated)`) say what came from it.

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
let stdin = std::io::BufReader::new(std::io::stdin());
pageon::mcp::serve_with(&config, Default::default(), stdin, std::io::stdout())?;
```

The agent's live writes need `.origin(...)` and `.approver(...)` or `.guard(...)`; [a page's own writes](@/docs/security.md#page-writes) before the agent acts are sent. `config.permissions()?` returns the grant counts. `Config::run_on` applies the live policy to caller-supplied environments. Direct `Policy::new` and raw `Config::network` are lower-level building blocks without these defaults: a `Policy` without origin sets lets everything through.

`check()` reports what is wrong and how to fix it; `run(|env| …)` runs any job over the stack
and redacts resolved secret values from recorded text. Keep the recording private. `Config::on_handoff(…)` calls your code when the agent needs a person, and `Config::extension(…)` adds [your own code](@/docs/handlers.md) for requests, actions, secrets and approvals too; `Config::plugin("mine")` adds a [plugin](@/docs/plugins.md). `Config::convert("audio/*=transcribe")` adds a [converter](@/docs/documents.md#converters). [mrun](https://github.com/hupe1980/mrun), a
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

## Filter requests

A filter is asked about each request that the origins allow, and can only refuse it. A closure is one:

```rust
let config = pageon::Config::new().filter(|r: &pageon::FilterRequest<'_>| {
    (r.kind == "image").then(|| "no images".to_owned())
});
```

`FilterRequest` has the method, the URL, the origin of the document that asks and what the request is for (`script`, `image`, `frame`, … as in the `requests` view). It has no headers or body, and secrets in the URL are handles. The reason you return stands in the network log. A filter that panics refuses. Implement `pageon::RequestFilter` for one that keeps state.

`Config::block(["easylist.txt"])` adds [ad block lists](@/docs/security.md#block-ads-and-trackers); `pageon::BlockList` is the same as a filter you can wrap. Filters run in your process, outside the sandbox, and apply to every way of running a `Config`.

## Host approvals

Use `approval_channel` when a person decides in a separate UI. The browser waits
for your timeout, at most ten minutes, and the time does not count for the command.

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
let config = Config::new().origin("https://shop.example").guard(guard);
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

`guard` replaces any previous guard. A program decides with `guard_command`. A full queue,
lost reply or timeout denies the request. `Verdict::Ask` requires a separate
approver. `Verdict::Allow` cannot expand the configured origins. Keep denial
reasons safe to show the agent.

## The sandbox

`Sandbox::new(env, SandboxOptions::default())` starts a caged content process; its tabs
(`RemoteTab`) have the same API, and the broker keeps the environment. `lookahead` forks the page
to try actions offline; it needs `SandboxOptions { lookahead: true, .. }`, since by default the cage
denies the content process fork (it starts and ends faster, and can start nothing). Call `sandbox.allow_live_lookahead(true)` before opening a tab only if you accept real read requests during previews.

Set limits before opening the first tab. This example gives each command five seconds
(the page works for half of it at most) and the sandbox 100 request attempts and 8 MiB of
payload across all tabs:

```rust
sandbox.set_command_timeout(std::time::Duration::from_secs(5));
sandbox.limit_requests(100);
sandbox.limit_payload_bytes(8 << 20);
let (id, _) = sandbox.open_tab("https://example.com", Default::default())?;
println!("{} requests, {} bytes", sandbox.requests_used(), sandbox.payload_bytes_used());
println!("{}", sandbox.observe_tab(id, false)?);
```

Calling either limit method again can only lower the limit. `set_work_budget` sets how long a
page may work on one command.

- `sandbox.usage()` reads limits and totals together: `pageon::Usage::Active(totals)`,
  `Stopped { totals, sandbox_stop }` or `Unavailable`.
- `payload_bytes_used()` excludes headers and protocol framing. Live streams can increase it
  between commands, before the next poll.
- `socket_bytes()` counts the bytes on every socket of the session, with headers, TLS records,
  control frames and read-ahead, but no packet headers or retransmissions. It sets no limit.

Custom synchronous environments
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

`McpOptions.downloads` keeps the files that pages download: `Some(Downloads::to(dir)?)`.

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

After a deadline, a memory limit or a crash, `sandbox.restart()` starts a new content process:
its tabs, storage and script-readable cookies are gone, and the budgets and what they have used
stay. After a cancelled session or a session limit it returns an error.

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

For embedded MCP, set it in `McpOptions::sandbox_options` and keep `sandbox` enabled. The page process may fork only when `McpOptions::tools` has `browser_lookahead`. An unavailable limit fails startup. After a renderer error, `sandbox.memory_limit_reached()` reports whether the kernel ended this run for hitting its own limit. Check the effect of any interrupted write before retrying.

`cargo doc --open -p pageon` builds the API reference.
