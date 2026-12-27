+++
title = "Quick start"
description = "Install the pageon CLI, select Express shipping on a sample checkout and verify the result offline. Then connect your agent over MCP."
weight = 1
[extra]
seo_title = "Quick start: install pageon and connect your agent"
group = "Start"
+++

Install pageon, act on a sample page offline, then connect your agent over MCP. pageon runs on Linux (x86_64 or arm64) and macOS 13 or later (Apple silicon).

## Install the CLI

Use Homebrew or download the [binary for your platform](https://github.com/hupe1980/pageon/releases/latest). For Python, [install the bundled wheel](@/docs/python.md#install). For TypeScript, [add the npm package](@/docs/typescript.md#install).

```sh
brew install hupe1980/tap/pageon
pageon --version
```

## Build from source

Clone [pageon](https://github.com/hupe1980/pageon) and run these commands from the repository root with Rust installed through rustup.

```sh
cargo build --locked --release -p pageon
export PATH="$PWD/target/release:$PATH"
pageon --version
```

## Verify a checkout offline

From the [repository](https://github.com/hupe1980/pageon) root, open the included checkout page. The agent view lists controls by role, reference and accessible name. For example, `radio e7 "Express"` means you can select Express by clicking `e7`.

```sh
pageon -s demo open ./bench/fixtures/pages/checkout.html --allow-files
```

Use the Express reference from your output. The named session `demo` keeps the tab open between commands.

```sh
pageon -s demo click e7
```

The reply holds a diff: only what changed between the two views.

```text
@diff v1→v2
~ radio e7 "Express" checked focused
~ radio e8 "Standard"
```

Inspect the full view and close the session when you’re done.

```sh
pageon -s demo view
pageon -s demo close
```

## Connect your agent

For Claude Code, register the [MCP server](@/docs/mcp.md) from a shell where `pageon --version` works.

```sh
claude mcp add pageon -- pageon mcp
```

| Interface | Start here |
| --- | --- |
| Shell | [Open a session and act on a control](@/docs/cli.md#sessions) |
| MCP | [Configure Claude Code, Claude Desktop or Cursor](@/docs/mcp.md) |
| Python | [Python](@/docs/python.md): `pageon.Browser` |
| TypeScript, JavaScript | [TypeScript](@/docs/typescript.md): `Browser` from `pageon` |
| Puppeteer or Playwright | [Puppeteer & Playwright](@/docs/cdp.md): `pageon cdp` |
| WebDriver BiDi | [WebDriver BiDi](@/docs/bidi.md): `ws://127.0.0.1:9222/session/<secret>` |
| BrowserGym or AgentLab | [BrowserGym](@/docs/browsergym.md): `pageon.browsergym.register(replace=True)` |
| Rust | [Rust API](@/docs/rust.md): `pageon::Session` |

## Keep it safe

Pages run in a [sandbox](@/docs/security.md) by default. Before you point an agent at a site that matters, read the security model.
Limit the origins (`--origin https://shop.example`), keep credentials in the vault
(`--secret shop@https://shop.example`), and let a person or a [guard](@/docs/security.md#guard)
decide about writes.
