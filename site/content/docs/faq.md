+++
title = "FAQ"
description = "Answers on pageon versus Playwright MCP and headless Chrome, site compatibility, login, CAPTCHAs, credentials, replay, Playwright tests and platforms."
weight = 52
[extra]
group = "Reference"
seo_title = "pageon FAQ: Playwright MCP, Chrome, CAPTCHAs and replay"
+++

## How is pageon different from headless Chrome with Playwright MCP?

Playwright MCP controls a browser such as Chrome. pageon runs its own Rust engine with V8 and provides an MCP server. Choose Chrome when you need exact Chrome behavior. Use pageon for compact control lists, action checks and offline replay. Playwright clients can use [supported CDP methods](@/docs/cdp.md).

## Does pageon need Chrome or Chromium?

No. pageon is its own engine, with V8 for JavaScript; the binary or the Python wheel is all you install. `--profile chrome` presents one Chrome version on the network, but pages still run on pageon's engine ([identity](@/docs/identity.md#browser-compatibility)).

## Can I turn an agent's run into a Playwright test?

Yes. Record the session, compile it into a [workflow](@/docs/workflows.md) and export it: `pageon workflow compile ep.json | pageon workflow export - -o task.spec.ts`. The test runs in Chromium, Firefox and WebKit.

## Will my site work?

Start with `pageon fetch URL --dump errors` and test the actions your agent needs. pageon supports forms, JavaScript apps, web components and WebSockets. Sites that rely on service workers, WebGL or video playback can fail. Check [web platform support](@/docs/platform.md) for details.

## Can an agent test my app on localhost?

Yes. Run `pageon open localhost:3000 --local`, or `pageon mcp --local localhost:3000` for an MCP client. The agent can read and write there and reaches [no other private address](@/docs/security.md#the-private-network).

## Does the agent see closed menus and hidden text?

Yes. [The view](@/docs/views.md#collapsed-content) names what a closed menu holds, `button e1 "Products" collapsed {"Lamps"|"Chairs"|+9}`, and `find` looks into it. Markdown reads accordions and closed sections in place, marked as collapsed, and its last line counts what it left out. `--hidden` adds the rest after a mark.

## Can an agent use "Sign in with …" buttons?

Yes. The login window opens as [a tab](@/docs/mcp.md#popups-and-sign-in-windows), and the page that opened it gets its answer when the window closes. A person can [take over](@/docs/mcp.md#handing-over-to-a-person) for a second factor.

## What happens when a site refuses access?

Inspect the [refusal kind](@/docs/identity.md#handling-a-refusal). For a challenge, ask a person to take over the live tab. robots.txt blocks a page only in a crawl or with `--robots respect`.

## Does pageon respect robots.txt?

Crawls do by default; `--robots ignore` turns it off. Single pages do not check robots.txt, like a browser, unless you pass `--robots respect`. See [identity](@/docs/identity.md).

## Does pageon solve CAPTCHAs?

No. It reports a [challenge widget](@/docs/identity.md#challenge-widgets) as soon as a page shows one, refuses the agent's own input to it, and hands the page to a person, who clears it once; the clearance cookie then lasts for the session and in saved state. Signing requests with Web Bot Auth lets sites that admit signed agents skip the challenge.

## How should I pass credentials?

Bind a [secret](@/docs/secrets.md) to its intended origin and pass its handle, such as `secret://shop`. The destination page receives the value. Only use credentials on sites you trust.

## What does replay reproduce?

[Replay](@/docs/replay.md) uses recorded responses, a virtual clock and seeded randomness. It cannot undo a write already sent to a live site.

## Which platforms are supported?

pageon runs on Linux (x86_64 and arm64) and macOS 13 or later (Apple silicon).

## How do I contribute?

Clone [pageon](https://github.com/hupe1980/pageon) and run `cargo test --locked --workspace` from the repository root. See the [browser client tests](https://github.com/hupe1980/pageon/tree/main/conformance) for Puppeteer and Playwright coverage.
