+++
title = "TypeScript"
description = "Automate a sandboxed browser from TypeScript or JavaScript: read compact page views, act by ref, and extract records whose types follow from the schema."
weight = 13
[extra]
seo_title = "TypeScript browser automation library for AI agents"
group = "Interfaces"
+++

The `pageon` package for Node 24 and newer runs `pageon mcp` as a child process behind a typed API. It has no dependencies.

## Install

```sh
npm install pageon
```

On macOS (Apple silicon) and Linux (x86-64 or ARM64, glibc 2.35+) this brings the browser too, the build for your platform, without an install script. `npx pageon` runs it as the [CLI](@/docs/cli.md).

From a checkout, build both parts:

```sh
cargo build --locked --release -p pageon
export PATH="$PWD/target/release:$PATH"
(cd bindings/typescript && npm ci && npm pack)
npm install ./bindings/typescript/pageon-*.tgz
```

`new Browser()` checks `binary`, `PAGEON_BIN`, the installed package and then `PATH`. A different version of the binary gives a warning.

## Start here

```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://example.com");
console.log(await tab.observe()); // what an agent reads, each control with a ref: link e1 "Learn more"
console.log((await tab.click("e1")).observation); // the page after the click
```

`tab.observe()` returns the page as an agent reads it, within a token budget, and later only what changed. Actions take a ref and return an `Outcome`; an action that fails throws an `ActionError`.

`await using` ends the session with the block. Without it, call `await browser.close()`. The browser also ends with the program.

## Records from a page

The types of the records follow from the schema:

```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://shop.example/lamps");
const lamps = await tab.extract({
  items: "article",
  fields: {
    name: "h2",
    price: { css: ".price", type: "number" },
    add: { css: "button", type: "ref" },
  },
});
for (const { name, price, add } of lamps) {
  console.log(name, price?.toFixed(2)); // string | null, number | null
  if (price !== null && add !== null) console.log(`${await tab.click(add)}`);
}
```

