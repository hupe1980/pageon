<div align="center">

# pageon

pageon is a Rust browser engine for AI agents. Use MCP, Python or the CLI to inspect controls, verify actions and replay sessions offline.

[📖 Documentation](https://hupe1980.github.io/pageon/docs/) ·
[🚀 Quick start](https://hupe1980.github.io/pageon/docs/quick-start/) ·
[🔌 MCP](https://hupe1980.github.io/pageon/docs/mcp/) ·
[🐍 Python](https://hupe1980.github.io/pageon/docs/python/) ·
[🎭 Puppeteer & Playwright](https://hupe1980.github.io/pageon/docs/cdp/)

[![CI](https://github.com/hupe1980/pageon/actions/workflows/ci.yml/badge.svg)](https://github.com/hupe1980/pageon/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#-license)

</div>

```text
$ pageon click e7
ok click e7 · settled idle after 0 ms v1→v2
@diff v1→v2
~ radio e7 "Express" checked focused
~ radio e8 "Standard"
step 1
```

## ✨ Why pageon

- **Read compact views.** Keep visible controls and article headings in a small token budget. Regional counts show which links and controls were left out. See [benchmark results](#-numbers) for task success and token counts.
- **Verify actions.** Check navigation, dialogs and requests against expectations such as `request POST /orders 2xx`.
- **Limit access.** Sandbox pages, restrict origins, use secret handles and require approval for writes.
- **Reproduce failures.** Inspect script locations with `pageon view errors`, then replay a recording offline.
- **Audit a site.** Find unnamed controls and covered targets with `pageon audit URL`.

## 🚀 Quick start

Build from source on Linux x86_64/arm64 or macOS arm64 using the pinned Rust toolchain.

```sh
# From the repository root
cargo build --locked --release -p pageon
export PATH="$PWD/target/release:$PATH"
```

Try the included checkout offline. The page lists Express shipping as `radio e7 "Express"`. Clicking it produces the diff above. File access is limited to this session.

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
pageon bench https://example.com --json > before.json
pageon bench https://example.com --against before.json          # compare offline replays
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

Search with `pageon find "product 7"`. Results matching all words appear first, and numbers match exactly. If two sections have an Edit button, use [`pageon find Edit --under Shipping`](https://hupe1980.github.io/pageon/docs/views/#finding-elements) to narrow the results.

For a trusted development server, [`--local`](https://hupe1980.github.io/pageon/docs/security/#the-private-network) limits requests to the app’s scheme, host and port. Other ports and external sites stay blocked.

**👀 Watch and approve.** `--approve` (on `pageon open` and `pageon mcp`) serves a page that shows
each step and asks before a write leaves:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/static/img/viewer-approval-dark.png">
  <img src="site/static/img/viewer-approval-light.png" alt="The pageon viewer asking whether to send a POST carrying a secret, after the agent clicked Pay" width="720">
</picture>

**MCP** for Claude Code, Claude Desktop, Cursor or any MCP host (stdio, or Streamable HTTP with
`--http`; MCP `2026-07-28` and the earlier revisions):

```sh
claude mcp add pageon -- pageon mcp
PAGEON_SECRET_SHOP=… claude mcp add shop -- pageon mcp \
  --origin https://shop.example --secret shop@https://shop.example
```

**🐍 Python 3.11+** — [Platform wheels](https://hupe1980.github.io/pageon/docs/python/#install) include the matching browser. From a checkout, keep the compiled binary on `PATH` and run `python -m pip install ./bindings/python`.

From the repository root, try the same offline checkout in Python.

```python
from pageon import Browser

with Browser(allow_files=True) as browser:
    tab = browser.open("./bench/fixtures/pages/checkout.html")
    print(tab.opened.observation)
    print(tab.click("e7").observation)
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
    let mut tab = session.open("./bench/fixtures/pages/checkout.html", LoadOptions::default())?;
    println!("{}", tab.observe());
    println!("{}", tab.act("click e7".parse()?)?);
    Ok(())
}
```

**🤝 Claude's and OpenAI's browser tools** run on pageon: declare its definition, hand it the
model's calls ([details](https://hupe1980.github.io/pageon/docs/toolsets/)).

```python
ts = browser.toolset("browser_toolset_20260801")   # or "computer_toolset_20260801", "computer"
r = client.messages.create(model="claude-opus-5-5", tools=[ts.definition], messages=messages, max_tokens=16000)
messages += [{"role": "assistant", "content": r.content}, {"role": "user", "content": ts.run(r.content)}]
```

**🧩 Embedded**: `pageon::Config` gives a Rust program the CLI's exact session (origins,
secrets, files, recording), and `pageon::mcp::serve_with` serves it.
[mrun](https://github.com/hupe1980/mrun) ships pageon this way (`mrun mcp serve browser`).

**🏋️ BrowserGym and AgentLab** run on pageon with one line:
`pageon.browsergym.register(replace=True)`.

### When a site asks for a person

On exit 6, inspect `refusal.kind`. For a challenge, ask the operator before running `pageon takeover "Review challenge"` in the same session. Check the result with `pageon observe`. [Recovery guide](https://hupe1980.github.io/pageon/docs/identity/).

## 📊 Numbers

In the November 2026 MiniWoB++ study, pageon 0.0.1 full views succeeded in **160 of 375 episodes (42.7%)**.
Playwright MCP snapshots succeeded in 148 (39.5%). The difference was inconclusive.

Qwen3.5-9B ran 125 tasks on three seeds per format at temperature 0 with a 4,000-token o200k budget.
All formats used the same six commands through BrowserGym.

| pageon vs | Task success | 95 % CI | Tokens on real pages |
| --- | --- | --- | --- |
| Playwright MCP snapshot | +3.2 points | [−3.2, +9.9] | 0.27× |
| BrowserGym AXTree | +8.3 points | [+1.9, +14.9] | 0.16× |
| browser-use 1.0 | +18.7 points | [+12.8, +24.8] | 1.02× |

Token ratios are medians across 11 separate, untruncated page snapshots. These results cover observation formats with one model. See the [benchmark methods](https://hupe1980.github.io/pageon/docs/benchmarks/) and [local test runner](bench/README.md).

For drag and point-selection experiments, use the [spatial benchmark mode](bench/README.md#spatial-actions). Every format gets the same budgeted pixel centers and, on supported charts, a `plot X Y` action using visible axis values.

## Compatibility and security

Build the binary and bindings from the same checkout. The default [sandbox](https://hupe1980.github.io/pageon/docs/security/#the-process-model) keeps network requests in the broker. If the page process exits, start a new session. APIs and recordings can change.
Check [web platform support](https://hupe1980.github.io/pageon/docs/platform/) and the
[security boundaries](crates/pageon/THREAT_MODEL.md) before running against a live site.
[Report vulnerabilities privately](SECURITY.md).

## 🧱 Workspace

| Rust crate | |
| --- | --- |
| [`pageon`](crates/pageon) | The engine, the CLI, the sandbox and policy, the MCP, CDP and BiDi servers |
| [`pageon-agent`](crates/pageon-agent) | The agent views: refs, quoting, budgets, diffs |
| [`pageon-js`](crates/pageon-js) | V8, DOM bindings generated from WebIDL, the event loop on a virtual clock |
| [`pageon-style`](crates/pageon-style) | CSS styling with Stylo, directly on pageon's document |
| [`pageon-layout`](crates/pageon-layout) | Layout with bundled fonts, hit-testing, paint |
| [`pageon-ax`](crates/pageon-ax) | The accessibility tree (HTML-AAM, ARIA, AccName) |
| [`pageon-net`](crates/pageon-net) | Fetch, CORS, cookies, storage, the egress policy |
| [`pageon-dom`](crates/pageon-dom) | The document model and HTML parsing |
| [`pageon-env`](crates/pageon-env) | Network, clock and randomness: live, recorded or replayed |

The Python package `pageon`, with the BrowserGym backend, lives in
[`bindings/python`](bindings/python).

```sh
cargo test --workspace                              # offline: the engine, views and servers
cd conformance/puppeteer && npm ci && node --test   # Puppeteer against `pageon cdp`
```

## 📄 License

Licensed under either of the [MIT license](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option. Third-party material is listed in
[THIRD_PARTY.md](THIRD_PARTY.md).
