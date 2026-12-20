+++
title = "Rust API"
description = "Embed pageon in Rust. Open a tab, inspect controls, act by reference and choose how the browser handles network access and replay."
weight = 15
[extra]
seo_title = "Rust API: embed the browser engine"
group = "Interfaces"
nav = "Rust API"
+++

Add the engine as a local dependency in your application’s `Cargo.toml`.

```toml
[dependencies]
pageon = { path = "../pageon/crates/pageon" } # adjust to your local checkout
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
does. Origins that come from users are checked with `pageon::check_origin`.

## The environment

Every request, clock reading and random draw goes through one `Env`:

| `Env` | |
| --- | --- |
| `Live` | The network, with pageon's honest headers |
| `Recording::new(Live::default())` | The same, recorded to a JSON file |
| `Replay::load("ep.rec.json")` | Serves recorded responses offline |
| `Policy::new(env).read_write([...])` | Origin sets, an approver and a guard |
| `Secrets::new(env).with("shop", Secret::value(...).origins([...]))` | The vault |

They compose: `Session::new(&Secrets::new(Policy::new(Live::default())...))`.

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

`check()` reports what is wrong and how to fix it; `run(|env| …)` runs any job over the stack
and saves the recording with every secret redacted. [mrun](https://github.com/hupe1980/mrun), a
runner for local models, embeds pageon this way and serves it as `mrun mcp serve browser`.

What pageon defends against, and every known gap, is in
[`pageon::threat_model`](https://docs.rs/pageon/latest/pageon/threat_model/).

## The sandbox

`Sandbox::new(env, SandboxOptions::default())` starts a caged content process; its tabs
(`RemoteTab`) have the same API, and the broker keeps the environment. `lookahead` forks the page
to try actions.

`cargo doc --open -p pageon` builds the API reference.
