// `pageon workflow export` writes a Playwright test; it runs, unchanged but for its import,
// against `pageon cdp` on a replayed shop, and fails at the check a broken page breaks.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { start, site, html, bin } from '../lib/helper.mjs';

const flow = {
  workflow: 1,
  start: 'https://shop.test/',
  params: [{ name: 'email', default: 'a@b.test' }],
  steps: [
    { do: 'type', target: { role: 'textbox', name: 'Email' }, text: '{{email}}' },
    { do: 'type', target: { role: 'textbox', name: 'Password' }, text: 'secret://shop' },
    {
      do: 'click', target: { role: 'button', name: 'Place order' }, expect: 'https://shop.test/orders',
      check: ['request POST /orders 2xx', 'see "order  CONFIRMED"', 'see heading "Order confirmed"', 'no "Error"', 'url /orders'],
    },
    { do: 'select', target: { role: 'combobox', name: 'Size' }, options: ['Large'] },
    { do: 'scroll', by: { page: 'down' } },
    { do: 'hover', target: { role: 'link', name: 'Help' } },
  ],
};

const shop = (thanks) => site([
  html('https://shop.test/', `<title>Shop</title>
    <form method=post action=/orders>
      <label>Email <input name=email></label>
      <label>Password <input name=pw type=password></label>
      <button>Place order</button>
    </form>`),
  html('https://shop.test/orders', `<title>Thanks</title><h1>${thanks}</h1>
    <label>Size <select><option>Small<option>Large</select></label>
    <div style="height:3000px"></div><a href=/help>Help</a>`, { method: 'POST', status: 201 }),
]);

/** Exports `flow`, imports it with the shim, returns its one test. */
async function exported() {
  const text = execFileSync(bin(), ['workflow', 'export', '-'], { input: JSON.stringify(flow) }).toString();
  assert.match(text, /^import \{ test, expect \} from "@playwright\/test";$/m);
  assert.doesNotMatch(text, /hunter2/);
  const dir = mkdtempSync(join(tmpdir(), 'pageon-export-'));
  // As TypeScript: Node strips types, so this also proves the file is valid TypeScript syntax.
  const file = join(dir, 'shop.spec.ts');
  const shim = pathToFileURL(new URL('../lib/exported.mjs', import.meta.url).pathname).href;
  writeFileSync(file, text.replace('from "@playwright/test"', `from "${shim}"`));
  const { tests } = await import(shim);
  tests.length = 0;
  await import(pathToFileURL(file).href);
  assert.equal(tests.length, 1);
  return tests[0];
}

let saved;
before(() => {
  saved = { ...process.env };
  process.env.PAGEON_SECRET_SHOP = 'hunter2';
});
after(() => { process.env = saved; });

test('the exported test passes on the site it was made on', async () => {
  const t = await exported();
  const s = await start(shop('Order confirmed'));
  try {
    const page = await s.context.newPage();
    await t.fn({ page });
  } finally {
    await s.stop();
  }
});

test('and fails at the check a changed page breaks', async () => {
  const t = await exported();
  const s = await start(shop('Something went wrong'));
  try {
    const page = await s.context.newPage();
    await assert.rejects(t.fn({ page }), /toContainText|order {2}CONFIRMED/i);
  } finally {
    await s.stop();
  }
});
