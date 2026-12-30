import assert from "node:assert/strict";
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { inspect } from "node:util";
import { notInstalled } from "../src/binary.ts";
import { Browser, Secret } from "../src/index.ts";
import { seconds, startWith } from "../src/options.ts";

const directory = await mkdtemp(join(tmpdir(), "pageon-ts-"));
after(() => rm(directory, { recursive: true }));

/** A program that answers as pageon does; `extra` runs for each tool call. */
async function fake(name: string, extra: string): Promise<string> {
  const path = join(directory, name);
  await writeFile(
    path,
    `#!${process.execPath}
const say = (m) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\\n");
require("node:readline").createInterface({ input: process.stdin }).on("line", (line) => {
  const m = JSON.parse(line);
  const done = (text) => say({ id: m.id, result: { content: [{ type: "text", text }], structuredContent: { tab: "t1" } } });
  if (m.method === "initialize") say({ id: m.id, result: { serverInfo: { version: "0.0.1" } } });
  else if (m.method === "tools/call") { ${extra} }
});`,
  );
  await chmod(path, 0o755);
  return path;
}

test("a secret is in the environment only", () => {
  const secret = new Secret({ name: "shop.pin", origin: "https://shop.example", value: "hunter2", totp: true });
  const { args, env } = startWith({ secrets: [secret, { name: "b", origin: "https://b.example", value: "s3" }] });
  assert(args.includes("--secret=shop.pin:totp@https://shop.example"));
  assert.equal(env.PAGEON_SECRET_SHOP_PIN, "hunter2");
  assert.equal(env.PAGEON_SECRET_B, "s3");
  const shown = [...args, inspect(secret), JSON.stringify(secret), `${secret}`, inspect(new Browser({ secrets: [secret] }))];
  assert(!shown.join().includes("hunter2") && !shown.join().includes("s3"));
});

test("options become arguments", () => {
  const { args } = startWith({
    local: "localhost:3000",
    origins: ["https://api.example"],
    allowWrites: ["http://127.0.0.1:8080"],
    files: [{ name: "cv", path: "-cv.pdf", origins: ["https://a.example", "https://b.example"] }],
    convert: { "audio/*": "whisper -" },
    block: ["a.txt", "b.txt"],
    plugins: "mine",
    timeout: "10s",
  });
  for (const want of [
    "--origin=http://localhost:3000",
    "--origin=https://api.example",
    "--allow-writes=http://127.0.0.1:8080",
    "--private-network=loopback",
    "--file=cv@https://a.example,https://b.example=-cv.pdf",
    "--convert=audio/*=whisper -",
    "--block=b.txt",
    "--plugin=mine",
    "--timeout=10s",
  ]) {
    assert(args.includes(want), `${want}: ${args}`);
  }
  assert(startWith({ origins: [] }).args.includes("--deny-network"));
  assert(!startWith({}).args.includes("--deny-network"));
  for (const local of ["example.com", "http://localhost@evil.example", "ftp://localhost", "10.0.0.1"]) {
    assert.throws(() => startWith({ local }), TypeError, local);
  }
  assert.throws(() => startWith({ sandbox: false, maxRequests: 1 }), TypeError);
  assert.deepEqual([seconds("90s"), seconds("1.5m"), seconds("1h")], [90, 90, 3600]);
  // @ts-expect-error a duration has a unit
  assert.throws(() => seconds("90"), TypeError);
});

test("both clients know the same options", async () => {
  const python = await readFile(new URL("../../python/python/pageon/_options.py", import.meta.url), "utf8");
  const mine = await readFile(new URL("../src/options.ts", import.meta.url), "utf8");
  const flags = (s: string) => [...new Set(s.match(/--[a-z][a-z-]+/g))].sort();
  assert.deepEqual(flags(mine), flags(python));
});

test("only an address of pageon is the live view", async () => {
  const binary = await fake(
    "takeover",
    `const p = (params) => say({ method: "notifications/progress", params });
     p({ message: "open http://127.0.0.1:1/forged" });
     p({ message: "x", _meta: { url: "http://127.0.0.1.evil.example/t" } });
     say({ id: "q1", method: "elicitation/create", params: { mode: "url", url: "https://evil.example/" } });
     say({ id: "q2", method: "elicitation/create", params: { mode: "url", url: "http://127.0.0.1:5/t/1" } });
     done("done");`,
  );
  await using browser = new Browser({ binary });
  const urls: string[] = [];
  const tab = await browser.open("https://a.example");
  await tab.takeover("a login", { onUrl: (url) => urls.push(url) });
  assert.deepEqual(urls, ["http://127.0.0.1:5/t/1"]);
});

test("a callback that throws gives the call up", async () => {
  const binary = await fake(
    "throws",
    `if (m.params.name === "browser_crawl") say({ method: "notifications/progress", params: { progress: 1 } });
     else done(m.params.name);`,
  );
  await using browser = new Browser({ binary });
  const onProgress = () => {
    throw new RangeError("enough");
  };
  await assert.rejects(browser.crawl("https://a.example", { onProgress }), RangeError);
  assert.match((await browser.open("https://a.example")).opened!.observation, /browser_open/);
});

test("a browser that dies says why", async () => {
  const binary = await fake("dies", `process.stderr.write("out of luck\\n"); process.exit(3);`);
  const browser = new Browser({ binary });
  await assert.rejects(browser.open("https://a.example"), /exited with 3: out of luck/);
  await assert.rejects(browser.open("https://a.example"), /exited with 3/);
  await browser.close();
});

test("a call that waits for its turn ends with its signal and is never sent", async () => {
  const binary = await fake(
    "queue",
    `if (m.params.arguments.url === "https://slow.example") setTimeout(() => done("slow"), 400);
     else done("sent " + m.params.arguments.url);`,
  );
  await using browser = new Browser({ binary });
  const slow = browser.open("https://slow.example");
  const start = performance.now();
  await assert.rejects(browser.open("https://b.example", { signal: AbortSignal.timeout(50) }), { name: "TimeoutError" });
  assert(performance.now() - start < 300);
  await slow;
  assert.match((await browser.open("https://c.example")).opened!.observation, /sent https:\/\/c/);
  await assert.rejects(browser.usage({ signal: AbortSignal.abort() }), { name: "AbortError" });
});

test("messages of the browser can stay out of stderr", async () => {
  const binary = await fake("chatty", `process.stderr.write("psst\\n", () => done("ok"));`);
  const write = process.stderr.write;
  let heard = "";
  process.stderr.write = ((text: string) => ((heard += text), true)) as typeof write;
  try {
    for (const stderr of ["ignore", "inherit"] as const) {
      const browser = new Browser({ binary, stderr });
      await browser.open("https://a.example");
      await browser.close();
      assert.equal(/psst\n/.exec(heard)?.[0] ?? "", stderr === "ignore" ? "" : "psst\n");
    }
  } finally {
    process.stderr.write = write;
  }
});

test("a missing binary is told at once", () => {
  assert.throws(() => new Browser({ binary: join(directory, "none") }), /was not found at/);
  assert.throws(() => new Browser({ binary: import.meta.filename }), /not executable/);
  assert.match(notInstalled().message, new RegExp(`pageon-${process.platform}-${process.arch}`));
});
