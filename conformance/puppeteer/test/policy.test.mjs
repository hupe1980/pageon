// A page's content security policy holds the page, not Puppeteer, and `setBypassCSP` drops it.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { bidi, start } from '../lib/helper.mjs';
import { policySite } from '../../lib/policy.mjs';

let s, page;
before(async () => {
  s = await start(policySite());
  page = await s.browser.newPage();
});
after(async () => s && s.stop());

const later = () => new Promise((ok) => setTimeout(() => ok([window.own(), Boolean(window.injected)])));

test('a strict policy holds the page only, until the client bypasses it', async () => {
  await page.goto('https://strict.test/');
  assert.equal(await page.evaluate("eval('40 + 2')"), 42);
  assert.deepEqual(await page.evaluate(later), ['EvalError', false]);
  if (bidi) return; // BiDi has no command for it.
  await page.setBypassCSP(true);
  await page.goto('https://strict.test/');
  assert.deepEqual(await page.evaluate(later), [2, true]);
});
