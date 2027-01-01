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

```sh
pageon lookahead "select e7 Express" "click e12"
```

Over MCP, with `pageon mcp --tools core,lookahead`:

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

A branch uses the state of the page and sends nothing. In a session with `--replay`, the
fixture can also supply the next matching read; a miss is not retried live. Branches
cannot open realtime connections, resolve secrets, use passkeys or access staged files.

A Rust host can explicitly enable live reads with `Sandbox::allow_live_lookahead(true)`.
`live_reads` in the result says whether it is on. Even a GET can affect a server.
The CLI and MCP server have no switch for it.

A branch has at most ten seconds of work within the command budget. A branch that
reaches it returns `timed_out`; an unresponsive one can end the session. Even offline
lookups count toward the [sandbox request limit](@/docs/security.md#sandbox-limits).

Lookahead requires the sandbox. Shell sessions (`pageon open`), Python and TypeScript offer it, `pageon mcp` when `--tools` names it.
A Rust host turns it on with `SandboxOptions { lookahead: true, ..Default::default() }`. To return to an earlier
step, use [reset](@/docs/replay.md#reset-to-a-step).
