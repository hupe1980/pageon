# pageon for TypeScript

pageon is a sandboxed headless browser for AI agents. From TypeScript or JavaScript, open a page, read a compact token-budgeted view with stable element refs, act on a control and extract typed records.

```sh
npm install https://github.com/hupe1980/pageon/releases/latest/download/pageon-typescript.tgz
```

The package needs Node 22.18 or newer and [the pageon binary](https://hupe1980.github.io/pageon/docs/quick-start/) on `PATH`, or its path in `PAGEON_BIN`. It has no dependencies.

```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://example.com");
console.log(await tab.observe()); // what an agent reads, each control with a ref: link e1 "Learn more"
console.log((await tab.click("e1")).observation); // the page after the click
```

[Documentation](https://hupe1980.github.io/pageon/docs/typescript/)

## Develop

```sh
npm ci
npm run check                                       # types, also of the tests
PAGEON_BIN=../../target/debug/pageon npm test
```
