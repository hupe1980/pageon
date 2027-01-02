+++
title = "FAQ"
description = "Answers on pageon versus Playwright MCP and headless Chrome, site compatibility, login, CAPTCHAs, credentials, replay and platforms."
weight = 52
[extra]
group = "Reference"
seo_title = "pageon FAQ: Playwright MCP, Chrome, CAPTCHAs and replay"
+++

## How is pageon different from headless Chrome with Playwright MCP?

Playwright MCP controls a browser such as Chrome; pageon is a browser engine of its own, written in Rust with V8, with an MCP server built in. Choose Chrome when you need exact Chrome behavior. Use pageon for compact page views, checked actions, limits on what an agent can send, and offline replay. Playwright clients can use [supported CDP methods](@/docs/cdp.md).

## Does pageon need Chrome or Chromium?

No. pageon is its own engine, with V8 for JavaScript; the binary, the Python wheel or the npm package is all you install. `--profile chrome` presents one Chrome version on the network, but pages still run on pageon's engine ([identity](@/docs/identity.md#browser-compatibility)).

## How do I install pageon?

Run `brew install hupe1980/tap/pageon`, `pip install pageon` or `npm install pageon`. Each brings the browser. The [quick start](@/docs/quick-start.md) has the first steps.

## Which languages can I use?

[Python](@/docs/python.md), [TypeScript and JavaScript](@/docs/typescript.md) and [Rust](@/docs/rust.md) have packages. Any MCP client can use the [MCP server](@/docs/mcp.md), any shell the [CLI](@/docs/cli.md), and [Puppeteer and Playwright](@/docs/cdp.md) connect over CDP.

## Will my site work?

pageon runs forms, JavaScript apps, web components, WebSockets and service workers; sites that rely on WebGL or video playback can fail. Run `pageon fetch URL --dump errors`, then test the actions your agent needs. [Web platform support](@/docs/platform.md) has the details.

## Why does a page show no results or miss content?

The policy may have refused a request the page needs: look for `held:SITE` in the header of the view. [Grant the origins the page needs](@/docs/security.md#held). `missing:` names a script that did not load, and `empty:` says why a page shows nothing. Without these marks, check `pageon fetch URL --dump errors` for a missing web API.

## Can I stop an agent from submitting forms or buying things?

Yes, that is the default. Once the agent acts on a site, its writes are refused unless you grant the site with `--origin` and approve them with `--approve` or a [guard](@/docs/security.md#guard). Two cases remain: a page may send [its own writes](@/docs/security.md#page-writes) before the agent acts, and a site can act on a plain link (`GET`). To limit both, name the [origins](@/docs/security.md#origin-sets) of the task.

## Can an agent test my app on localhost?

Yes. Run `pageon open localhost:3000 --local`, or `pageon mcp --local localhost:3000` for an MCP client. The agent reaches [no other private address](@/docs/security.md#the-private-network). Add `--approve` to let it submit forms.

## Does the agent see closed menus and hidden text?

Yes. [The view](@/docs/views.md#collapsed-content) names what a closed menu holds, `button e1 "Products" collapsed {"Lamps"|"Chairs"|+9}`, and `find` looks into it. Markdown reads accordions and closed sections in place, marked as collapsed, and its last line counts what it left out. `--hidden` adds the rest after a mark.

## Can an agent use "Sign in with …" buttons?

Yes. The login window opens as [a tab](@/docs/mcp.md#popups-and-sign-in-windows), and the page that opened it gets its answer when the window closes. A person can [take over](@/docs/mcp.md#handing-over-to-a-person) for a second factor.

## Can pageon read PDFs and Word documents?

Yes. `pageon fetch FILE.pdf --dump markdown` gives headings, lists, tables and links in reading order, and `.docx` files work the same way. Scans need an OCR program of yours ([documents](@/docs/documents.md#converters)).

## What happens when a site refuses access?

pageon reports the [kind of refusal](@/docs/identity.md#handling-a-refusal) and does not work around it. For a challenge, ask a person to take over the live tab. robots.txt blocks a page only in a crawl or with `--robots respect`.

## Can my own app handle CAPTCHAs, approvals and secrets?

Yes. Pass [functions of yours](@/docs/handlers.md) in Python, TypeScript or Rust: pageon calls them when the agent needs a person, before a write leaves and when a secret is typed. Your app can also [embed the live view](@/docs/handlers.md#reach-the-live-view-from-outside).

## Does pageon respect robots.txt?

Yes, in crawls: they follow robots.txt unless you pass `--robots ignore`. Single pages do not check robots.txt, like a browser, unless you pass `--robots respect`. See [identity](@/docs/identity.md).

## Does pageon solve CAPTCHAs?

No. pageon reports a [challenge widget](@/docs/identity.md#challenge-widgets) as soon as a page shows one and hands the page to a person. The clearance cookie then lasts for the session and in saved state. Sites that admit signed agents can skip the challenge when you sign requests with [Web Bot Auth](@/docs/identity.md#signed-requests-web-bot-auth).

## How should I pass credentials?

Bind a [secret](@/docs/secrets.md) to its intended origin and pass its handle, such as `secret://shop`. The destination page receives the value. Only use credentials on sites you trust.

## Can an agent log in with my password manager?

Yes, through a [plugin](@/docs/plugins.md#secrets) that asks your vault for the login. The agent types a handle and never sees the password or the one-time code. `pageon plugin new vault --from vault` gives an example that reads a password-protected Bitwarden export.

## Can I extend pageon?

Yes. A [plugin](@/docs/plugins.md) is a folder of JavaScript that handles requests, pages, actions and secrets, or gives the agent tools of your own.

## What does replay reproduce?

[Replay](@/docs/replay.md) reproduces the session step by step from recorded responses, a virtual clock and recorded randomness, offline. It cannot undo a write already sent to a live site.

## Which platforms are supported?

pageon runs on Linux (x86_64 and arm64) and macOS 13 or later (Apple silicon). There is no Windows build.

## Is pageon free and open source?

Yes. It is licensed MIT OR Apache-2.0, and the source is on [GitHub](https://github.com/hupe1980/pageon).

## How do I contribute?

Clone [pageon](https://github.com/hupe1980/pageon) and run `cargo test --locked --workspace` from the repository root. See the [browser client tests](https://github.com/hupe1980/pageon/tree/main/conformance) for Puppeteer and Playwright coverage.
