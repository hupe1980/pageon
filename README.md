<div align="center">

# pageon

pageon is a headless browser engine written in Rust for AI agents. It gives a model compact, token-budgeted page views with stable element refs, runs actions in a sandbox with approvals, crawls sites to Markdown and replays sessions offline. Drive it over MCP, the CLI, Python, TypeScript or Rust, or connect Puppeteer and Playwright.

[📖 Documentation](https://hupe1980.github.io/pageon/docs/) ·
[🚀 Quick start](https://hupe1980.github.io/pageon/docs/quick-start/) ·
[🔌 MCP](https://hupe1980.github.io/pageon/docs/mcp/) ·
[🐍 Python](https://hupe1980.github.io/pageon/docs/python/) ·
[🟦 TypeScript](https://hupe1980.github.io/pageon/docs/typescript/) ·
[🎭 Puppeteer & Playwright](https://hupe1980.github.io/pageon/docs/cdp/)

[![CI](https://github.com/hupe1980/pageon/actions/workflows/ci.yml/badge.svg)](https://github.com/hupe1980/pageon/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#-license)

</div>

```text
$ pageon -s demo click e7
ok click e7 v1→v2
@diff v1→v2
~ radio e7 "Express" checked focused
~ radio e8 "Standard"
step 1
```

## ✨ Why pageon

- **Read compact views.** Set a token budget, see which regions lost controls and use `find` to search beyond the view. Clickable cards, table rows and the shapes of an SVG chart or map have refs too.
- **Know what a click opens.** A closed menu names what it holds, and `find` looks into it. What a view leaves out or the policy held back is said.
- **Verify actions.** Check `request POST /orders 2xx` and inspect the [write receipt](https://hupe1980.github.io/pageon/docs/actions/#write-receipts) before repeating an interrupted action.
- **Keep the right target.** A ref follows its element when rows move. When the element is replaced, the agent [selects again](https://hupe1980.github.io/pageon/docs/views/#refs).
- **Turn a solved task into a test.** A session compiles into a [workflow](https://hupe1980.github.io/pageon/docs/workflows/) that reruns without a model; `pageon workflow export` writes it as a Playwright test for CI.
- **Limit access.** Sandbox pages, restrict origins, use secret handles and require approval for writes.
- **Bound browser work.** Set [session limits on requests and data](https://hupe1980.github.io/pageon/docs/security/#sandbox-limits).
- **Reproduce failures.** Inspect script locations with `pageon view errors`, then [replay a recording offline](https://hupe1980.github.io/pageon/docs/replay/). Replay checks request order, body bytes, selected headers and the originating frame.
- **Audit a site.** Find unnamed controls and covered targets with `pageon audit URL`.
- **Read pages and documents as Markdown.** `pageon fetch URL --dump markdown` reads a page, a PDF or a Word file; `--whole-page` also reads what loads or shows only in view, and the last line names what was left out. Tagged and multi-column PDFs keep their reading order ([documents](https://hupe1980.github.io/pageon/docs/documents/)).
- **Crawl a site politely.** `pageon crawl URL` saves a site as Markdown files, most relevant pages first with `--query`, within robots.txt by default. A recrawl reports what changed; `--warc` keeps a web archive ([crawl](https://hupe1980.github.io/pageon/docs/crawl/)).
- **Extract structured data.** `pageon extract SCHEMA` turns repeated items into typed JSON records with CSS selectors, no model call; `ref` fields stay clickable. `view data` returns metadata, JSON-LD and microdata ([extract](https://hupe1980.github.io/pageon/docs/extract/)).
- **Extend it.** A [plugin](https://hupe1980.github.io/pageon/docs/plugins/) is a folder of JavaScript that handles requests, pages, actions and secrets, or gives the agent tools of your own.

## 🚀 Quick start

Install the CLI with `brew install hupe1980/tap/pageon` or download a [release binary](https://github.com/hupe1980/pageon/releases/latest) for Linux (x86_64 or ARM64) or macOS 13 and later (Apple silicon). `pip install pageon` and `npm install pageon` bring the browser too, and `npx -y pageon mcp` starts the MCP server without an install.

To build from source, run these commands from the repository root with the pinned Rust toolchain.

```sh
cargo build --locked --release -p pageon
export PATH="$PWD/target/release:$PATH"
```

From the repository root, try the included checkout offline. The page lists Express shipping as `radio e7 "Express"`. Clicking it produces the diff above. File access is limited to this session.

```sh
pageon -s demo open ./bench/fixtures/pages/checkout.html --allow-files
pageon -s demo click e7
pageon -s demo view
pageon -s demo close
```

Add `--json` to `fetch` or a session command for structured output. Check `ok` first. On failure, read `error.kind`, `error.message` and `error.guidance`. HTTP errors exit with code 4 and site refusals with code 6.

Read the main content with `pageon view markdown`. For `[Guide][e7]`, run `pageon click e7` in the same session. Add `--links` to the view command to include destinations.

Use `pageon view console` to inspect logs and exceptions. See the [CLI guide](https://hupe1980.github.io/pageon/docs/cli/) for sessions, dialogs and error recovery.

For public pages, try these commands.

```sh
pageon fetch https://example.com --dump ax                      # what an agent sees
pageon fetch https://example.com --act "click e1" --dump ax     # act, then look again
pageon fetch https://example.com --screenshot page.png --marks  # pixels, labelled with refs
pageon audit https://example.com                                # how ready is it for agents?
```

## 🔌 Connect your agent

**🐚 The shell**, for coding agents (Claude Code, Codex, Copilot) and scripts: a named session
stays open between commands.

```sh
pageon skill --install                         # teaches the agent: .claude/skills/pageon/SKILL.md
pageon open localhost:3000 --local
pageon click e5                                # what happened, then what changed
pageon find "sign in"
pageon close
```

Search the entire page, including controls omitted from the first view. On the 1,000-product fixture, the top two results are the Product 777 link and its Add to cart button.

```sh
pageon -s catalog open ./bench/fixtures/pages/long-list.html --allow-files
pageon -s catalog find "Product 777"
pageon -s catalog close
```

Numbers match exactly. To distinguish controls with the same name, [search under a heading](https://hupe1980.github.io/pageon/docs/views/#finding-elements) with `pageon find Edit --under Shipping`.

For a trusted development server, [`--local`](https://hupe1980.github.io/pageon/docs/security/#the-private-network) limits requests to the app’s scheme, host and port; add `--read-origin` for a CDN it needs. Other ports and external sites stay blocked.

**👀 Watch and approve.** `pageon mcp --approve=client` asks in your MCP client's own dialog before a write leaves. `--approve` (on `pageon open` and `pageon mcp`) serves a page that shows each step and asks there:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/static/img/viewer-approval-dark.png">
  <img src="site/static/img/viewer-approval-light.png" alt="The pageon viewer asking whether to send a POST carrying a secret, after the agent clicked Pay" width="720">
</picture>

**MCP** — Register pageon with Claude Code over stdio.

```sh
claude mcp add pageon -- pageon mcp
```

It lists 24 tools (2.7k tokens); `--tools read` lists 6 for agents that only read, `--tools all` adds workflows and crawls. See the [MCP guide](https://hupe1980.github.io/pageon/docs/mcp/#tools) for other clients and HTTP transport.
For credentials, [configure secret handles](https://hupe1980.github.io/pageon/docs/secrets/) in the environment that launches the server.

**🐍 Python 3.11+** — Install with `python -m pip install pageon`. [Platform wheels](https://hupe1980.github.io/pageon/docs/python/#install) include the matching browser.

From the repository root, try the same offline checkout in Python.

```python
from pageon import Browser

with Browser(allow_files=True) as browser:
    tab = browser.open("./bench/fixtures/pages/checkout.html")
    print(tab.opened.observation)
    print(tab.click("e7").observation)
```

**🟦 TypeScript** — Install with `npm install pageon` (Node 24+). [The package](https://hupe1980.github.io/pageon/docs/typescript/) brings the browser for macOS (Apple silicon) and Linux, and the types of extracted records follow from the schema.

```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://example.com");
const { title } = await tab.extract({ fields: { title: "h1" } }); // string | null
```

**🎭 Puppeteer and Playwright** can connect over [CDP](https://hupe1980.github.io/pageon/docs/cdp/). See the [WebDriver BiDi guide](https://hupe1980.github.io/pageon/docs/bidi/) for supported commands.

```sh
pageon cdp --port 9222
# DevTools listening on ws://127.0.0.1:9222/devtools/browser/<secret>
# WebDriver BiDi listening on ws://127.0.0.1:9222/session/<secret>
```

```js
const browser = await puppeteer.connect({ browserWSEndpoint: cdpUrl });   // the printed URLs
const pw = await chromium.connectOverCDP(cdpUrl);
const bidi = await puppeteer.connect({ browserWSEndpoint: bidiUrl, protocol: 'webDriverBiDi' });
```

Keep the printed URLs private. Anyone with the URL can connect to that session.

**🦀 Rust.** Run this [in-process example](https://hupe1980.github.io/pageon/docs/rust/) on the trusted checkout fixture from the repository root.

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

**🧰 Any SDK.** `browser.tools()` in Python and TypeScript gives a model the browser as tools with a name, a description, a JSON Schema and a function.

**🤝 Claude's and OpenAI's browser tools** run on pageon: declare its definition, hand it the
model's calls ([details](https://hupe1980.github.io/pageon/docs/toolsets/)).

```python
ts = browser.toolset("browser_toolset_20260801")   # or "computer_toolset_20260801", "computer"
r = client.messages.create(model="claude-opus-5-6", tools=[ts.definition], messages=messages, max_tokens=16000)
messages += [{"role": "assistant", "content": r.content}, {"role": "user", "content": ts.run(r.content)}]
```

### Limit requests and payloads

```sh
pageon mcp --max-requests 100 --max-payload-bytes 8388608
```

This gives the session 100 requests and 8 MiB of payload. The same flags work on `pageon open`. In Python, use `Browser(max_requests=100, max_payload_bytes=8 << 20)`. [Check usage and stop reports](https://hupe1980.github.io/pageon/docs/security/#sandbox-limits) before retrying a write.

To open pages without ads, name a list: `pageon fetch URL --block easylist.txt` ([block ads and trackers](https://hupe1980.github.io/pageon/docs/security/#block-ads-and-trackers)).

### Embed pageon

- In **Rust**, configure origins, secrets and files with `pageon::Config`. The [embedding guide](https://hupe1980.github.io/pageon/docs/rust/) covers approvals, cancellation and session limits.
- For **BrowserGym and AgentLab**, [register the adapter](https://hupe1980.github.io/pageon/docs/browsergym/) with `pageon.browsergym.register(replace=True)`.

### When a site asks for a person

On exit 6, inspect `refusal.kind`. For a challenge, ask the operator before running `pageon takeover "Review challenge"` in the same session. CAPTCHA widgets on ordinary pages show as `challenge:` in the view; the agent's own input never reaches them, and after Done pageon reports whether the person cleared it. Check the result with `pageon observe`. [Recovery guide](https://hupe1980.github.io/pageon/docs/identity/).

## Measure your workload

Use [`pageon bench`](https://hupe1980.github.io/pageon/docs/benchmarks/) to compare startup time, memory and token counts on the same recorded page. Keep its reports private: they include URLs and local paths. The [bench guide](bench/README.md) covers [sandbox startup](bench/README.md#measure-sandbox-startup), [text-view profiling](bench/README.md#profile-a-text-view) and [tokens per success](bench/README.md#read-the-report) for agent studies.

Layout and screenshots use [bundled fonts](crates/pageon-layout/fonts/README.md), so text metrics match across hosts. [Box positions are checked against Chromium](crates/pageon-layout/README.md#accuracy).

## Compatibility and security

An agent can read public sites and write to none until you allow it (requests a page sends by itself before the agent acts on its site still leave). For a write, grant the destination and choose who approves it. For example, `pageon open https://shop.example --origin https://shop.example --approve` asks in the viewer. On your own test server, `--allow-writes http://localhost:3000` sends them without asking. Use `pageon tabs list --json` to check the session’s permissions.

Build the binary and bindings from the same checkout. The default [sandbox](https://hupe1980.github.io/pageon/docs/security/#the-process-model) keeps network requests in the broker. If a page's process ends, the next `open` starts a new one. APIs and recordings can change.
Check [web platform support](https://hupe1980.github.io/pageon/docs/platform/) and the
[security boundaries](crates/pageon/THREAT_MODEL.md) before running against a live site.
[Report vulnerabilities privately](SECURITY.md).

## 🧱 Workspace

| Rust crate | |
| --- | --- |
| [`pageon`](crates/pageon) | The engine, the CLI, the sandbox and policy, the MCP, CDP and BiDi servers |
| [`pageon-agent`](crates/pageon-agent) | Agent views, stable refs, budgets, diffs and [frame coordinates](crates/pageon-agent/README.md#inspect-a-capture-in-rust) |
| [`pageon-js`](crates/pageon-js) | V8, DOM bindings generated from WebIDL, the event loop on a virtual clock |
| [`pageon-style`](crates/pageon-style) | CSS styling with Stylo, directly on pageon's document |
| [`pageon-layout`](crates/pageon-layout) | Layout, CSS snapshot readers, hit testing and paint with bundled fonts. [Check geometry against Chromium](crates/pageon-layout/README.md#accuracy). |
| [`pageon-pdf`](crates/pageon-pdf) | PDF reading: content streams, fonts to Unicode, tagged reading order, columns, hidden text |
| [`pageon-ax`](crates/pageon-ax) | Accessibility trees, roles and names, including standalone document title lookup |
| [`pageon-net`](crates/pageon-net) | Fetch, CORS, cookies, storage, the egress policy |
| [`pageon-dom`](crates/pageon-dom) | The document model and HTML parsing |
| [`pageon-env`](crates/pageon-env) | Network, clock and randomness: live, recorded or replayed |
| [`pageon-transport`](crates/pageon-transport) | Dialing, TLS, HTTP/1.1 and HTTP/2, proxies and pooling, as pageon's agent or with Chrome's fingerprint |

The Python package, with the BrowserGym backend, lives in [`bindings/python`](bindings/python), the
TypeScript package in [`bindings/typescript`](bindings/typescript).

```sh
cargo test --locked --workspace
cd conformance/puppeteer && npm ci && node --test   # Puppeteer against `pageon cdp`
```

## 📄 License

Licensed under either of the [MIT license](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option. Third-party material is listed in
[THIRD_PARTY.md](THIRD_PARTY.md).
