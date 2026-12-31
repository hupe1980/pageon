+++
title = "Record, replay and reset"
description = "Record browser responses and actions, replay a session offline, compare results with a live site and reset to a recorded step."
weight = 40
[extra]
seo_title = "Record, replay and reset browser sessions"
group = "Reproducible sessions"
nav = "Record & replay"
+++

pageon records a browser session (responses, clock, randomness and actions) to one JSON file and replays it offline, step by step.

| Command | Use it to |
| --- | --- |
| `pageon replay FILE` | Check that every recorded step reaches the same page |
| `pageon replay FILE --live` | Check whether the live site has changed |
| `--replay FILE` on a browsing command | Serve responses from the recording by method and URL, as fixtures |

## Record

```sh
pageon fetch https://shop.example/login --act "type e3 ada" --act "click e5" --record ep.json
pageon mcp --record session.json
```

Keep recordings private. The JSON includes page content, request and response bodies,
realtime messages, timing, random draws and step inputs. Redaction covers known secrets
and selected credential parameters. Other sensitive content can remain.

- **Format.** Step replay, reports and workflow compilation read recording format **v2**. A v1 file
  works only as a fixture with `--replay`.
- **Integrity.** An incomplete file is rejected: the reader checks the counts of steps, HTTP
  exchanges, clock readings, random draws and realtime events. Anyone who can edit a file can
  edit its counts too, so verify its source before a live run.
- **Interrupted sessions.** A sandbox timeout or budget overrun makes the recording incomplete.
  Check any pending write before starting another run.
- **Size.** Files hold up to **64 MiB** of JSON, with a separate 64 MiB budget for the decoded
  content, which many small entries can exhaust first. Record a shorter session, or raise the
  decoded budget with Rust's `Log::load_with_limit`.
- **Saving.** The target must be a regular file in a writable directory, not a symbolic link. It is
  replaced only when the new recording is complete, so after a failed save it still holds the
  earlier run.

## Replay

```sh
pageon replay ep.json            # ✓ per step; exit 5 at the first divergence
pageon replay ep.json --to 1     # the agent view as it was at step 1
pageon replay ep.json --live     # the same steps against the live site: has it changed?
pageon replay ep.json --live --approve   # …and ask before re-sending each write
```

Offline replay and reset give each request of a step the recorded answer with the same method,
URL including query order, body bytes, origin, frame, document generation and destination. A
fingerprint compares `Accept`, `Content-Type` and the headers named by `Vary` without storing
them as text. Answers arrive in the recorded order and as late on the page's clock, so a page
that shows answers as they come looks the same. A request the policy refused is refused again.

| Exit | Meaning | Next step |
| --- | --- | --- |
| 0 | All requested steps matched | Check the live outcome separately |
| 2 | Invalid input or unsupported recording | Check the file, version and step range |
| 5 | The replay diverged | Inspect the first reported step and field |

Each step runs again in the tab it ran in: a window, a file or a tab of the agent. Tabs that were
closed close at the same point.

The report names the request: `GET https://shop.example/api is not in the recording`, or `…: the
request body is not the recorded one`. Query strings are left out. A page mismatch shows a diff
of the agent view.

A request that carried a vault secret cannot be replayed from a file, even if you supply the
secret again: the file does not hold it. In the session that typed it, a reset works. You can
still [compile a workflow](@/docs/workflows.md) from steps with a withheld vault submission. Use synthetic data for offline tests.

How the fields named by `Vary` are compared:

| Field | Compared by |
| --- | --- |
| `Accept-Language`, `Accept-Encoding`, `Origin`, `User-Agent`, `Access-Control-Request-Method`, `Access-Control-Request-Headers`, `Sec-Fetch-Site`, `Sec-Fetch-Mode`, `Sec-Fetch-Dest` | Value |
| Any other (`Cookie`, `Authorization`, `RSC`, `X-Requested-With`, …) | Whether the request sent it. The value is neither fingerprinted nor stored |
| `*` and malformed names | Nothing to compare |

A live replay uses the current command's network, robots, identity and profile
settings. Writes are held unless you explicitly approve them. A read can still
have external effects.

Realtime connections replay offline too: messages arrive at their recorded times, and a reply
waits until the replayed page has sent its question. A connection still open when a reset or
replay ends is closed: a live socket cannot be resumed.

## What a run cost

In sessions (`pageon open`, MCP, Python), every reply records what it cost: the tokens of the text
the model read (o200k), the call's wall time, and the time on the page's clock while it settled.
`--report` prints them from the recording, without re-running it. Recordings of `pageon fetch`
carry no costs.

```text
$ pageon replay run.rec.json --report
step  tokens  wall ms  page ms  action
   0     612       84      120  open https://shop.example/
   1     143       12      300  click e5
   2      58        9        0  type e3 "secret://shop"

3 steps: 813 tokens, 105 ms wall, 420 ms on the page's clock
tokens   p50 143  p95 612  p99 612  max 612
wall ms  p50 12  p95 84  p99 84  max 84
page ms  p50 120  p95 300  p99 300  max 300
```

With `pageon mcp --structured` each reply carries the same as `structuredContent.cost` (`tokens`, `wall_ms`,
`virtual_ms`), so a host can stop a task past its budget; OpenTelemetry spans carry
`pageon.reply.tokens`.

## Open a run in Playwright's trace viewer

```sh
pageon replay ep.json --trace trace.zip
npx playwright show-trace trace.zip      # or open it on trace.playwright.dev
```

The trace includes page snapshots, screenshots, console messages and recorded
requests. A divergence appears on the final action. Keep the archive private.

## Reset to a step

Use `browser_reset` in MCP or `tab.reset()` in Python to try a different action from a recorded step. pageon rebuilds the page and its refs from the recording without resending requests.

The page is rebuilt beside the current one and takes its place only when every step matched. When
one does not, the reply names it and nothing changes: go on from the page you have. Without the
sandbox there is no second process, and the page has to be opened again.

Reset only restores browser state. An order already placed on the live site still exists. Check its status before submitting again.
