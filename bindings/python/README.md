# pageon for Python

pageon is a sandboxed headless browser for AI agents. From Python, open a page, read a compact token-budgeted view with stable element refs, act on a control and see what changed. Each `Browser` starts a local `pageon mcp` process; page scripts run in a sandbox by default. [Python guide](https://hupe1980.github.io/pageon/docs/python/) · [Project](https://github.com/hupe1980/pageon)

## Install

Install from [PyPI](https://pypi.org/project/pageon/) with CPython 3.11 or newer.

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

For a trusted local server, use `Browser(private_network="loopback", origins=["http://localhost:3000"])`.
Both `open()` and `new_tab()` accept bare hosts. Use `localhost:3000` for HTTP or supply an explicit HTTPS URL. Local files require `allow_files=True`.

## Try a local page

This example creates a temporary page and switches shipping options without contacting a website.

```python
from pathlib import Path
from tempfile import TemporaryDirectory

from pageon import Browser

with TemporaryDirectory() as folder, Browser(allow_files=True) as browser:
    page = Path(folder) / "shipping.html"
    page.write_text(
        '<label><input type="radio" name="ship">Express</label>'
        '<label><input type="radio" name="ship" checked>Standard</label>',
        encoding="utf-8",
    )
    tab = browser.open(page.as_uri())
    print(tab.opened.observation)
    result = tab.click("e1")
    print(result.observation)
```

Look for `Express` changing to `checked`. The first observation shows the current budgeted view. Later observations show changes unless you pass `full=True`. Regional counts show where items were omitted. Use references from the current view.

## Network permissions

Live sessions allow reads by default. Pass `read_origins=["https://docs.example"]` to restrict the destinations or `origins=[]` to deny all page network requests. To submit a form, set `origins=["https://shop.example"]` and `approve=True` or configure a [guard](https://hupe1980.github.io/pageon/docs/security/#guard). Check `browser.permissions` for grant counts and approval settings.

## Tab operations

| Method | Purpose |
| --- | --- |
| `observe(full=False, detail=…)`, `view(kind="markdown", *, links=False, hidden=False)`, `find(query, under=None)` | The agent view (full, compact or what changed); `markdown`, `text`, `errors`, `console`, `requests` (`links=True` adds URL definitions, `hidden=True` what the page does not show; for `[Guide][e7]`, call `tab.click("e7")`); `tab.find("product 7")` ranks complete matches first and accepts an optional section heading |
| `data()`, `extract(schema)` | Metadata and JSON-LD; typed records from CSS selectors, with `ref` fields to click |
| `click`, `type`, `upload`, `press`, `select`, `paste`, `hover`, `drag`, `scroll`, `wait`, `back`, `forward` | Actions; each returns an `Outcome`, or raises `ActionError` with `kind` and `guidance` |
| `screenshot(marks=…)`, `crop(ref)` | Pixels, with set-of-marks or provenance |
| `reset(step)` | Go back to a step exactly, sending nothing again |
| `lookahead(actions)` | Preview offline. Check `pending` for held writes and `unavailable` for missing resources |
| `call_tool(name, **args)` | Call a tool the page registered (WebMCP) |
| `workflow_save()`, `workflow_run(wf, **params)` | Compile the session into a workflow; rerun one |
| `playwright_test()` | The session as a Playwright test |
| `takeover(reason)` | A live view for a person (CAPTCHAs, second factors) |
| `close()` | Close the tab (`browser.new_tab(url)` opens another) |

## Request rules

Use `Browser(request_rules="rules.json")` to count matching requests.
Read `browser.usage["rules"]` to see which rules matched. Add `rules_mode="block"`
to refuse matches in a fresh live session. See the [JSON format and limits](https://hupe1980.github.io/pageon/docs/security/#request-rules).

## Session limits and write receipts

Use `Browser(max_requests=100, max_payload_bytes=8 << 20)` to share 100 attempts
and 8 MiB of payload across tabs. Read `browser.usage` without taking a page step.
Set `usage = browser.usage`. If `usage["state"] == "active"`, compare
`usage["requests"]["used"]` with `usage["requests"]["limit"]`.

A terminal failure sets `ActionError.sandbox_stop`
with the cause, usage and write uncertainty.

Live sandboxed actions expose `outcome.receipt`. Check `exc.receipt` on `ActionError` or `ExpectationError` too. If dispatch is `unknown`, check the destination for an existing order before submitting again. Use `browser.receipt(receipt["id"])` for the individual decisions in the same session.

## Errors and dialogs

For `stale_ref` or `ambiguous_ref`, call `tab.observe(full=True)` and check the surrounding row.
`ActionError.guidance` may suggest fresh button refs. Never choose by position alone.
For `interrupted_drag`, inspect the page first. A pointer handler may already have changed it. Never retry automatically.

Catch `ActionError` and inspect `kind` and `guidance`. For `invalid_key`, correct the key name and retry the sequence. For `password_requires_secret`, configure an [origin-bound secret](https://hupe1980.github.io/pageon/docs/secrets/) and pass its handle to `tab.type`.

Use `Browser(replay=path)` for offline fixture lookup. To verify the order and context of recorded requests, run `pageon replay path.json` on a v2 recording.

Dialogs are dismissed by default. Use `tab.click(ref, dialog="accept")` for one action. Prompt text can appear in the result and recording, so keep it non-sensitive. Page tools take `dialog_answer=`.

For saved captures, `episode.resolve(ref, capture)` returns a target with `frame_id`,
`document_generation` and `backend_node_id`. Keep these together. A replacement needs
a fresh ref even if its label matches.

## Refusals

Check `tab.opened.refusal` after opening a page and `outcome.refusal` after an action. On `challenge`, pause for the operator. With their approval use `tab.takeover("Review challenge")`, then check `tab.observe(full=True)` against the expected result. Stop if the operator is unavailable or the handoff times out. A rate limit with `retry_capped` set exceeds the displayed wait. Stop instead of scheduling a retry at the cap.

See the [Python guide](https://hupe1980.github.io/pageon/docs/python/) for configuration and the [BrowserGym guide](https://hupe1980.github.io/pageon/docs/browsergym/) for agent tasks.
