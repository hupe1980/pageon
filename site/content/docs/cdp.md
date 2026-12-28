+++
title = "Puppeteer & Playwright"
description = "Run existing Puppeteer and Playwright code on pageon over the Chrome DevTools Protocol: locators, clicks, drags, uploads and screenshots, in a sandbox."
weight = 14
[extra]
seo_title = "Run Puppeteer and Playwright without Chrome over CDP"
group = "Interfaces"
nav = "Puppeteer & Playwright"
+++

`pageon cdp` serves the Chrome DevTools Protocol on loopback, so existing Puppeteer and Playwright code drives pageon instead of Chrome. Pages run in pageon’s
sandbox. Tested with Puppeteer Core 26.3.0 (CDP and [WebDriver BiDi](@/docs/bidi.md)) and Playwright
Core 1.66.1 (CDP).

```sh
pageon cdp --port 9222
# DevTools listening on ws://127.0.0.1:9222/devtools/browser/<secret>
# WebDriver BiDi listening on ws://127.0.0.1:9222/session/<secret>
```

The URLs carry a secret that changes on every run: only a client that was given the URL can
connect, not any process on the machine. Any other path answers 404. Clients that discover the
endpoint over HTTP (Puppeteer's `browserURL`, Playwright's `connectOverCDP('http://…')`) need
`pageon cdp --discovery`, which serves `/json/version` and `/json/list`; use it only on a host
without untrusted local users. `--allow-origin '*'` prints a warning: it lets any web page
open in a browser drive pageon.

To identify the JavaScript engine, read `jsVersion` from `Browser.getVersion`. With discovery enabled, `/json/version` returns the same value in `V8-Version`.

## Puppeteer

```js
import puppeteer from 'puppeteer-core';

// PAGEON_URL: the ws:// URL `pageon cdp` printed
const browser = await puppeteer.connect({ browserWSEndpoint: process.env.PAGEON_URL });
const page = await browser.newPage();
await page.goto('https://example.com');
await page.waitForSelector('.late');            // virtual time: a 5 s timer resolves at once
await page.click('#buy');
await page.screenshot({ path: 'page.png', fullPage: true });

const cdp = await page.createCDPSession();
const { observation } = await cdp.send('Pageon.observe');   // the agent view, with refs
await cdp.send('Pageon.act', { action: 'click e12' });
const { data } = await cdp.send('Pageon.screenshot', { marks: true });
```

## Playwright

```js
import { chromium } from 'playwright';

const browser = await chromium.connectOverCDP(process.env.PAGEON_URL);
const page = await browser.contexts()[0].newPage();
await page.goto('https://shop.example/checkout');
await page.getByLabel('Email').fill('ann@example.com');
await page.frameLocator('#payment').getByLabel('Card').fill('4242 4242 4242 4242');
```

## Which Puppeteer and Playwright features work

| Area | Supported |
| --- | --- |
| Pages | Targets, same- and cross-origin frames, navigation (also of one frame) and history |
| Scripts | Evaluate and handles, init scripts, isolated worlds |
| Finding | Selectors, locators and auto-waiting |
| Input | Trusted clicks, typing, drags (with Chrome's drag interception), file inputs |
| State and events | Cookies, request, response, console and error events |
| Screenshots | PNG and JPEG: viewport, full page, clip, elements |
| Page policy | Holds the page and `addScriptTag`, not `evaluate`. Off for documents loaded after `setBypassCSP`; Playwright sends `Page.setBypassCSP` in a CDP session, as its `bypassCSP` option needs a new context |
| Window | `setViewport`, `setViewportSize`: width and height. The pixel ratio stays 1, and `isMobile` and `hasTouch` change nothing |

Methods pageon lacks fail at once with what to use instead, for example request interception
(use `--origin` or a recorded session).

Single-page apps that route with the History API
send `Page.navigatedWithinDocument` (BiDi: `browsingContext.historyUpdated`), so `page.url()`,
`waitForURL` and `goBack` work as in Chrome.

Isolated worlds are real, as in Chrome: Puppeteer's and Playwright's utility worlds run in their
own JavaScript context over the same document. A page that redefines `Array.prototype.map`,
`getBoundingClientRect` or `getComputedStyle` cannot falsify what locators, `isVisible` or
`waitForSelector` compute. Objects never cross worlds.

Init scripts run as in Chrome: `Page.addScriptToEvaluateOnNewDocument` (Puppeteer's
`evaluateOnNewDocument`, Playwright's `addInitScript`) runs in every new document of the page,
frames included, before the page's own scripts; with `worldName` it runs in that isolated world
instead. Scripts last as long as the page and are never recorded or replayed.

Page tools (WebMCP) are listed and run through Chrome's `WebMCP` domain (Puppeteer's
`page.webmcp`), tools registered with `window.toolManager` and with the legacy
`document.modelContext.registerTool` alike; `annotations.debugging` is reported as the page set
it. See [WebMCP](@/docs/webmcp.md#for-automation-clients).

## How timers and waits behave

Pages run on a virtual clock. While the client awaits a promise, the page's time runs ahead to
the next due task, so a 5-second timer resolves immediately. A client that polls sees time pass
as the wall clock does.

## Rules of the endpoint

- Loopback only, with `Host` and `Origin` checks; `--allow-origin` admits a browser origin.
- One client at a time; the server exits when it disconnects or calls `Browser.close`.
- Reads are allowed by default, except to the private network; `--local localhost:3000` grants one development server.
- Until the client acts on a site or sets cookies or init scripts, its pages may send [their own writes](@/docs/security.md#page-writes). After that, a write needs both `--origin` and a trusted [guard](@/docs/security.md#guard).
