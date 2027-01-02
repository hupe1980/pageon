+++
title = "Python"
description = "Automate a sandboxed browser from Python with pageon’s Browser and Tab: read controls, act by ref, handle dialogs, check typed results and crawl sites."
weight = 12
[extra]
seo_title = "Python browser automation library for AI agents"
group = "Interfaces"
+++

`pip install pageon` gives Python a sandboxed browser for AI agents. The package runs `pageon mcp`
as a child process behind a small, typed API: `Browser` for scripts and threads, `AsyncBrowser` for asyncio.

## Install

Use CPython 3.11 or newer, or a free-threaded build from 3.14. Install pageon in the environment where your agent runs. The platform wheels include the matching browser.

```sh
python -m pip install pageon
```

| System | Wheel platform |
| --- | --- |
| macOS 13+ on Apple silicon | `macosx_13_0_arm64` |
| Linux x86-64 with glibc 2.35+ | `manylinux_2_35_x86_64` |
| Linux ARM64 with glibc 2.35+ | `manylinux_2_35_aarch64` |

For a source install, build both parts from the same checkout.

```sh
# From the repository root
cargo build --locked --release -p pageon
export PATH="$PWD/target/release:$PATH"
python -m pip install ./bindings/python
```

`Browser()` checks `binary=`, `PAGEON_BIN`, the Python environment’s scripts directory and then `PATH`. A version mismatch produces a warning during startup.

pageon trusts its bundled Mozilla roots. Behind a TLS-inspecting proxy, set `SSL_CERT_FILE` to a PEM bundle with its CA before starting the browser.

## Start here

```python
from pageon import Browser

with Browser() as browser:
    tab = browser.open("https://example.com")
    print(tab.observe())  # what an agent reads, each control with a ref: link e1 "Learn more"
    print(tab.click("e1").observation)  # the page after the click
```

`tab.observe()` returns the page as an agent reads it, within a token budget, and later only what changed. Each control has a ref such as `e1`. Actions take a ref and return an `Outcome`; an action that fails raises `ActionError`, so a failure never passes for an answer.

## asyncio

`AsyncBrowser` has the same methods, to be awaited:

```python
import asyncio

from pageon import AsyncBrowser


async def title(url: str) -> str:
    async with AsyncBrowser() as browser:
        tab = await browser.open(url)
        data = await tab.data()
        return str(data["title"])


async def main() -> None:
    urls = ["https://example.com", "https://shop.example/lamps"]
    print(await asyncio.gather(*(title(url) for url in urls)))


asyncio.run(main())
```

- **One call at a time per browser.** Tasks or threads that share a browser take turns; use several browsers to work in parallel. A callback (`on_url`, `on_progress`, `confirm`) runs during a call and cannot make one. With `AsyncBrowser` it may be async.
- **Cancelling is safe.** After a timeout, a cancelled task or Ctrl+C the browser goes on. The action may still finish in the page, and the next call waits for it: call `tab.observe()` before you act again.
- **Notebooks** can await `AsyncBrowser` at the top level. `Browser` works there too and blocks the kernel while it waits.

## Records from a page

Say where each value is, and get instances of your class:

```python
from dataclasses import dataclass
from typing import Annotated

from pageon import Browser, Ref, css


@dataclass
class Lamp:
    name: Annotated[str, css("h2")]
    price: Annotated[float | None, css(".price")]  # None when a page has no price
    add: Annotated[Ref, css("button")]


with Browser() as browser:
    tab = browser.open("https://shop.example/lamps")
    lamps = tab.extract(Lamp, items="article")
    cheapest = min(lamps, key=lambda lamp: lamp.price or float("inf"))
    print(cheapest.name, cheapest.price)
    print(tab.click(cheapest.add).observation)
```

