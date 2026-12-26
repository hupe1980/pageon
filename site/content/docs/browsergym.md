+++
title = "BrowserGym & AgentLab"
description = "Run BrowserGym tasks and AgentLab agents on pageon instead of Chromium: register the backend in one line and try a MiniWoB++ task with typed actions."
weight = 16
[extra]
seo_title = "BrowserGym and AgentLab backend for web agent benchmarks"
group = "Interfaces"
nav = "BrowserGym"
+++

`pageon.browsergym` runs BrowserGym's task classes on pageon's engine. Observations come in
BrowserGym's formats, and actions go through pageon.

```sh
pip install "pageon[browsergym]"
```

```python
import gymnasium as gym
import pageon.browsergym

pageon.browsergym.register(replace=True)        # browsergym/* runs on pageon
env = gym.make("browsergym/miniwob.click-button")
obs, info = env.reset(seed=0)                   # axtree_object, dom_object, pageon_ax, …
obs, reward, done, *_ = env.step("click('e1')")
```

- **Bids are pageon's refs.** Nothing is written into the page; BrowserGym's `bid` attributes
  are never injected.
- **Unchanged agents.** AgentLab's preprocessing runs on every observation, and
  `register(replace=True)` is the one line an AgentLab experiment needs.
- **Actions are parsed, never executed.** BrowserGym runs a model's action string as Python;
  pageon parses it and runs only calls to action functions with literal arguments
  (`click('e5')`, `fill('e3', "it's")`, one per line). Anything else, such as an import, an
  attribute or a variable, runs nothing and comes back in `last_action_error`, so a model that a
  page has hijacked cannot run code on your machine.

`upload_file(bid, name)` uploads a file staged with `PageonEnv(files=[File("cv", path, origin)])`
by name, never a path (on a drop zone, it drops it there). `drag_and_drop(from_bid, to_bid)`
drags as a person does. `scroll(dx, dy)` scrolls with the wheel where the pointer is, as in
Chromium. Unsupported actions raise an error that says what to use instead: coordinate (`mouse_*`) actions,
`dblclick`, `focus`, `check`, `uncheck` and the tab actions (an environment has one tab).

MiniWoB's tasks are local files, so the environment lets pages open `file:` URLs by default;
pass `allow_files=False` (with `gym.make(..., allow_files=False)`) for tasks on the web.
