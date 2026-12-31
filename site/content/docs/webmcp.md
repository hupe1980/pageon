+++
title = "WebMCP page tools"
description = "WebMCP for AI agents: pageon lists the tools a page declares with window.toolManager, names the script that registered them and calls them as actions."
weight = 23
[extra]
seo_title = "WebMCP support: call a page's tools from an AI agent"
group = "Working with pages"
nav = "WebMCP"
+++

[WebMCP](https://github.com/webmachinelearning/webmcp) lets a page declare tools for agents, so
an agent can call `searchFlights({from, to})` instead of filling in a form. pageon lists the tools
in the agent's view, with provenance a page cannot forge, and calls them as actions.

```js
window.toolManager.registerTool({
  name: 'searchFlights',
  naturalLanguageProperties: {
    description: 'Find flights between two airports',
    inputSchema: { type: 'object', properties: { from: { type: 'string' }, to: { type: 'string' } } },
    outputSchema: { type: 'object', properties: { flights: { type: 'array' } } },
    annotations: { readOnlyHint: true },
  },
  execute: async ({ from, to }, { signal }) => ({ flights: await search(from, to, signal) }),
});
```

pageon follows the [draft of 2026-12-18](https://github.com/webmachinelearning/webmcp/blob/66f20ac/index.bs):
its WebIDL is pageon's binding input, byte for byte. Agents see tools that have
`naturalLanguageProperties`; a tool without them is only for other documents (below).

## Tools that arrive late

A page that registers tools after loading data says so, and pageon waits for it before the
first view:

```js
document.modelContext.waitForToolsUntil(loadCatalog().then(registerCatalogTools));
```

`window.toolManager.waitForToolsUntil` is the same function.

The wait is bounded: 5 seconds of virtual time after the call, which costs no wall time while
the page is idle. A promise that never settles ends the wait with a console warning and the
tools are read as they are. Waits started by an action apply after that action.

## Forms as tools

A form with `toolname` and `tooldescription` is a tool too (WebMCP's declarative API, as Chrome
ships it). Its parameters are its named fields: text is a string, numbers keep `min`/`max`,
checkboxes are booleans, selects and radio groups list their values, `required` fields are
required, and `toolparamdescription` or the field's label describes each.

```html
<form toolname="search_flights" tooldescription="Find flights" toolautosubmit>
  <label>From <input name=from required></label> <label>To <input name=to required></label>
  <button>Search</button>
</form>
```

Calling it fills the fields as typing and selecting do (`secret://` handles work), fires
`toolactivated`, and then:

- with `toolautosubmit`, submits the form. The `submit` event's `agentInvoked` is `true`; the
  page can `preventDefault()` and `respondWith(promise)` to answer, otherwise the answer is the
  next page's first `application/ld+json` block. Such a call is labelled consequential;
- without it, the form is filled and the result names its submit button, which the agent
  clicks.

## In the view

Tools are listed first: all of them on a new page, then those that are new or changed, and
`tools gone: "checkout"` for those that the page took back.

```text
tool "searchFlights" "Find flights between two airports" (from: string, to: string) origin https://air.example script https://air.example/app.js read-only
```

A tool registered with `annotations.debugging` ends with `debugging`: the page marks it as a
developer aid, not a feature.

The **origin**, the **script** that registered the tool and whether it came from a
**third-party frame** are recorded by the engine at registration. A page cannot change them
later, so a tool injected by a third-party script is recognizable.

A view describes at most 40 tools in at most 16,384 characters, each with at most 20 parameters. The
others are listed by name, `find "refund order"` describes those that match, and every tool can be
called.

## Calling a tool

```text
tool searchFlights {"from": "TXL", "to": "SFO"}
```

A call is an action like a click: it is recorded, replays, compiles into
[workflows](@/docs/workflows.md) and can be [looked ahead](@/docs/lookahead.md). Over MCP use
`browser_call_tool`; in Python `tab.call_tool("searchFlights", {"from": "TXL", "to": "SFO"})`.

## Hints only tighten

A tool's own annotations never relax anything:

- `consequentialHint` (or `effectHint: "consequential"`) labels every request the call causes and sends them to the
  [guard](@/docs/security.md#guard);
- `readOnlyHint` (`effectHint: "none"`) changes nothing: a "read-only" tool's POST is judged like any other;
- results are always treated as untrusted page data, whatever `outputTrustHint` says.

pageon offers one generic `browser_call_tool` over MCP rather than an MCP tool per page tool:
putting names chosen by a page into the host's tool list is how tool poisoning reaches a model.

Registration follows the draft: secure contexts only, names of 1–128 characters of
`[A-Za-z0-9_.-]`, a non-empty description (one longer than 750 characters is withheld from the view, not cut), schemas that serialize to JSON objects,
cross-origin frames only with `<iframe allow="tools">`, and aborting the tool's `signal`
unregisters it. A page sees calls as `toolactivated` events at `window.toolManager`; a call
the agent stops waiting for aborts the `signal` passed to `execute` and fires `toolcancel`.
Form tools follow the same rules; at most 64 are listed per document.

## Tools between documents

A document can list and run the tools of the other documents of its page:

```js
const tools = await document.modelContext.getTools({ fromOrigins: ['https://widget.example'] });
const result = await tools[0].execute({ q: 'shoes' });   // the result as a JSON string
```

It sees its own origin's tools and those of origins it names in `fromOrigins`, and only tools
whose `exposedTo` lists its origin. `toolchange` at `document.modelContext` says when the set
changes. Calls travel as frame mail: no request leaves the page, at most 1024 wait at once, and
a tool's owner checks it again when the call arrives, so an unregistered tool fails with
`NotFoundError` rather than running a replacement.

## The legacy API

pageon also accepts `document.modelContext.registerTool(tool)`, with `description` and the schemas
at the top level, which Chrome's origin trial serves until Chrome 166. Both APIs
share one set of names per document, the first legacy call logs one deprecation warning in the
console, and [`audit`](@/docs/audit.md) reports the tools to move to `window.toolManager`.

## For automation clients

Over CDP, Chrome's `WebMCP` domain lists and runs a page's tools, so Puppeteer's `page.webmcp`
works as with Chrome:

```js
const tool = page.webmcp.tools().find((t) => t.name === 'search_flights');
const { status, output } = await tool.execute({ from: 'TXL', to: 'SFO' });
```

Calls run as the agent's do: through the session's origins, guard and labels.