- A field's type says how it is read: `str` is text, `int` and `float` a number, `Url` an absolute address, `Ref` a ref for `click`. `list[...]` takes every match, and a list of another such class reads nested items.
- A value that is missing or does not fit raises `ExtractError` with `record` and `field`. `| None` or a default allows a missing one.
- pydantic models work the same way and validate; pageon does not depend on pydantic.
- `tab.extract_one(Page)` reads one record from the whole page. Both methods also take a [schema](@/docs/extract.md#extract-with-a-schema) as a dict and then give dicts.

## Sign in and buy

```python
from pageon import ActionError, Browser, Secret

shop = "https://shop.example"
with Browser(origins=[shop], secrets=[Secret("shop", shop)], approve=True) as browser:
    print(browser.viewer_url)  # a person approves the writes here
    tab = browser.open(f"{shop}/login")
    print(tab.opened.observation)
    tab.type("e3", "ada")
    out = tab.type("e4", "secret://shop", submit=True)
    print(out)  # ok type e4 … · navigated to …/account
    try:
        tab.click("e99")
    except ActionError as e:
        print(e.kind, e.guidance)  # unknown_ref, use a ref from the latest observation
```

## Browser options

For an app on this machine, use `Browser(local="localhost:3000")`: the session reaches that origin and nothing else. Then `browser.open("localhost:3000")` uses HTTP. Give the scheme for HTTPS.

`Browser(...)` takes the CLI's options as keyword arguments:

| Argument | |
| --- | --- |
| `origins`, `read_origins` | Omit both to read any public site. Empty lists deny network access unless other grants remain. The agent's writes need its site in `origins` and either `approve=True` or a `guard`; [a page's own writes](@/docs/security.md#page-writes) before the agent acts are sent |
| `local` | An app on this machine (`"localhost:3000"`): grants its origin only; `origins` and `read_origins` add others. To submit its forms, add `allow_writes=["http://localhost:3000"]`, or `approve=True` to be asked |
| `secrets` | `[Secret("shop", "https://shop.example")]`; the value comes from `PAGEON_SECRET_SHOP` or `value=`, and `totp=True` takes a seed ([secrets](@/docs/secrets.md)) |
| `files` | `[File("cv", "./cv.pdf", "https://jobs.example")]`: files the agent may upload by name |
| `block` | [Ad block lists](@/docs/security.md#block-ads-and-trackers): a path or several |
| `convert` | [Programs](@/docs/documents.md#converters) that read files pageon does not: `{"audio/*": "transcribe"}` |
| `plugins` | [Plugins](@/docs/plugins.md): the path of a folder or several |
| `guard` | A [guard](@/docs/security.md#guard) command |
| `remember` | [A name](@/docs/cli.md#remember-a-site) under which sign-ins and passed checks are kept for the next session |
| `state`, `save_state` | [Files with the state](@/docs/cli.md#saved-state): cookies, localStorage and IndexedDB |
| `record`, `replay` | Record the session, or serve one offline |
| `budget` | [View budget](@/docs/views.md#budgets) in tokens (4,000) |
| `detail` | `"compact"` leaves text runs out of views |
| `timeout_s`, `max_bytes` | How long a request may take (30) and the largest response (50 MiB) |
| `private_network` | `False` by default, `"loopback"` for local apps, `True` for the whole private network |
| `max_requests`, `max_payload_bytes` | [Session limits](@/docs/security.md#sandbox-limits) |
| `downloads` | A folder for the [files that pages download](@/docs/actions.md#files) |
| `crawl_dir`, `crawl_identity` | Where [crawls](#crawl-a-site) are saved and the key they sign with |
| `sandbox`, `binary` | `sandbox=False` runs pages with your rights, for trusted pages only; the path of the pageon binary |
| `stderr` | `"ignore"` keeps the browser's messages out of your stderr |
| `viewport` | The [size of the window](@/docs/actions.md#window-size), e.g. `(390, 844)`; default 1280×720 |
| `dialogs` | How page dialogs are answered when an action gives no `dialog=`: `"dismiss"` (default) or `"accept"` |
| `state_dir` | Directory that keeps the HTTP cache across sessions (fresh responses reused, stale ones validated); not with `replay` |
| `proxy` | `http://`, `https://`, `socks5://` or `socks5h://` URL for every request, WebSocket and event stream; `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` apply without it |
| `allow_files` | Let the agent open `file:` pages (off by default) |
| `sign_ins` | [Sign-in workflows](@/docs/workflows.md#sign-ins-that-renew) run when the session is signed out of their site |
| `on` | [Your functions](@/docs/handlers.md) for requests, actions, secrets, approvals and handoffs |
| `live_url`, `live_port`, `live_embed` | [Reach the live view](@/docs/handlers.md#reach-the-live-view-from-outside) of a handoff from outside |
| `ui`, `approve` | Serve the [viewer](@/docs/viewer.md) (`browser.viewer_url`); with `approve`, writes wait for a person there |
| `allow_javascript_exec` | Let the vendor toolsets run `javascript_exec` (off by default; see [Claude & OpenAI tools](@/docs/toolsets.md)) |
| `profile`, `platform`, `identity`, `signature_tag`, `passkeys`, `cross_site_writes`, `robots` | [Identity](@/docs/identity.md) and policy options |

An invalid argument, such as an origin without its scheme, raises `PageonError` with pageon's message. `browser.permissions()` returns the mode, origin counts and approval settings without naming the origins.

### Limits and receipts

`Browser(max_requests=100, max_payload_bytes=8 << 20)` caps the session at 100 requests and 8 MiB of payload. Read what is left between actions; a live stream can spend bytes after the read:

```python
usage = browser.usage()
requests = usage.get("requests")
if requests and requests["limit"] is not None:  # None: the session has no limit
    print(max(0, requests["limit"] - requests["used"]), "requests left")
```

When a limit ends the session, `ActionError.sandbox_stop` is set (`None` for ordinary errors). Check its `"kind"` and `"dispatch"` before opening another browser.

A live sandboxed action has a [write receipt](@/docs/actions.md#write-receipts) in `outcome.receipt`, or in `receipt` on `ActionError` and `ExpectationError`. `browser.receipt(receipt["id"])` returns the individual write decisions. If dispatch is `unknown`, check the destination before retrying.

## Tools for any SDK

`browser.tools()` gives a model the browser, whatever SDK runs it. Each tool has a `name`, a `description`, an `input_schema` (JSON Schema) and `run(args)`, which returns the text for the model, also when an action failed. With LangChain:

```python
from langchain_core.tools import StructuredTool

tools = [
    StructuredTool.from_function(
        name=t.name,
        description=t.description,
        args_schema=t.input_schema,
        func=lambda _tool=t, **args: _tool.run(args),
    )
    for t in browser.tools()
]
```

`browser.tools("core,workflow")` takes the [groups of `--tools`](@/docs/mcp.md#tools) or single names. The screenshot tool is left out, because its reply is an image: use `tab.screenshot()`.

## Claude's and OpenAI's tools

`browser.toolset(name)` runs a vendor's browser tool on this browser: `definition` is the tool to
send, `run(response_content)` returns the results to send back. See
[Claude & OpenAI tools](@/docs/toolsets.md).

## Tab

| Method | Returns |
| --- | --- |
| `observe(full=False, detail=None, *, ref=None)` | The full view on the first call after open, then changes unless `full=True` or a `detail` is named; `detail="compact"` leaves text runs out from then on; `ref` reads [one part](@/docs/views.md#one-part-of-the-page) |
| `find(query, limit=20, *, under=None)` | `tab.find("product 7")` lists complete matches first. Use `under` for one unique heading ([finding elements](@/docs/views.md#finding-elements)) |
| `markdown(*, from_=0, links=False, whole_page=False, hidden=False)` | The main content. Use `links=True` for [Markdown destinations](@/docs/views.md#reading-links) and `hidden=True` for [what the page does not show](@/docs/views.md#what-the-page-hides); `from_` reads on in a [long page](@/docs/views.md#long-pages) |
| `view(kind, *, from_=0)` | `"text"`, `"requests"`, `"errors"` or `"console"` |
| `data()` | [Metadata and structured data](@/docs/extract.md#the-data-view) as a dict, with `prices_not_shown` |
| `extract(Model, items="article")` · `extract_one(Model)` | [Records](#records-from-a-page): instances of your class |
| `act(steps)` | Up to 16 steps [in one call](@/docs/actions.md#several-steps-in-one-call), as action text |
| `click(ref, how="right")`, `type`, `upload(ref, *names)`, `press`, `select`, `paste(text, ref=None)`, `hover`, `drag(ref, to)`, `wait`, `back`, `forward` | An `Outcome`, or raises `ActionError` |
| `save("download:1", path=".")` | Writes a [download](@/docs/actions.md#files) to a folder or a new file; its `Path` |
| `resize(width, height)` | Give the window [another size](@/docs/actions.md#window-size) |
| `scroll(direction=None, pixels=None, ref=None)` | Scroll the page (down unless given) or the container `ref`; `scroll(ref="e12")` alone brings e12 into view |
| `screenshot(marks, full_page, format, mask, ref, region, scale)` | A [`Screenshot`](@/docs/screenshots.md) (`.save(path)`, `.legend`, `.provenance`); `.point(x, y)` is what to click |
| `reset(step=None)` | Back to a step exactly, sending nothing again |
| `lookahead(actions)` | What the agent would see after the actions, on a fork |
| `call_tool(name, {...}, origin=None, dialog=None)` | The result of a page's [WebMCP](@/docs/webmcp.md) tool |
| `workflow_save()`, `workflow_run(workflow, {...})` | [Workflows](@/docs/workflows.md) |
| `takeover(reason, timeout_s=600, on_url=None)` | Waits while a person uses a live view. A [`handoff` handler](@/docs/handlers.md) gets its link, or `on_url` (printed by default) |
| `close()` | Closes the tab |

Actions take `expect=[...]`: a failed [expectation](@/docs/actions.md#expectations) raises `ExpectationError` with `.checks`.

### Outcome

| Attribute | |
| --- | --- |
| `line`, `observation` | What the action did, and the page after it |
| `navigated`, `no_effect`, `step` | The new URL if any, whether nothing changed, and the step for `reset` |
| `briefly` | Messages that were shown and gone again when the action returned, at most three (page data) |
| `downloads` | The files it downloaded: `handle`, `filename`, `content_type`, `size`, and `path` when saved |
| `opened`, `closed` | The id of a tab the action opened; whether the page closed its own tab |
| `stopped`, `not_run` | After `tab.act([...])`: why it ended early, and the steps that did not run |
| `refusal`, `challenge`, `challenge_state` | A [refusal](@/docs/identity.md#handling-a-refusal) by the site, and [CAPTCHA widgets](@/docs/identity.md#challenge-widgets) |
| `receipt`, `data` | The [write receipt](@/docs/actions.md#write-receipts), and everything as a dict |

## Several tabs

`browser.open(url)` loads into the current tab; `browser.new_tab(url)` opens another (at most
8) and returns it. Each `Tab` acts on its own page whichever was used last; `tab.id` is its
handle (`t1`, `t2`, …) and `browser.tabs` lists the open ones.

```python
results = browser.open("https://shop.example/search?q=lamp")
item = browser.new_tab("https://shop.example/item/42")
print(item.observe())
results.click("e7")                  # back on the results page, its refs intact
item.close()
```

A window that a click opens becomes a tab too. A sign-in window that closes itself leaves
`browser.tabs`:

```python
out = tab.click("e4")                # "Sign in with …"
login = browser.tabs[-1]             # out.opened is its id
login.type("e2", "ada")
login.click("e3")                    # the window closes itself
print(tab.observe())                 # signed in
```

`reset` brings back every tab. `workflow_save` refuses steps in a second tab.

## Crawl a site

```python
result = browser.crawl("https://docs.example/guide/", limit=50, on_progress=print)
result.summary["saved"], result.out, result.index     # summary dict, directory, index.md
for record in result.records():                       # manifest lines
    if record.get("outcome") == "saved":
        text = (result.out / record["file"]).read_text()
urls = browser.map("https://docs.example/")           # [{"url": …, "found": "sitemap"}]

focused = browser.crawl("https://docs.example/", query="rate limits", limit=30)
focused.top                                           # [{"url", "file", "title", "score"}], best first
browser.crawl("https://docs.example/", external=True, warc=True).warc   # Path of the WARC archive
shop = browser.crawl("https://shop.example/", extract={"items": "article", "fields": {"name": "h2"}})
list(shop.extracted())                                # [{"url", "data"}], also in shop.data (data.jsonl)
# extract= takes a class too: extract=Lamp, items="article"
```

Files land under `Browser(crawl_dir=…)` (default `~/.cache/pageon/crawls/<host>`); `crawl_identity=` signs crawls with a [crawler identity](@/docs/crawl.md#identity). robots.txt applies unless `Browser(robots="ignore")`. See [Crawl a site](@/docs/crawl.md).

## Without a browser

The package also serializes pages captured over CDP, for research on observation formats:

```python
import pageon
capture = pageon.Capture.load("page.capture.json.gz")
print(pageon.ax(capture, budget=4000))
```

For saved captures, `episode.resolve(ref, capture)` returns a target with `frame_id`,
`document_generation` and `backend_node_id`. Keep these together. A replacement needs
a fresh ref even if its label matches.

## Recovering from a refusal

For `stale_ref` or `ambiguous_ref`, call `tab.observe(full=True)` and check the surrounding row.
`ActionError.guidance` may suggest fresh button refs. Never choose by position alone.

For `interrupted_drag`, inspect the page first. A pointer handler may already have changed it. Never retry automatically.

- **A refusal by the site** is in `tab.opened.refusal` after opening and in `outcome.refusal` after an action. If `retry_capped` is set, stop: the site asks for a longer wait than the one shown.
- **A challenge** needs a person. Ask the operator, then call `tab.takeover("Review challenge")` and check `outcome.challenge_state`: `"cleared"`, `"still_present"` (do not submit) or `"refused"`. Stop if nobody answers. See [challenge widgets](@/docs/identity.md#challenge-widgets).

If `browser.open()` or `browser.new_tab()` fails, the current tab keeps its form data, refs and history. `tab.view("errors")` shows script errors with their place.

Page dialogs are dismissed. `tab.click(ref, dialog="accept")` accepts for one action, and other text answers a prompt. `type`, `select`, `press`, `paste` and `call_tool` take `dialog` too. Never put a secret in it.
