import assert from "node:assert/strict";
import { test } from "node:test";
import { Browser } from "../src/index.ts";
import { ref, site } from "./site.ts";

const { origin, seen } = await site();

test("a model of any SDK drives the browser with its tools", async () => {
  await using browser = new Browser({ local: origin });
  const tools = await browser.tools();
  const call = (name: string, args: object) => tools.find((t) => t.name === name)!.execute(args);
  assert(tools.every((t) => t.description && t.inputSchema.type === "object"));
  assert(!tools.some((t) => t.name === "browser_screenshot"));

  const page = await call("browser_open", { url: origin });
  assert.match(await call("browser_click", { ref: ref(page, "Buy") }), /In your basket/);
  assert.match(await call("browser_click", { ref: "e999" }), /e999/); // a failure is text too
  assert.equal(browser.tabs.length, 1);
  assert.deepEqual((await browser.tools("browser_crawl")).map((t) => t.name), ["browser_crawl"]);
  await assert.rejects(browser.tools("nope"), /unknown tool or group/);
});

test("a tool writes only what the session may write", async () => {
  await using browser = new Browser({ readOrigins: [origin], privateNetwork: "loopback" });
  const tools = await browser.tools();
  const call = (name: string, args: object) => tools.find((t) => t.name === name)!.execute(args);
  const page = await call("browser_open", { url: origin });
  assert.match(await call("browser_click", { ref: ref(page, '"Save"') }), /refused|held|not granted/);
  assert(!seen.includes("POST /save"));
});
