+++
title = "Preview actions offline"
description = "Preview browser actions on a sandboxed copy of the page with pageon lookahead: see predicted changes, held writes and missing resources before acting."
weight = 41
[extra]
seo_title = "Lookahead: preview browser actions before an agent acts"
group = "Reproducible sessions"
+++

Lookahead runs actions on a copy of the sandboxed page. The current tab, cookies,
references and recording keep their original state. A prediction cannot confirm a purchase
or any other server-side effect.

```json
{"name": "browser_lookahead", "arguments": {"actions": ["select e7 Express", "click e12"]}}
```

| Result | Meaning |
| --- | --- |
| `observation` | Predicted changes since your last observation |
| `pending` | The branch stopped before a write or outgoing frame |
| `unavailable` | A resource was missing or disallowed. There is no prediction |
| `timed_out` | The branch reached its deadline |
| `error` | An action failed |

```python
look = tab.lookahead(["click e12"])
if look.pending:
    print("Held", look.pending["method"])
elif look.unavailable:
    print("Preview needs an unavailable resource")
else:
    print(look)
```

The default uses local page state. An unrestricted replay fixture can also supply the
next matching read from a private cursor. A miss never triggers a live retry. Branches
cannot open realtime connections, resolve secrets, use passkeys or access staged files.

A Rust host can explicitly enable live reads with `Sandbox::allow_live_lookahead(true)`.
Check `live_reads` to see whether that option is enabled. Even a GET can affect a server.
The CLI and MCP tools provide no switch to grant this permission.

A branch has at most ten seconds of work within the command budget. A cooperative
stop returns `timed_out`. An unresponsive branch can end the session. Even offline
lookups count toward the [sandbox request limit](@/docs/security.md#sandbox-limits).

Lookahead requires the sandbox. `pageon mcp`, shell sessions (`pageon open`) and Python offer it.
A Rust host turns it on with `SandboxOptions { lookahead: true, ..Default::default() }`. To return to an earlier
step, use [reset](@/docs/replay.md#reset-to-a-step).
