+++
title = "Benchmarks"
description = "pageon benchmark results: startup time, memory and tokens per page view, conformance against Chromium, and a MiniWoB++ study versus Playwright MCP."
weight = 50
[extra]
seo_title = "Browser engine benchmarks: speed, tokens, MiniWoB++"
group = "Reference"
+++

On the three fixtures below, a fresh pageon 0.15.0 process on Linux x86_64 prints a recorded page's agent view in 21 to 67 ms (median) with 39 to 127 MiB peak memory.

## Startup time, memory and tokens {#offline-timings}

A [CI run on Linux x86_64](https://github.com/hupe1980/pageon/actions/runs/52184832160) measured pageon 0.15.0 over 11 offline replays per fixture. Times are medians and include sandbox startup.

| Fixture | First view | Cold session | Peak RSS | View tokens |
| --- | ---: | ---: | ---: | ---: |
| Checkout | 21.4 ms | 25.5 ms | 39.4 MiB | 180 |
| Long list | 67.4 ms | 75.3 ms | 91.2 MiB | 17,061 |
| Modal cover | 30.4 ms | 33.2 ms | 126.7 MiB | 69 |

- **First view:** a fresh `pageon fetch --dump ax` process, start to exit.
- **Cold session:** a fresh `pageon open` through its first reply.
- **Peak RSS:** the highest resident memory the OS reported across the fetch runs, not a total over simultaneous processes.
- **View tokens:** the full view (o200k), without a budget.

Timings depend on machine load and build settings. To repeat the run, start in the repository root:

```sh
cargo build --locked --release -p pageon
F="$PWD/bench/fixtures/pages"
target/release/pageon bench "file://$F/checkout.html" "file://$F/long-list.html" \
  "file://$F/modal-cover.html" --runs 11 --json -- --allow-files
```

### Measure your own pages

```sh
pageon bench https://example.com --runs 11 --json > before.json
pageon bench https://example.com --runs 11 --against before.json
```

pageon records a URL once and replays it offline for every run.

- `--against` compares a second build with an earlier report. Keep the machine, flags and cached recordings the same: the report's SHA-256 identifies the replayed bytes, not the hardware or settings.
- `--samples` with `--json` adds the individual measurements in run order. `first_view_ms`, `cpu_ms` and `peak_rss_bytes` at one index belong to the same fetch; `cold_open_ms` and `warm_ms` come from separate runs.
- p50 is the median and p95 the nearest rank, so with 11 runs p95 is the slowest run. `memory_mb` is in MiB.
- Reports contain URLs and local paths. Keep them private.

To find where the time goes (sandbox startup, parsing, layout, capture, formatting), use the profiling commands in the [runner guide](https://github.com/hupe1980/pageon/blob/main/bench/README.md#profile-a-text-view).

### How much does a revisit save?

```sh
cd bench
uv run --locked pageon-bench revisit --pageon ../target/release/pageon --runs 7
```

| Apple M4 Pro | Time | Bytes sent by the server |
| --- | ---: | ---: |
| Cold: empty `--state-dir` | 269 ms | 601 KB |
| Warm: the directory the cold run left | 55 ms | 200 bytes (one `304`) |

The page is a local site on two origins: a document revalidated by `ETag` and 600 KB of cacheable
stylesheets and scripts, with a simulated 40 ms round trip per request (`--rtt`). Each run opens it
in a fresh browser.

## Task checks

[pageon 0.15.0 on Linux x86_64](https://github.com/hupe1980/pageon/actions/runs/52184832160) passed all 18 offline checks twice: six tasks, each through the CLI, MCP and Python. They run scripted actions on a local test page and check the effect. Dismissing a confirmation, for example, must produce no write, and accepting it exactly one. They don’t measure a model’s ability to choose an action.

```sh
cd bench
uv run python -m pageon_bench.journeys --binary ../target/release/pageon --runs 2
```

`--case confirm --surface mcp` runs one check. `--json` adds step timings, token counts and sampled memory.

## Observation formats on MiniWoB++

**Study of November 2026** with pageon 0.0.1, pageon-bench 0.0.2 and one model. pageon’s full views succeeded in 160 of 375 episodes, Playwright MCP snapshots in 148. The difference is not statistically significant.

Each task used three paired seeds. The 95% intervals use 10,000 bootstrap samples of the 125 task means, the paired ones of per-task differences.

| Setting | |
| --- | --- |
| Tasks | MiniWoB++ through BrowserGym, 125 tasks × 3 runs = 375 episodes per format, 1,875 total |
| Model | Qwen3.5-9B (4-bit), temperature 0, fixed seed, local |
| Budget | 4,000 tokens (o200k) for every format |
| Actions | `click`, `fill`, `select`, `press`, `scroll` and `done` through BrowserGym, up to 10 turns |
| Page state | Same starting seed per trial. Actions can lead to different later states. |

| Format | Success | 95 % CI | Tokens/step | Invalid actions |
| --- | --- | --- | --- | --- |
| **pageon (full views)** | **0.427** | [0.355, 0.501] | 155.6 | 0.198 |
| pageon (diffs) | 0.408 | [0.336, 0.483] | 106.9 | 0.173 |
| Playwright MCP snapshot | 0.395 | [0.320, 0.472] | 157.9 | 0.111 |
| BrowserGym AXTree | 0.344 | [0.272, 0.419] | 347.3 | **0.042** |
| browser-use 1.0 | 0.240 | [0.173, 0.309] | **93.5** | 0.296 |

Paired differences (pageon full views minus the baseline), with tokens measured on real pages:

| Baseline | Difference | 95 % CI | Tokens on real pages |
| --- | --- | --- | --- |
| Playwright MCP | +3.2 points | [−3.2, +9.9] | 0.27× |
| BrowserGym | +8.3 points | [+1.9, +14.9] | 0.16× |
| browser-use 1.0 | +18.7 points | [+12.8, +24.8] | 1.02× |

The interval for Playwright MCP includes zero, so this study establishes neither superiority nor equivalence. The other two intervals favor pageon. Diffs used 31% fewer tokens per step than full views.

The token ratios are medians of per-page ratios on 11 separate, untruncated captures of real pages.

Invalid actions are the fraction of turns with an unparseable reply or an unresolved target. Of 211 such turns for full views, 56 had invalid replies and 155 failed during target resolution. Three tasks accounted for 90 of those lookup failures. The command set lacks drag and direct coordinate actions. All tasks remain in the denominator.

### Run a new comparison

The runner requests one action per observation and uses the same prompt across formats; the study above allowed several commands per turn. Compare only runs that use the same protocol.

```sh
cd bench
uv run pageon-bench setup            # once: Chromium and MiniWoB++, pinned
mrun serve --model qwen3.5           # or any OpenAI-compatible local server
uv run --locked --extra baselines pageon-bench smoke --model qwen3.5
```

The [runner guide](https://github.com/hupe1980/pageon/blob/main/bench/README.md#run) covers resumable
runs, the comparison across two model families, how to read the report, and spatial actions
(`--spatial`).

## Engine conformance

Run each command in the repository root.

| Suite | Result | Command |
| --- | --- | --- |
| html5lib tree construction | 1,787/1,792, the same as html5ever's reference | `cargo test -p pageon-dom --test html5lib` |
| Web Platform Tests: roles · names | 323/323 · 562/572 | `cargo test -p pageon-ax --test wpt -- --nocapture` |
| WPT cookies (`http-state`) | 161/161 | `cargo test -p pageon-net --test http_state -- --nocapture` |
| Layout vs Chromium (20 pages) | 98.4% of 3,247 matched boxes within 2 px, all within 8 px | [below](#how-accurate-is-the-layout) |
| Screenshots vs Chromium 158 | Mean SSIM 0.985 over 16 local pages, lowest 0.941 | `cd bench && uv run --locked pageon-bench paint-parity` |
| MiniWoB++ task pages | 129/130 start without a script error | `cargo test -p pageon --test miniwob -- --nocapture`, after `pageon-bench setup` |
| Puppeteer · Playwright · BiDi suites | pass in the sandbox and in-process | `node --test` in `conformance/puppeteer` and `conformance/playwright` |

### How accurate is the layout?

The geometry test compares all four edges of each box with Chromium at 1280×720 with JavaScript disabled.

- One page, the long list, contributes 3,004 of the 3,247 boxes.
- All 24 table boxes and 13 boxes on the mixed-size text page match within 2 px.
- All six boxes on the multilingual page are within 8 px and none within 2 px: Chromium can use different system fonts.
- One paragraph inside a closed `<details>` element has no matching box and is excluded.


```sh
cargo test --locked --release -p pageon-layout --test geometry -- --nocapture
```

## Compare pageon and Chromium

[Record a page](@/docs/replay.md) as `ep.json` in the repository root with a single `fetch` of a public page. With the release build on your PATH, run:

```sh
cd bench
uv run --locked playwright install chromium
uv run --locked pageon-bench engines ../ep.json --runs 5 --json
```

Both engines start fresh for every run and get the recorded responses. Requests that are not in the recording fail.

| | pageon | Chromium |
| --- | --- | --- |
| Input | `fetch --dump ax` on the recording | Playwright’s HAR routing |
| Timer ends | At process exit | When Playwright returns an accessibility snapshot after load |

CPU and memory cover each engine’s process tree, without the Python harness and the Playwright driver.
