// A page's content security policy holds the page, not Playwright, until a CDP session bypasses it.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { start } from '../lib/helper.mjs';
import { policySite } from '../../lib/policy.mjs';

let s;
before(async () => { s = await start(policySite()); });
after(async () => s && s.stop());

const later = () => new Promise((ok) => setTimeout(() => ok([window.own(), Boolean(window.injected)])));

test('a strict policy holds the page and addScriptTag, until the client bypasses it', async () => {
  const page = await s.context.newPage();
  await page.goto('https://strict.test/');
  assert.equal(await page.evaluate("eval('40 + 2')"), 42);
  assert.equal(await page.getByRole('button', { name: 'Go' }).count(), 1);
  assert.deepEqual(await page.evaluate(later), ['EvalError', false]);
  await assert.rejects(page.addScriptTag({ content: 'window.tag = 1' }), /Content Security Policy/);
  const cdp = await s.context.newCDPSession(page);
  await cdp.send('Page.setBypassCSP', { enabled: true });
  await page.goto('https://strict.test/');
  assert.deepEqual(await page.evaluate(later), [2, true]);
  await page.addScriptTag({ content: 'window.tag = 1' });
  assert.equal(await page.evaluate(() => window.tag), 1);
});
