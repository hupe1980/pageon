# pageon for TypeScript

pageon is a sandboxed headless browser for AI agents. From TypeScript or JavaScript, open a page, read a compact token-budgeted view with stable element refs, act on a control and extract typed records.

```sh
npm install pageon
```

The package needs Node 24 or newer and [the pageon binary](https://hupe1980.github.io/pageon/docs/quick-start/) on `PATH`, or its path in `PAGEON_BIN`. It has no dependencies.

```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://example.com");
console.log(await tab.observe()); // what an agent reads, each control with a ref: link e1 "Learn more"
console.log((await tab.click("e1")).observation); // the page after the click
```

By default the agent can read any public site, and its writes are refused. To let it submit a form, name the site and approve the writes: `new Browser({ origins: ["https://shop.example"], approve: true })`. Pages may send [their own writes](https://hupe1980.github.io/pageon/docs/security/#page-writes) before the agent acts.

[TypeScript guide](https://hupe1980.github.io/pageon/docs/typescript/) · [Security model](https://hupe1980.github.io/pageon/docs/security/) · [Project](https://github.com/hupe1980/pageon)

## Develop

```sh
npm ci
npm run check                                       # types, also of the tests
PAGEON_BIN=../../target/debug/pageon npm test
```
