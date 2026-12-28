# pageon for TypeScript

pageon is a sandboxed headless browser for AI agents. From TypeScript or JavaScript, open a page, read a compact token-budgeted view with stable element refs, act on a control and extract typed records.

```sh
npm install pageon
```

It brings the browser for macOS (Apple silicon) and Linux (x86-64 or ARM64, glibc 2.35+), has no other dependencies and runs no install script. It needs Node 24 or newer.

```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://example.com");
console.log(await tab.observe()); // what an agent reads, each control with a ref: link e1 "Learn more"
console.log((await tab.click("e1")).observation); // the page after the click
```

By default the agent can read any public site, and its writes are refused. To let it submit a form, name the site and approve the writes: `new Browser({ origins: ["https://shop.example"], approve: true })`. Pages may send [their own writes](https://hupe1980.github.io/pageon/docs/security/#page-writes) before the agent acts.

To let a model drive the browser, hand `await browser.tools()` to your SDK. For MCP clients, `npx -y pageon mcp` is the server.

[TypeScript guide](https://hupe1980.github.io/pageon/docs/typescript/) · [Security model](https://hupe1980.github.io/pageon/docs/security/) · [Project](https://github.com/hupe1980/pageon)

## Develop

```sh
npm ci
npm run check                                       # types, also of the tests
PAGEON_BIN=../../target/debug/pageon npm test
```
