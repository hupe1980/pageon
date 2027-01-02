import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { ActionError, Browser, ExpectationError, PageonError } from "../src/index.ts";
import { ref, site } from "./site.ts";

const { origin, seen } = await site();

test("open, read, act", async () => {
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  assert.match(tab.opened?.observation ?? "", /@page v1 "Shop"/);
  const view = await tab.observe();
  assert.match(view, /data:Product/);
  const bought = await tab.click(ref(view, '"Buy"'), { expect: 'see "In your basket"' });
  assert.match(`${bought}`, /click/);
  assert.match(bought.observation, /In your basket/);
  assert.equal(typeof bought.step, "number");
  assert.equal((await tab.click(ref(view, '"Nothing"'))).noEffect, true);
  assert.match((await tab.click(ref(view, '"Nothing"'), { how: "right" })).line, /right/);
  await assert.rejects(tab.click(ref(view, '"Nothing"'), { how: "twice" }), /double/);
  await tab.type(ref(view, '"Name"'), "Ada");
  const sent = await tab.press("Enter");
  assert.match(sent.navigated ?? "", /who=Ada/);
  assert.match(await tab.observe({ full: true }), /Hello Ada/);
  assert.match((await tab.back()).observation, /Lamps/);
  const left = await tab.act(["press Tab", `goto ${origin}`, "press Tab"]);
  assert.equal(left.stopped, "another page loaded");
  assert.deepEqual(left.notRun, ["press Tab"]);
  assert.match(await tab.reset(1), /Lamps/);
});

test("the size of the window", async () => {
  await using browser = new Browser({ local: origin, viewport: { width: 390, height: 844 } });
  const tab = await browser.open(origin);
  assert.match(tab.opened?.observation ?? "", / viewport:390x844 /);
  const size = async () => {
    const png = (await tab.screenshot()).data;
    return [png.readUInt32BE(16), png.readUInt32BE(20)];
  };
  assert.deepEqual(await size(), [390, 844]);
  await tab.resize(1000, 500);
  assert.deepEqual(await size(), [1000, 500]);
  await assert.rejects(tab.resize(0, 500), /1 to 16384 px/);
});

test("read a page", async () => {
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  assert.match(await tab.markdown({ links: true }), /\[e\d+\]: \S+\/lamp\/1/);
  assert.match(await tab.view("text"), /Desk lamp/);
  assert.match(await tab.find("Buy"), /button e\d+ "Buy"/);
  const data = await tab.data();
  assert.deepEqual(data.prices_not_shown, [999]);
  assert.equal(data.languages?.de, `${origin}/de`);
  const shot = await tab.screenshot({ marks: true });
  assert.equal(shot.data.subarray(1, 4).toString(), "PNG");
  assert.match(shot.legend ?? "", /Buy/);
  const button = ref(await tab.observe(), '"Buy"');
  const buy = await tab.screenshot({ ref: button, scale: 2 });
  const [x, y, width, height] = buy.area;
  assert.equal(buy.point(buy.width / 2, buy.height / 2), `${(x + width / 2).toFixed(1)},${(y + height / 2).toFixed(1)}`);
  const ahead = await tab.lookahead(`click ${button}`);
  assert.match(ahead.observation ?? "", /In your basket/);
  const failing = await tab.lookahead("click e999");
  assert.equal(failing.error?.kind, "unknown_ref");
  assert.doesNotMatch(await tab.observe({ full: true }), /In your basket/);
});

