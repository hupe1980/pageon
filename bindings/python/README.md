# pageon for Python

Use Python to inspect a page, act on a control and check what changed. Each `Browser` starts a local `pageon mcp` process. Page scripts run in a sandbox by default.

## Install

Use CPython 3.11 or newer. A platform wheel includes the matching browser. From a directory containing just the wheel for your platform, run `python -m pip install ./pageon-*.whl`. Wheels target Apple silicon on macOS 11+ and Linux x86-64 or ARM64 with glibc 2.35+.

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

## Tab operations

| Method | Purpose |
| --- | --- |
| `view(links=True)` | Include Markdown URL definitions. For `[Guide][e7]`, use `tab.click("e7")` in the same tab |
| `observe(detail=…)`, `view(kind="markdown", *, links=False)`, `find(query, under=None)` | The agent view (full, compact or what changed); `markdown`, `text`, `errors`, `console`, `requests`; `tab.find("product 7")` ranks complete matches first and accepts an optional section heading |
| `click`, `type`, `upload`, `press`, `select`, `paste`, `hover`, `drag`, `scroll`, `wait`, `back`, `forward` | Actions; each returns an `Outcome`, or raises `ActionError` with `kind` and `guidance` |
| `screenshot(marks=…)`, `crop(ref)` | Pixels, with set-of-marks or provenance |
| `reset(step)` | Go back to a step exactly, sending nothing again |
| `lookahead(actions)` | Try actions on a fork; the page and the network are untouched |
| `call_tool(name, **args)` | Call a tool the page registered (WebMCP) |
| `workflow_save()`, `workflow_run(wf, **params)` | Compile the session into a workflow; rerun one |
| `takeover(reason)` | A live view for a person (CAPTCHAs, second factors) |
| `close()` | Close the tab (`browser.new_tab(url)` opens another) |

## Errors and dialogs

Catch `ActionError` and inspect `kind` and `guidance`. For `invalid_key`, correct the key name and retry the sequence. For `password_requires_secret`, configure an [origin-bound secret](https://hupe1980.github.io/pageon/docs/secrets/) and pass its handle to `tab.type`.

Dialogs are dismissed by default. Use `tab.click(ref, dialog="accept")` for one action. Prompt text can appear in the result and recording, so keep it non-sensitive. Page tools take `dialog_answer=`.

## Refusals

Check `tab.opened.refusal` after opening a page and `outcome.refusal` after an action. On `challenge`, pause for the operator. With their approval use `tab.takeover("Review challenge")`, then check `tab.observe(full=True)` against the expected result. Stop if the operator is unavailable or the handoff times out. A rate limit with `retry_capped` set exceeds the displayed wait. Stop instead of scheduling a retry at the cap.

See the [Python guide](https://hupe1980.github.io/pageon/docs/python/) for configuration and the [BrowserGym guide](https://hupe1980.github.io/pageon/docs/browsergym/) for agent tasks.
