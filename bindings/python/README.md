# pageon for Python

pageon is a sandboxed headless browser for AI agents. From Python, open a page, read a compact token-budgeted view with stable element refs, act on a control and see what changed. Each `Browser` starts a local `pageon mcp` process; page scripts run in a sandbox by default. [Python guide](https://hupe1980.github.io/pageon/docs/python/) · [Project](https://github.com/hupe1980/pageon)

## Install

Install from [PyPI](https://pypi.org/project/pageon/) with CPython 3.11 or newer, or a free-threaded build from 3.14.

```sh
python -m pip install pageon
```

Wheels include the matching browser for Apple silicon on macOS 13+ and Linux x86-64 or ARM64 with glibc 2.35+.

For a source install, build the CLI and bindings from the same checkout.

```sh
cargo build --locked --release -p pageon
export PATH="$PWD/target/release:$PATH"
python -m pip install ./bindings/python
```

Set `binary=` or `PAGEON_BIN` to choose a specific executable. Otherwise the client checks the Python environment’s scripts directory before `PATH`. It warns if the versions differ.

For an app on this machine, use `Browser(local="localhost:3000")`, with `approve=True` to let the agent submit forms.
Both `open()` and `new_tab()` accept bare hosts. Use `localhost:3000` for HTTP or supply an explicit HTTPS URL. Local files require `allow_files=True`.

## Start here

```python
from pageon import Browser

with Browser() as browser:
    tab = browser.open("https://example.com")
    print(tab.observe())  # what an agent reads, each control with a ref: link e1 "Learn more"
    print(tab.click("e1").observation)  # the page after the click
```

Each control has a ref such as `e1`. The first observation is the page, later ones say what changed. A failed action raises `ActionError`.

`AsyncBrowser` is the same for asyncio. `tab.extract(Lamp, items="article")` reads records into your [dataclass or pydantic model](https://hupe1980.github.io/pageon/docs/python/#records-from-a-page).

## Network permissions

By default the agent can read any public site, and its writes are refused. Before the agent first acts on a site, the page may send [its own writes](https://hupe1980.github.io/pageon/docs/security/#page-writes) to public sites, as in any browser tab. Pass `read_origins=["https://docs.example"]` to restrict the destinations or `origins=[]` to deny all page network requests. To submit a form, set `origins=["https://shop.example"]` and `approve=True` or configure a [guard](https://hupe1980.github.io/pageon/docs/security/#guard). Check `browser.permissions()` for grant counts and approval settings. `held:SITE` in a view names sites whose requests were refused.

## Tab operations

| Method | Purpose |
| --- | --- |
| `observe(full=False, detail=…)`, `view(kind="markdown", *, from_=0, links=False, whole_page=False, hidden=False)`, `find(query, under=None)` | The agent view (full, compact or what changed); `markdown`, `text`, `errors`, `console`, `requests` (`from_` reads on in a long page, `links=True` adds URL definitions, `whole_page=True` navigation and footer, `hidden=True` what the page does not show; for `[Guide][e7]`, call `tab.click("e7")`); `tab.find("product 7")` ranks complete matches first and accepts an optional section heading |
| `data()`, `extract(Model, items=…)`, `extract_one(Model)` | Metadata, JSON-LD and stated prices the page does not show; records as instances of your class, with refs to click |
| `act(["type e1 \"Ada\"", "click e2"])` | Up to 16 steps in one call; `outcome.stopped` and `outcome.not_run` say where it ended |
| `click`, `type`, `upload`, `press`, `select`, `paste`, `hover`, `drag`, `scroll`, `wait`, `back`, `forward` | Actions; each returns an `Outcome` (`outcome.briefly` has messages that were shown and gone again), or raises `ActionError` with `kind` and `guidance` |
| `screenshot(marks=…, ref=…)` | Pixels, with set-of-marks, or of one element |
| `reset(step)` | Go back to a step exactly, sending nothing again |
| `lookahead(actions)` | Preview offline. Check `pending` for held writes and `unavailable` for missing resources |
| `call_tool(name, {...})` | Call a tool the page registered (WebMCP) |
| `workflow_save()`, `workflow_run(wf, {...})` | Compile the session into a workflow; rerun one |
| `playwright_test()` | The session as a Playwright test |
| `takeover(reason)` | A live view for a person (CAPTCHAs, second factors) |
| `close()` | Close the tab (`browser.new_tab(url)` opens another; a window that a click opens is one too) |

## Block ads

`Browser(block="easylist.txt")` refuses the requests that an [ad block list](https://hupe1980.github.io/pageon/docs/security/#block-ads-and-trackers) names.

## Session limits and write receipts

Use `Browser(max_requests=100, max_payload_bytes=8 << 20)` to share 100 attempts
and 8 MiB of payload across tabs. `browser.usage()` reads the counters without a page step: while
`usage["state"]` is `"active"`, compare `usage["requests"]["used"]` with its `"limit"`.

A terminal failure sets `ActionError.sandbox_stop`
with the cause, usage and write uncertainty.

Live sandboxed actions expose `outcome.receipt`. Check `exc.receipt` on `ActionError` or `ExpectationError` too. If dispatch is `unknown`, check the destination for an existing order before submitting again. Use `browser.receipt(receipt["id"])` for the individual decisions in the same session.

## Errors and dialogs

For `stale_ref` or `ambiguous_ref`, call `tab.observe(full=True)` and check the surrounding row.
`ActionError.guidance` may suggest fresh button refs. Never choose by position alone.
For `interrupted_drag`, inspect the page first. A pointer handler may already have changed it. Never retry automatically.

Catch `ActionError` and inspect `kind` and `guidance`. For `invalid_key`, correct the key name and retry the sequence. For `password_requires_secret`, configure an [origin-bound secret](https://hupe1980.github.io/pageon/docs/secrets/) and pass its handle to `tab.type`.

Use `Browser(replay=path)` for offline fixture lookup. To verify the order and context of recorded requests, run `pageon replay path.json` on a v2 recording.

Dialogs are dismissed by default. Use `tab.click(ref, dialog="accept")` for one action. Prompt text can appear in the result and recording, so keep it non-sensitive.

For saved captures, `episode.resolve(ref, capture)` returns a target with `frame_id`,
`document_generation` and `backend_node_id`. Keep these together. A replacement needs
a fresh ref even if its label matches.

## Refusals

Check `tab.opened.refusal` after opening a page and `outcome.refusal` after an action. On `challenge`, pause for the operator. With their approval use `tab.takeover("Review challenge")`, then check `tab.observe(full=True)` against the expected result. Stop if the operator is unavailable or the handoff times out. A rate limit with `retry_capped` set exceeds the displayed wait. Stop instead of scheduling a retry at the cap.

See the [Python guide](https://hupe1980.github.io/pageon/docs/python/) for configuration and the [BrowserGym guide](https://hupe1980.github.io/pageon/docs/browsergym/) for agent tasks.
