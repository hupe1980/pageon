import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { after, test } from "node:test";
import { Desk } from "../src/handlers.ts";
import { ActionError, type ApproveEvent, Browser, type Handlers } from "../src/index.ts";
import { ref } from "./site.ts";

const PAGE = `<title>Shop</title><main><h1>Shop</h1><p id=a></p><p id=b></p>
<input id=k type=password aria-label=Key><p id=out></p><button>Pay now</button>
<button onclick="fetch('/order', {method: 'POST', body: 'n=1'})
  .then(() => out.textContent = 'sent', () => out.textContent = 'held')">Order</button></main><script>
const get = (url, to) => fetch(url).then((r) => r.text())
  .then((t) => to.textContent = t, () => to.textContent = 'refused');
get('/blocked', a); get('/plain', b);
k.oninput = () => out.textContent = k.value === 'sesame 7&' ? 'right' : 'wrong';</script>`;

let seen: string[] = [];
const server = createServer((request, response) => {
  seen.push(`${request.method} ${request.url} ${request.headers["x-team"] ?? ""}`.trim());
  const page = request.url === "/";
  response.writeHead(200, { "content-type": page ? "text/html" : "text/plain" }).end(page ? PAGE : "served");
});
await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
after(() => {
  server.closeAllConnections();
  server.close();
});
const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

/** What the page of the live view does for a person who presses Done. */
async function pressDone(link: string): Promise<void> {
  const { key } = (await (await fetch(`${link}/claim`, { method: "POST" })).json()) as { key: string };
  await fetch(`${link}/done`, { method: "POST", headers: { authorization: `Bearer ${key}` } });
}

test("every event reaches a function", async () => {
  seen = [];
  const kinds: string[] = [];
  const on: Handlers = {
    request: [
      { urls: ["http://127.0.0.1/blocked"], handler: () => ({ block: "not needed" }) },
      { types: ["document"], handler: () => ({ headers: { "x-team": "blue" } }) },
    ],
    response: {
      contentTypes: ["text/plain"],
      handler: async (_, response) =>
        new Response((await response.text()).toUpperCase(), { headers: { "content-type": "text/plain" } }),
    },
    page: ({ title, text }) => ({ note: `${title} pays: ${text.includes("Pay now")}` }),
    action: ({ kind, target }) => {
      kinds.push(kind);
      if (target?.includes("Pay now")) return { deny: "people pay here" };
    },
    secret: ({ name, origin: of }) => (name === "key" && of === origin ? "sesame 7&" : undefined),
  };
  await using browser = new Browser({ local: origin, on });
  const tab = await browser.open(origin);
  assert.deepEqual(tab.opened!.notes, ['note from extension app: "Shop pays: true"']);
  let view = await tab.observe({ full: true });
  assert(view.includes("refused") && view.includes("SERVED"), view);
  await assert.rejects(tab.click(ref(view, '"Pay now"')), /the extension app says "people pay here"/);
  await tab.type(ref(view, '"Key"'), "secret://app/key");
  view = await tab.observe({ full: true });
  assert(view.includes("right") && !view.includes("sesame"), view);
  assert(seen.includes("GET / blue") && !seen.some((s) => s.includes("blocked")), `${seen}`);
  assert(kinds.includes("click"), `${kinds}`);
});

test("a write and an action wait for a yes", async () => {
  for (const [yes, sent] of [[true, true], [false, false], [undefined, false]] as const) {
    seen = [];
    const asked: ApproveEvent[] = [];
    const approve = (what: ApproveEvent) => {
      asked.push(what);
      return yes;
    };
    {
      await using browser = new Browser({ local: origin, origins: [origin], on: { approve } });
      const tab = await browser.open(origin);
      await tab.click(ref(await tab.observe(), '"Order"'));
    }
    assert.equal(seen.includes("POST /order"), sent, `${seen}`);
    assert.deepEqual(asked.map((a) => [a.method, a.url]), [["POST", `${origin}/order`]]);
  }
  const action = () => ({ ask: true }) as const;
  await using browser = new Browser({ local: origin, on: { action, approve: () => false } });
  const tab = await browser.open(origin);
  await assert.rejects(tab.click(ref(await tab.observe(), '"Order"')), /nobody gave it/);
});

test("what fails refuses and tells no value", async (t) => {
  const told = t.mock.method(console, "error", () => {});
  const secret = () => {
    throw new RangeError("sesame 7&");
  };
  await using browser = new Browser({ local: origin, on: { secret } });
  const tab = await browser.open(origin);
  const typed = tab.type(ref(await tab.observe(), '"Key"'), "secret://app/x");
  await assert.rejects(typed, (e) => e instanceof ActionError && !e.message.includes("sesame"));
  assert.match(String(told.mock.calls[0]?.arguments[0]), /sesame/);
});

test("a handoff goes to the user", async () => {
  type On = NonNullable<Handlers["handoff"]>;
  const over: string[] = [];
  const good: On[] = [
    () => ({ done: true }),
    async (handoff, signal) => {
      assert.deepEqual([handoff.reason, handoff.url, handoff.challenges], ["sign in", `${origin}/`, []]);
      signal.addEventListener("abort", () => over.push("over"));
      await pressDone(handoff.link);
      await new Promise((resolve) => signal.addEventListener("abort", resolve));
    },
  ];
  for (const handoff of good) {
    await using browser = new Browser({ local: origin, on: { handoff } });
    const links: string[] = [];
    const out = await (await browser.open(origin)).takeover("sign in", { onUrl: (url) => links.push(url) });
    assert(out.line.startsWith("ok takeover"), out.line);
    assert.deepEqual(links, []);
  }
  assert.deepEqual(over, ["over"]);
  await using browser = new Browser({ local: origin, on: { handoff: () => ({ refuse: "the office is closed" }) } });
  const refused = (await browser.open(origin)).takeover("sign in");
  await assert.rejects(refused, (e) => e instanceof ActionError && e.kind === "declined" && /office is closed/.test(e.message));
});

test("an answer that Response would not make reaches a handler", async () => {
  const desk = new Desk({ response: (_, r) => new Response(`${r.status} ${r.headers.get("x-a")}`) });
  const response = { status: 999, headers: [["x-a", "1"], ["x-a", "\u20ac"]], body: "" };
  const { result } = await desk.answer({ handler: 0, input: {}, response }, new AbortController().signal);
  assert.equal(Buffer.from(result.response.body, "base64").toString(), "999 1, ?");
});

test("what is no handler is said at once", () => {
  assert.throws(() => new Browser({ on: { requests: () => {} } as Handlers }), /no event "requests"/);
  assert.throws(() => new Browser({ on: { request: "x" } as unknown as Handlers }), /give a function/);
  const url = { handler: () => {}, url: ["x"] };
  assert.throws(() => new Browser({ on: { request: url } }), /no filter "url"/);
});
