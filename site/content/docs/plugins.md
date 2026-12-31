+++
title = "Plugins"
description = "Extend an AI agent's browser with a folder of JavaScript: handle requests, responses, pages, actions and secrets, or give the agent tools of your own."
weight = 26
[extra]
seo_title = "Plugins for an AI agent's browser"
group = "Working with pages"
+++

A plugin is a folder of your own that takes part in what pageon does. It handles events in JavaScript and can give the agent tools.

```sh
pageon plugin new mine       # a folder with plugin.json and main.js
pageon plugin check mine     # what it does, or the line that is wrong
pageon mcp --plugin mine     # use it; repeat --plugin for more
```

```js
// main.js
export default (pageon) => {
  pageon.on("page", { urls: ["https://*.example.com/*"] }, (page) => {
    return { note: `prices on ${page.title} are without tax` };
  });
};
```

```json
{
  "name": "mine",
  "script": "main.js",
  "hooks": ["page"]
}
```

`--plugin` works for `mcp`, `open` and `fetch`, and is `plugins` in [Python](@/docs/python.md) and [TypeScript](@/docs/typescript.md). In a program of yours, plain functions [handle the same events](@/docs/handlers.md).

## Events

`pageon.on(event, filter, handler)` registers a handler; the filter can be left out. A handler may be `async`. One that returns nothing changes nothing.

| Event | The handler gets | It may return |
|---|---|---|
| `request` | `{ url, method, type, site }` | `{ block: "why" }`, `{ headers: { … } }` or a `Response` |
| `response` | the request and a `Response` | another `Response` |
| `page` | `{ url, title, text }`, the text as Markdown | `{ note: "…" }` for the agent |
| `action` | `{ kind, text, url, target }` | `{ deny: "why" }` or `{ ask: true }` |
| `secret` | `{ name, origin }` | the value |
| `approve` | `{ question, url, method, sends }` or `{ question, url, action }` | `true` |
| `handoff` | `{ reason, challenges, url, link }` | `{ done: true }`, `{ refuse: "why" }` or nothing |
| `end` | nothing | nothing |

Handlers run in the order of `--plugin`, then in the order they were registered. The first that blocks, answers, denies or gives a secret decides. Headers add up, and each `response` handler gets what the one before it returned.

The agent reads a note as `@note from plugin mine: "…"`. One that repeats a note on the page before is left out.

### Filters

| Member | For | Example |
|---|---|---|
| `urls` | `request`, `response`, `page`, `action` | `["https://*.example.com/shop/*"]`; `*://*/*` is every page |
| `types` | `request`, `response` | `["document", "frame", "script", "style", "image", "font", "fetch", "websocket"]` |
| `contentTypes` | `response` | `["audio/*"]` |
| `actions` | `action` | `["click", "type"]`, the first word of an [action](@/docs/actions.md) |

pageon checks filters itself. What no filter takes costs nothing; a call takes about 0.2 ms, so give a `request` handler a filter.

### Requests and responses

```js
export default (pageon) => {
  pageon.on("request", { urls: ["https://api.example.com/*"] }, () => ({ headers: { "x-team": "blue" } }));
  pageon.on("request", { types: ["font"] }, () => ({ block: "not needed" }));

  // Sound files are read as text.
  pageon.on("response", { types: ["document"], contentTypes: ["audio/*"] }, async (request, response) => {
    const answer = await fetch("https://transcribe.example/v1", { method: "POST", body: await response.blob() });
    return new Response(await answer.text(), { headers: { "content-type": "text/markdown" } });
  });
};
```

Each redirect is a request of its own. A WebSocket can be blocked, not answered. A page of another site reads a `Response` of yours only if it has the CORS headers that a server would send.

A recording keeps the answers as the page got them, so a [replay](@/docs/replay.md) needs no plugin and asks none about requests.

### Actions

```js
export default (pageon) => {
  pageon.on("action", { actions: ["click"], urls: ["https://shop.example/*"] }, ({ target }) => {
    if (/delete/i.test(target)) return { deny: "this agent deletes nothing" };
  });
};
```

