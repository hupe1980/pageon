+++
title = "FAQ"
description = "Compare pageon with Playwright MCP, check site compatibility and learn how to handle login, challenges and offline replay."
weight = 52
[extra]
group = "Reference"
seo_title = "Browser compatibility, security and replay FAQ"
+++

## How is pageon different from headless Chrome with Playwright MCP?

pageon has its own browser engine. Agents receive a compact view with element references, can check action results and can replay recorded requests offline. Playwright clients can connect over [CDP](@/docs/cdp.md).

In the [observation study](@/docs/benchmarks.md), pageon used 27% as many tokens as Playwright MCP on the real-page corpus. The separate MiniWoB++ success comparison was inconclusive.

## Will my site work?

Start with `pageon fetch URL --dump errors` and test the actions your agent needs. pageon supports forms, JavaScript apps, web components and WebSockets. Sites that rely on service workers or canvas readback can fail. Check [web platform support](@/docs/platform.md) for details.

## What happens when a site refuses access?

Inspect the [refusal kind](@/docs/identity.md#handling-a-refusal). For a challenge, ask a person to take over the live tab. pageon respects robots.txt by default.

## How should I pass credentials?

Bind a [secret](@/docs/secrets.md) to its intended origin and pass its handle, such as `secret://shop`. The destination page receives the value. Only use credentials on sites you trust.

## What does replay reproduce?

[Replay](@/docs/replay.md) uses recorded responses, a virtual clock and seeded randomness. It cannot undo a write already sent to a live site.

## Which platforms are supported?

pageon runs on Linux (x86_64 and arm64) and macOS (Apple silicon).

## How do I contribute?

Clone [pageon](https://github.com/hupe1980/pageon) and run `cargo test --locked --workspace` from the repository root. See the [browser client tests](https://github.com/hupe1980/pageon/tree/main/conformance) for Puppeteer and Playwright coverage.
