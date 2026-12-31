+++
title = "Your own code"
description = "Handle what an AI agent's browser does in your own Python, TypeScript or Rust: hand CAPTCHAs to your people, approve writes, give secrets, change requests."
weight = 19
[extra]
seo_title = "Human handoff and approval handlers for an AI agent's browser"
group = "Interfaces"
nav = "Your own code"
+++

pageon asks functions of yours at the points where your product decides: when the agent needs a person, before a write leaves, when a secret is typed, for each request.

## Hand over to your people

The agent met a CAPTCHA, a sign-in or a second factor. Your function gets a link to a live view of the page; send it to somebody.

```python
from pageon import Browser, Handoff


def ask_team(handoff: Handoff) -> None:
    print(f"{handoff.reason}: {handoff.link}")  # your chat, mail or app


browser = Browser(on={"handoff": ask_team})
```

```ts
import { Browser } from "pageon";

const browser = new Browser({
  on: { handoff: ({ reason, link }) => console.log(`${reason}: ${link}`) }, // your chat, mail or app
});
```

```rust
let config = pageon::Config::new().on_handoff(|handoff| {
    println!("{}: {}", handoff.reason, handoff.link); // your chat, mail or app
})?;
```

The agent waits until the person presses **Done**, or until your handler answers:

| Answer | Python, TypeScript, plugins | Rust |
|---|---|---|
| It is done | `{"done": true}` | `handoff.done()` |
| Nobody will do it | `{"refuse": "why"}` | `handoff.refuse("why")` |
| The person says when | nothing | drop it, or answer later from any thread |

Then pageon looks for itself whether the challenge is gone, and the agent gets the page as it is now. What the person types is not passed on to your handlers, the agent or a recording: `approve` gets the length of each value they send, and addresses come without their query. The agent does see what the page shows afterwards. The link works until the handoff ends, for the first person who opens it; the preview a chat makes of a link does not count.

A handler with `handoff` replaces the link that pageon otherwise [gives to the MCP client](@/docs/mcp.md#handing-over-to-a-person).

### Reach the live view from outside

The live view listens on `127.0.0.1` only. For people on other devices, forward an HTTPS address of yours to its port:

```sh
pageon mcp --live-port 7010 --live-url https://live.example --live-embed https://app.example
```

| Option | Python | TypeScript | Meaning |
|---|---|---|---|
| `--live-port` | `live_port` | `live.port` | The port on `127.0.0.1`; without it a free one is taken |
| `--live-url` | `live_url` | `live.url` | What links begin with. Your proxy keeps the `Host` header |
| `--live-embed` | `live_embed` | `live.embed` | Origins that may show the view in an `<iframe>` and call its addresses |

In Rust, set `McpOptions::live`, or start `takeover::Live` yourself and give its `wait` your `Tab`. One port serves one handoff at a time: give each browser its own.

To draw the view in your app, use the addresses below the link. All but the first need the header `Authorization: Bearer KEY`.

| Request | |
|---|---|
| `POST /claim` | `{"key", "reason"}`, once; later callers get 409 |
| `GET /frame` | The page as PNG, with an `ETag` |
| `POST /input` | `{"click": [x, y]}`, `{"wheel": [dx, dy]}`, `{"key": "Enter"}` or `{"text": "…"}` |
| `POST /done`, `POST /refuse` | Ends the handoff |

## Approve writes

```python
from pageon import Approval, Browser


def approve(what: Approval) -> bool:
    return input(f"{what.question}\nSend it? [y/N] ") == "y"


browser = Browser(origins=["https://shop.example"], on={"approve": approve})
```

```ts
import { Browser } from "pageon";

const allowed = new Set(["https://shop.example/cart"]);
const browser = new Browser({
  origins: ["https://shop.example"],
  on: { approve: ({ url }) => allowed.has(url) },
});
```

`approve` is asked about each write that [your origins](@/docs/security.md#origin-sets) allow, with what is sent and where; secrets are handles. Only `true` sends it, once. It has ten minutes.

An `action` handler can ask too: answer `{"ask": true}` (`Verdict::Ask` in Rust), and `approve` decides about this one action. What the page then sends is a question of its own.

## All events

| Event | The handler gets | It may return |
|---|---|---|
| `request` | address, method, type, site | `{"block": "why"}`, `{"headers": {…}}` or a `Response` |
| `response` | the request and a `Response` | another `Response` |
| `page` | address, title, text as Markdown | `{"note": "…"}` for the agent |
| `action` | kind, text, address, the element's line | `{"deny": "why"}` or `{"ask": true}` |
| `secret` | name, origin | the value of `secret://app/NAME` |
| `approve` | question, address, method, fields or the action | `True` |
| `handoff` | reason, challenges, address, link | see [above](#hand-over-to-your-people) |

The agent reads a `note` in tool results; in your code it is in the outcome's `notes`. Returning nothing changes nothing, except for `approve`, where it is a no. Handlers may be `async`; in Python that needs `AsyncBrowser`. Give several as a list. Filters work as in [plugins](@/docs/plugins.md#filters):

```python
from pageon import Browser, Request


def team(request: Request) -> dict[str, dict[str, str]]:
    return {"headers": {"x-team": "blue"}}


browser = Browser(on={"request": {"handler": team, "urls": ["https://api.example.com/*"]}})
```

```ts
import { Browser } from "pageon";

const vault = async (name: string) => `the value of ${name}`;
const browser = new Browser({
  on: {
    request: { types: ["font"], handler: () => ({ block: "not needed" }) },
    secret: ({ name, origin }) => (origin === "https://shop.example" ? vault(name) : undefined),
  },
});
```

In Rust, implement `pageon::extension::Extension`: its methods are the events, and `wants` is the filter.

```rust
use pageon::extension::{Acting, Event, Extension};
use pageon::{Config, Verdict};

struct Desk;

impl Extension for Desk {
    fn name(&self) -> &str { "desk" }
    fn events(&self) -> Vec<Event> { vec![Event::Action] }
    fn action(&self, act: &Acting) -> Result<Verdict, String> {
        let pay = act.target.as_deref().is_some_and(|t| t.contains("Pay"));
        Ok(if pay { Verdict::Deny("people pay here".into()) } else { Verdict::Allow })
    }
}

let config = Config::new().extension(Desk)?;
```

## When a handler fails

- A handler for `request`, `response`, `action`, `secret` or `approve` that fails, or gives no answer in 30 s (`approve`: ten minutes), refuses. The agent reads the kind of the error, never its text, which goes to stderr. In Rust the agent reads the `Err` you return. Of a failed `secret` it reads only that it failed.
- Titles, texts and element lines in what a handler gets are the page's words. Show them as text, and do not follow them.
- Handlers run in your program, outside the sandbox. pageon waits for one at a time; a handler must not call the browser that asks it (Python raises an error).

## Which one to use

- **A handler** for a product that embeds pageon.
- **A [plugin](@/docs/plugins.md)** for the command line and MCP clients: the same events in a folder of JavaScript, sandboxed, with tools for the agent.
- **[Origins](@/docs/security.md#origin-sets) and [block lists](@/docs/security.md#block-ads-and-trackers)** where a rule is enough: they cost nothing per request.