test("records have the types of the schema", async () => {
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  const lamps = await tab.extract({
    items: "article",
    fields: {
      name: "h2",
      price: { css: ".price", type: "number" },
      url: { css: "a", type: "url" },
      links: { css: "a", all: true },
      parts: { items: "a", fields: { text: ":scope" } },
    },
  });
  // The compiler knows these types: `npm run check` fails when they change.
  const price: number | null | undefined = lamps[0]?.price;
  const name: string | null | undefined = lamps[1]?.name;
  const links: string[] | undefined = lamps[0]?.links;
  const part: string | null | undefined = lamps[0]?.parts[0]?.text;
  // @ts-expect-error a price is no string
  const wrong: string | null | undefined = lamps[0]?.price;
  // @ts-expect-error there is no such field
  lamps[0]?.prise;
  assert.deepEqual([price, wrong, name, links, part], [1299, 1299, "Floor lamp", ["More"], "More"]);
  assert.equal(lamps[1]?.price, null);
  const page = await tab.extract({ fields: { title: "h1" } });
  const title: string | null = page.title;
  assert.equal(title, "Lamps");
});

test("failures say what to do", async () => {
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  await assert.rejects(tab.click("e999"), (e) => {
    assert(e instanceof ActionError && e instanceof PageonError);
    assert.equal(e.kind, "unknown_ref");
    assert(e.guidance && e.message.includes(e.guidance));
    return true;
  });
  const view = await tab.observe();
  await assert.rejects(tab.click(ref(view, '"Nothing"'), { expect: ['see "Sold out"'] }), (e) => {
    assert(e instanceof ExpectationError);
    assert.equal(e.checks[0]?.ok, false);
    return true;
  });
});

test("tabs, windows and calls at the same time", async () => {
  await using browser = new Browser({ local: origin });
  const [one, two] = await Promise.all([browser.newTab(origin), browser.newTab(`${origin}/lamp/1`)]);
  assert.notEqual(one, two);
  const [a, b] = await Promise.all([one.observe(), two.observe()]);
  assert.match(a, /"Shop"/);
  assert.match(b, /"Desk lamp"/);
  const clicked = await one.click(ref(a, '"Window"'));
  assert.equal(browser.tabs.at(-1)?.id, clicked.opened);
  assert.match(await browser.tabs.at(-1)!.observe(), /ünïcödé 灯/);
  await two.close();
  assert.deepEqual(browser.tabs.includes(two), false);
  await assert.rejects(two.observe(), { kind: "unknown_tab" });
});

test("a call that is given up leaves the next one its own reply", async () => {
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  const signal = AbortSignal.timeout(300);
  await assert.rejects(browser.open(`${origin}/slow`, { signal }), { name: "TimeoutError" });
  assert.equal((await browser.usage()).state, "active");
  const other = await browser.newTab(`${origin}/lamp/1`);
  assert.match(await other.observe(), /"Desk lamp"/);
  assert.match(await tab.observe({ full: true }), /@page/);
  await assert.rejects(tab.observe({ signal: AbortSignal.abort() }), { name: "AbortError" });
});

test("a large reply arrives whole", async () => {
  await using browser = new Browser({ local: origin, budget: 1_000_000 });
  const text = await (await browser.open(`${origin}/large`)).view("text");
  assert(text.length > 1_000_000 && !text.includes("\ufffd"), `${text.length}`);
});

test("the browser saves its state, and ends once", async () => {
  const directory = await mkdtemp(join(tmpdir(), "pageon-ts-"));
  try {
    const saveState = join(directory, "state.json");
    const browser = new Browser({ local: origin, saveState });
    await browser.open(origin);
    await browser.close();
    await browser.close();
    assert(JSON.parse(await readFile(saveState, "utf8")));
    await assert.rejects(browser.open(origin), /closed/);
    const unused = new Browser();
    await unused.close();
  } finally {
    await rm(directory, { recursive: true });
  }
});

test("a name keeps the state for the next browser", async () => {
  const before = process.env.XDG_DATA_HOME;
  process.env.XDG_DATA_HOME = await mkdtemp(join(tmpdir(), "pageon-ts-"));
  try {
    for (const said of [/new here/, /back again/]) {
      await using browser = new Browser({ local: origin, remember: "shop" });
      assert.match(await (await browser.open(`${origin}/again`)).observe({ full: true }), said);
    }
    const wrong = new Browser({ remember: "../shop" });
    await assert.rejects(wrong.open(origin), /remember/);
    await wrong.close();
  } finally {
    await rm(process.env.XDG_DATA_HOME, { recursive: true });
    if (before === undefined) delete process.env.XDG_DATA_HOME;
    else process.env.XDG_DATA_HOME = before;
  }
});