`target` is the element's line in the agent's view, such as `e5 button "Delete account"`. A plugin refuses, or answers `{ ask: true }` and leaves it to an `approve` handler. What an action sends is decided by [origins, approval and guards](@/docs/security.md).

### Secrets

```js
export default (pageon) => {
  pageon.on("secret", async ({ name, origin }) => {
    const answer = await fetch(`https://vault.example/${name}?for=${encodeURIComponent(origin)}`, {
      headers: { authorization: `Bearer ${pageon.settings.VAULT_TOKEN}` },
    });
    return answer.ok ? await answer.text() : undefined;
  });
};
```

The agent types `secret://PLUGIN/NAME`. The value is then treated like any [secret](@/docs/secrets.md): the agent never sees it, and it leaves only for the origin it was asked for. Check `origin` in your handler. An `otpauth:` address stands for its current one-time code.

### Approvals and handoffs

```js
export default (pageon) => {
  pageon.on("handoff", async ({ reason, link }) => {
    await fetch("https://chat.example/hook", { method: "POST", body: JSON.stringify({ text: `${reason}: ${link}` }) });
  });
};
```

`approve` is asked about [writes that are held](@/docs/security.md#approvals); only `true` sends one. `handoff` gets the link of the live view when the agent needs a person, and the agent waits until they press Done. [More on both](@/docs/handlers.md#hand-over-to-your-people), and how to reach the live view from outside.

## Tools

```js
export default (pageon) => {
  pageon.tool("stock", {
    description: "Units of an article in the warehouse",
    inputSchema: { type: "object", properties: { article: { type: "string" } }, required: ["article"] },
  }, async ({ article }) => (await fetch(`https://stock.example/${article}`)).json());
};
```

The agent finds it in the MCP tool list as `PLUGIN_NAME`, here `mine_stock`.

## Without code

```json
{
  "name": "quiet",
  "rules": ["list.txt"],
  "pageScripts": [{ "urls": ["https://news.example/*"], "file": "reader.js" }]
}
```

- `rules` are [block lists](@/docs/security.md#block-ads-and-trackers). They cost far less than a `request` handler.
- `pageScripts` run in the page itself, before its own scripts and with its rights. Wait for `DOMContentLoaded` to change what it shows.

## plugin.json

| Member | Meaning |
|---|---|
| `name` | Lower case letters and digits; the first part of its tools and secrets |
| `description` | What it is for |
| `script` | The module. It may import other files of the folder |
| `hooks` | The events it handles, and `tool` if it gives tools |
| `hosts` | Origins it may `fetch` from, such as `https://api.example.com` |
| `settings` | Environment variables it needs, found in `pageon.settings` |
| `rules`, `pageScripts` | See [above](#without-code) |

A plugin reads files of its folder with `fetch("./file.json")`. `console.log` writes to the terminal of the person who runs pageon.

## What a plugin cannot do

- **Reach what it does not name.** The module runs in a [sandboxed process](@/docs/security.md) of its own, without Node: no other files, hosts or hooks than those in `plugin.json`. The process starts at the first event and takes about 35 MB.
- **See credentials.** Requests show `secret://NAME` in place of secrets, and no cookies. It cannot set the headers `cookie`, `host` and `content-length`.
- **Let something through by failing.** A handler for `request`, `action`, `secret` or `approve` that throws or gives no answer within 30 s refuses, and the message names the plugin.
- **Speak as pageon.** Notes and answers of tools reach the agent quoted, with the plugin's name.

You decide which plugins run, as with any program: one that gets passwords and names a host can send them there. Read `hosts` and the code before you use somebody else's.

## Examples that come with pageon

```sh
pageon plugin new vault --from vault
pageon plugin new adblock --from adblock
```

- `vault` gives the logins and one-time codes of a password-protected export of Bitwarden. Save it in the folder as `vault.json` and set `VAULT_PASSWORD`. On a page with a known login the agent reads `ada@example.com: password secret://vault/my-shop`.
- `adblock` is a short block list to add your own to.
