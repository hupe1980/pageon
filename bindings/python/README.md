# pageon for Python

pageon is a sandboxed headless browser for AI agents. From Python, open a page, read a compact token-budgeted view with stable element refs, act on a control and extract typed records.

```sh
pip install pageon
```

The wheels bring the browser for macOS 13+ (Apple silicon) and Linux (x86-64 or ARM64, glibc 2.35+). They need CPython 3.11 or newer, or a free-threaded build from 3.14.

```python
from pageon import Browser

with Browser() as browser:
    tab = browser.open("https://example.com")
    print(tab.observe())  # what an agent reads, each control with a ref: link e1 "Learn more"
    print(tab.click("e1").observation)  # the page after the click
```

The first observation is the page, later ones say what changed. A failed action raises `ActionError` with a `kind` and `guidance`. `AsyncBrowser` is the same for asyncio.

## Records from a page

```python
from dataclasses import dataclass
from typing import Annotated

from pageon import Browser, css


@dataclass
class Lamp:
    name: Annotated[str, css("h2")]
    price: Annotated[float | None, css(".price")]


with Browser() as browser:
    tab = browser.open("https://shop.example/lamps")
    print(tab.extract(Lamp, items="article"))
```

pydantic models work the same way.

## Permissions

By default the agent can read any public site, and its writes are refused. To let it submit a form, name the site and approve the writes: `Browser(origins=["https://shop.example"], approve=True)`. Pages may send [their own writes](https://hupe1980.github.io/pageon/docs/security/#page-writes) before the agent acts. For an app on this machine, use `Browser(local="localhost:3000")`.

## Models

Hand `browser.tools()` to any SDK, or use the browser tools of [Anthropic and OpenAI](https://hupe1980.github.io/pageon/docs/toolsets/) with `browser.toolset(name)`.

[Python guide](https://hupe1980.github.io/pageon/docs/python/) · [Security model](https://hupe1980.github.io/pageon/docs/security/) · [Project](https://github.com/hupe1980/pageon)