Each value may be `null`, because a page may lack it. Without `items` you get one record of the page. The [schema](@/docs/extract.md#extract-with-a-schema) is the same everywhere. Write it in the call, or declare it with `as const satisfies Schema` to keep its types.

## Sign in and buy

```ts
import { ActionError, Browser } from "pageon";

const shop = "https://shop.example";
await using browser = new Browser({ origins: [shop], secrets: [{ name: "shop", origin: shop }], approve: true });
const tab = await browser.open(`${shop}/login`);
console.log(browser.viewerUrl); // a person approves the writes here
await tab.type("e3", "ada");
const out = await tab.type("e4", "secret://shop", { submit: true, expect: "url /account" });
console.log(`${out}`); // ok type e4 … · navigated to …/account
try {
  await tab.click("e99");
} catch (error) {
  if (error instanceof ActionError) console.log(error.kind, error.guidance); // unknown_ref, use a ref …
}
```

The value of a [secret](@/docs/secrets.md) comes from `PAGEON_SECRET_SHOP` or `value`, and reaches the browser through its environment.

## Calls

- **One at a time per browser.** Calls that overlap wait for their turn; use several browsers to work in parallel. A callback (`onUrl`, `onProgress`, `confirm`) runs during a call and must not wait for another call of the same browser.
- **Give one up with `signal`.** Every call takes an `AbortSignal`. A call that waits for its turn is then never sent; an action that began may still finish in the page: call `tab.observe()` before you act again.

```ts
const news = await browser.newTab("https://example.com", { signal: AbortSignal.timeout(5_000) });
```

## Browser options

`new Browser({...})` takes the options of [`pageon mcp`](@/docs/cli.md) in camel case, repeatable ones as lists: `origins`, `readOrigins`, `secrets`, `crossSiteWrites`, `saveState`. For an app on this machine, use `local: "localhost:3000"`. Durations have a unit: `timeout: "10s"`. `stderr: "ignore"` keeps the browser's messages out of yours. `on: { … }` takes [functions of yours](@/docs/handlers.md) for requests, actions, secrets, approvals and handoffs.

## Tab

| Method | Returns |
| --- | --- |
| `observe({ full, detail })` · `observe({ ref })` · `find(query, { under })` | [The agent view](@/docs/views.md), and controls that match |
| `markdown({ from, links, wholePage, hidden })` · `view("text", { from })` | The page as Markdown or text, in [parts](@/docs/views.md#long-pages) when it is long; also `"requests"`, `"errors"` and `"console"` |
| `data()` · `extract(schema)` | [Metadata and structured data](@/docs/extract.md), and records |
| `act(steps)` | Up to 16 steps [in one call](@/docs/actions.md#several-steps-in-one-call): an `Outcome` with `stopped` and `notRun` |
| `click` · `type` · `press` · `select` · `paste` · `hover` · `drag` · `scroll` · `upload` · `wait` · `back` · `forward` | An `Outcome`: `line`, `observation`, `navigated`, `noEffect`, `briefly` (messages that came and went), `opened`, `closed`, `downloads`, `step`, `refusal`, `challenge`, `receipt`. A failed `expect` throws an `ExpectationError` with `checks` |
| `save("download:1", path)` | Writes a [download](@/docs/actions.md#files) to a folder (the current one by default) or a new file; its path |
| `resize(width, height)` | Gives the window [another size](@/docs/actions.md#window-size). `viewport: { width, height }` in the options is the size at the start |
| `screenshot({ marks, fullPage, mask, format, ref, region, scale })` | A [`Screenshot`](@/docs/screenshots.md) with `data` and `save(path)`; `point(x, y)` is what to click |
| `reset(step)` · `lookahead(actions)` | The page at [an earlier step](@/docs/time.md), and [what actions would do](@/docs/lookahead.md) |
| `callTool(name, args)` | The result of [a tool the page declares](@/docs/webmcp.md) |
| `workflowSave()` · `workflowRun(workflow, params)` · `playwrightTest()` | [Workflows](@/docs/workflows.md), and the session as a Playwright test |
| `takeover(reason, { onUrl })` | The page after a person took over. A [`handoff` handler](@/docs/handlers.md) gets the link, or `onUrl` |

`browser` also has `newTab`, `tabs`, `crawl`, `map`, `usage`, `permissions` and `receipt`. Objects from pageon, such as a receipt, keep the names of its JSON output (`request_count`).

## Tools for any SDK

`browser.tools()` gives a model the browser, whatever SDK runs it. Each tool has a `name`, a `description`, the JSON Schema of its input and `execute`, which returns the text for the model, also when an action failed. With the AI SDK:

```ts
import { dynamicTool, jsonSchema } from "ai";
import { Browser } from "pageon";

await using browser = new Browser();
const tools = Object.fromEntries(
  (await browser.tools()).map((t) => [
    t.name,
    dynamicTool({
      description: t.description,
      inputSchema: jsonSchema(t.inputSchema),
      execute: (args, { abortSignal }) => t.execute(args, abortSignal && { signal: abortSignal }),
    }),
  ]),
);
```

`browser.tools("core,workflow")` takes the [groups of `--tools`](@/docs/mcp.md#tools) or single names. The screenshot tool is left out, because its reply is an image: use `tab.screenshot()`.

## Claude's and OpenAI's tools

```ts
const tools = await browser.toolset("browser_toolset_20260801");
const reply = await client.messages.create({ model, max_tokens: 4096, tools: [tools.definition], messages });
messages.push({ role: "assistant", content: reply.content });
messages.push({ role: "user", content: await tools.run(reply.content) });
```

`tools.run(blocks, { confirm })` asks you before each call that may write. See [Claude & OpenAI tools](@/docs/toolsets.md). A framework with an MCP client can also start [`pageon mcp`](@/docs/mcp.md) itself.
