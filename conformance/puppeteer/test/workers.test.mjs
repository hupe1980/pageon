// A site's service worker answers Puppeteer's page, and `setBypassServiceWorker` goes past it.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { bidi, start } from '../lib/helper.mjs';
import { workerSite } from '../../lib/workers.mjs';

let s, page;
before(async () => {
  s = await start(workerSite());
  page = await s.browser.newPage();
});
after(async () => s && s.stop());

const shown = () => page.evaluate(() => document.body.textContent.trim());

test('a worker answers the page until the client bypasses it', async () => {
  await page.goto('https://worker.test/');
  await page.waitForFunction(() => navigator.serviceWorker.controller);
  await page.goto('https://worker.test/made');
  assert.equal(await shown(), 'by the worker');
  if (bidi) return; // BiDi has no command for it.
  await page.setBypassServiceWorker(true);
  await page.goto('https://worker.test/');
  await page.goto('https://worker.test/made');
  assert.equal(await shown(), 'by the site');
});
