+++
title = "Record, replay and reset"
description = "Record browser responses and actions, replay a session offline, compare results with a live site and reset to a recorded step."
weight = 40
[extra]
seo_title = "Record, replay and reset browser sessions"
group = "Reproducible sessions"
nav = "Record & replay"
+++

pageon records a browser session (responses, clock, randomness and actions) to one JSON file and replays it offline, step by step. Use `pageon replay FILE` to check a recorded session offline. Use `--replay FILE` on a browsing command to look up fixture responses by method and URL. Neither reverses actions sent to a live site.

## Record

```sh
pageon fetch https://shop.example/login --act "type e3 ada" --act "click e5" --record ep.json
pageon mcp --record session.json
```

Keep recordings private. The JSON includes page content, request and response bodies,
realtime messages, timing (including how long each answer took, so a replay delivers it as
late), random draws and step inputs. Redaction covers known secrets
and selected credential parameters. Other sensitive content can remain.

Step replay, reports and workflow compilation read recording format **v2**. A v1 file
works only as a fixture with `--replay`.

The reader checks the final counts for steps, HTTP exchanges, clock readings,
random draws and realtime events. It rejects missing counts and inconsistent step
positions. These checks detect incomplete files. Anyone who can edit a file can also
edit its counts, so verify its source before a live run.

A sandbox timeout or budget overrun makes the active recording incomplete.
Check any pending write before starting another run.

Recordings use compact JSON up to **64 MiB**, including escaping and the final
newline. Choose a regular file in a writable directory. The writer rejects symbolic
links and replaces the file only after the new recording is complete. If saving fails,
an older file at that path still describes the earlier run.

Imports have a 64 MiB JSON cap and a separate 64 MiB decoded budget. Many small
entries can exhaust the budget even in a smaller file. Record a shorter session
or use Rust's `Log::load_with_limit` to adjust the decoded budget.

## Replay

```sh
pageon replay ep.json            # ✓ per step; exit 5 at the first divergence
pageon replay ep.json --to 1     # the agent view as it was at step 1
pageon replay ep.json --live     # the same steps against the live site: has it changed?
pageon replay ep.json --live --approve   # …and ask before re-sending each write
```

Offline replay and reset compare the next request at each step. They check method,
URL including query order, body bytes, origin, frame, document generation and
destination. A fingerprint compares `Accept`, `Content-Type` and supported headers
named by `Vary` without storing those request headers as text.

| Exit | Meaning | Next step |
| --- | --- | --- |
| 0 | All requested steps matched | Check the live outcome separately |
| 2 | Invalid input or unsupported recording | Check the file, version and step range |
| 5 | The replay diverged | Inspect the first reported step and field |

For example, `exchange 2: request body` means the third request had different or
redacted bytes. Use synthetic data when recording a reproducible test. A page
mismatch shows a diff of the agent view.

If a request carries a vault secret or an explicit authorization header, the recording
lacks a replayable identity. Validation stops before the first step, even if you supply
the secret again. You can still [compile a workflow](@/docs/workflows.md) from steps with a withheld vault submission. Use synthetic data for offline tests.

Selectors whose values are public are compared by value: `Accept-Language`,
`Accept-Encoding`, `Origin`, `User-Agent`, the CORS preflight fields
`Access-Control-Request-Method` and `Access-Control-Request-Headers`, and the fetch
metadata fields `Sec-Fetch-Site`, `Sec-Fetch-Mode` and `Sec-Fetch-Dest`. Any other field
a response varies on (`Cookie`, Next.js's `RSC`, `X-Requested-With`) is compared by whether
the request sent it, never by what it sent: its value is not fingerprinted and not stored.
`Vary: *` names no field and adds nothing to compare. Malformed field names are refused.
The comparison covers headers at the engine's fetch boundary.
A response from a live server can still differ.

A live replay uses the current command's network, robots, identity and profile
settings. Writes are held unless you explicitly approve them. A read can still
have external effects.

Realtime connections replay offline too: messages arrive at their recorded times, and a reply
waits until the replayed page has sent its question. A connection still open when a reset or
replay ends is closed: a live socket cannot be resumed.

## What a run cost

Every reply records what it cost: the tokens of the text the model read (o200k), the call's
wall time, and the time on the page's clock while it settled. `--report` prints them from the
recording, without re-running it:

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

Over MCP each reply carries the same as `structuredContent.cost` (`tokens`, `wall_ms`,
`virtual_ms`), so a host can stop a task past its budget; OpenTelemetry spans carry
`pageon.reply.tokens`.

## Open a run in Playwright's trace viewer

```sh
pageon replay ep.json --trace trace.zip
npx playwright show-trace trace.zip      # or drop it on trace.playwright.dev
```

The trace includes page snapshots, screenshots, console messages and recorded
requests. A divergence appears on the final action. Keep the archive private.

## Reset to a step

Use `browser_reset` in MCP or `tab.reset()` in Python to try a different action from a recorded step. pageon rebuilds the page and its refs from the recording without resending requests.

Reset only restores browser state. An order already placed on the live site still exists. Check its status before submitting again.