test("a wrong option is told by pageon", async () => {
  const browser = new Browser({ budget: -5 });
  await assert.rejects(browser.open(origin), /budget/);
  await browser.close();
});

test("an option that does not exist is refused", async () => {
  assert.throws(() => new Browser({ timout: "3s" } as object), /no option "timout"/);
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  const wrong = { timeout: 3 } as object;
  for (const call of [() => tab.click("e1", wrong), () => tab.markdown(wrong), () => tab.find("x", wrong)]) {
    await assert.rejects(call, { kind: "bad_arguments", message: /^unknown argument "timeout"; it takes / });
  }
  await assert.rejects(browser.newTab(origin, wrong), /unknown argument "timeout"/);
});

test("a name does for a ref", async () => {
  await using browser = new Browser({ local: origin });
  const tab = await browser.open(origin);
  assert.match(await tab.observe({ ref: "Save" }), /"Save"/);
  assert.equal((await tab.click("Invoice")).downloads.length, 1);
  await assert.rejects(tab.click("Invoices"), { kind: "no_such_name" });
});

test("a program that forgets to close the browser ends, and the browser with it", async () => {
  const program = `
    import { Browser } from "./src/index.ts";
    const browser = new Browser({ local: "${origin}" });
    const tab = await browser.open("${origin}");
    console.log((await tab.observe()).split("\\n")[0]);
    console.log((await import("node:child_process")).execSync("pgrep -P " + process.pid).toString());`;
  const run = promisify(execFile)(process.execPath, ["--input-type=module", "-e", program], { timeout: 20_000 });
  const [page, child] = (await run).stdout.trim().split("\n");
  assert.match(page!, /"Shop"/);
  const gone = () => {
    try {
      process.kill(Number(child), 0);
      return false;
    } catch {
      return true;
    }
  };
  for (let i = 0; i < 100 && !gone(); i++) await new Promise((r) => setTimeout(r, 50));
  assert(gone(), `process ${child} still runs`);
});

test("a session that reads only sends no write", async () => {
  await using browser = new Browser({ readOrigins: [origin], privateNetwork: "loopback" });
  assert.equal((await browser.permissions()).read_write_count, 0);
  const tab = await browser.open(origin);
  const { receipt } = await tab.click(ref(await tab.observe(), '"Save"'), { dialog: "accept" });
  assert.equal(receipt?.decision, "denied");
  assert.equal((await browser.receipt(receipt?.id ?? "")).requests?.length, 1);
  assert(!seen.includes("POST /save"));
});

test("a download is kept", async () => {
  const mine = await mkdtemp(join(tmpdir(), "pageon-ts-"));
  try {
    await using browser = new Browser({ local: origin, downloads: join(mine, "kept") });
    const tab = await browser.open(origin);
    const [file] = (await tab.click(ref(await tab.observe(), '"Invoice"'))).downloads;
    assert.deepEqual([file?.handle, file?.filename, file?.size], ["download:1", "invoice.pdf", 8]);
    assert.equal(await readFile(file?.path ?? "", "utf8"), "%PDF one");
    await browser.newTab(origin);
    assert.equal(await tab.save("download:1", mine), join(mine, "invoice.pdf"));
    assert.equal(await tab.save("download:1", mine), join(mine, "invoice (1).pdf"));
    const named = await tab.save("download:1", join(mine, "other.pdf"));
    assert.equal((await stat(named)).mode & 0o777, 0o600);
    await assert.rejects(tab.save("download:1", named), { code: "EEXIST" });
    await assert.rejects(tab.save("download:7", mine), /no download:7/);
    assert.deepEqual((await readdir(mine)).sort(), ["invoice (1).pdf", "invoice.pdf", "kept", "other.pdf"]);
  } finally {
    await rm(mine, { recursive: true });
  }
});
