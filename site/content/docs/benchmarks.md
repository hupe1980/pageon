+++
title = "Benchmarks"
description = "Measure pageon startup time, memory and tokens on recorded pages. Reproduce offline CLI, MCP and Python tasks and explore the MiniWoB++ study."
weight = 50
[extra]
seo_title = "Browser performance and agent task benchmarks"
group = "Reference"
+++

## Local task checks

[pageon 0.7.0 on Linux x86_64](https://github.com/hupe1980/pageon/actions/runs/50608814871/job/156160245618) passed all 18 offline checks twice. These checks exercise scripted actions across the CLI, MCP and Python. They don’t measure a model’s ability to choose an action.

To repeat them, build pageon in release mode and run this command in the repository’s `bench` directory.

```sh
uv run python -m pageon_bench.journeys --binary ../target/release/pageon --runs 2
```

The runner checks what changed after each action on a local test page. For example, dismissing a confirmation must
produce zero writes and accepting it must produce exactly one. Use `--case confirm --surface mcp`
to isolate that path, or `--json` for step timings, token counts and sampled memory.
See the [runner guide](https://github.com/hupe1980/pageon/tree/main/bench) for comparison rules.

### Offline timings

The same Linux x86_64 CI job measured pageon 0.7.0 over 11 offline replays per fixture. The first view and cold session measurements include sandbox startup. First view measures a fresh `fetch --dump ax` process. Cold session measures a fresh `open` through its first reply. Times are medians. Peak memory is the maximum reported by the benchmark.

| Fixture | First view | Cold session | Peak memory | View tokens |
| --- | ---: | ---: | ---: | ---: |
| Checkout | 25.0 ms | 29.3 ms | 41.2 MiB | 180 |
| Long list | 113.6 ms | 153.0 ms | 72.1 MiB | 17,061 |
| Modal cover | 38.1 ms | 40.6 ms | 83.6 MiB | 69 |

The table counts full output. Timings depend on machine load and build settings. Journey tests use the agent’s default observation budget. To reproduce the engine run, start in the repository root.

```sh
cargo build --locked --release -p pageon
F="$PWD/bench/fixtures/pages"
target/release/pageon bench "file://$F/checkout.html" "file://$F/long-list.html" \
  "file://$F/modal-cover.html" --runs 11 --json -- --allow-files
```

For a second build, save the first report to `before.json` and replace `--json` with `--against before.json`. Keep the same machine, flags and cached recordings. The SHA-256 fingerprint identifies replay bytes. It cannot verify hardware or runtime settings. A percentage alone does not establish a speedup.

## Observation formats on MiniWoB++

**Historical study (November 2026).** This comparison used pageon 0.0.1 and pageon-bench 0.0.2 with one model. Full views succeeded in 160 of 375 episodes. Playwright MCP snapshots succeeded in 148.

Each task used three paired seeds. The 95% intervals use 10,000 bootstrap samples of the 125 task means. Each paired interval uses per-task differences.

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
| pageon (diffs) | 0.408 | [0.336, 0.483] | **106.9** | 0.173 |
| Playwright MCP snapshot | 0.395 | [0.320, 0.472] | 157.9 | 0.111 |
| BrowserGym AXTree | 0.344 | [0.272, 0.419] | 347.3 | **0.042** |
| browser-use 1.0 | 0.240 | [0.173, 0.309] | 93.5 | 0.296 |

Paired differences (pageon full views minus the baseline), with tokens measured on real pages:

| Baseline | Difference | 95 % CI | Tokens on real pages |
| --- | --- | --- | --- |
| Playwright MCP | +3.2 points | [−3.2, +9.9] | 0.27× |
| BrowserGym | +8.3 points | [+1.9, +14.9] | 0.16× |
| browser-use 1.0 | +18.7 points | [+12.8, +24.8] | 1.02× |

The 95% interval for the Playwright MCP comparison includes zero. This study establishes neither superiority nor equivalence. The other two intervals favor pageon. Diffs used 31% fewer tokens per step than full views.

The token ratios are medians of per-page ratios on 11 separate, untruncated captures. On MiniWoB++ itself, full views averaged 155.6 tokens per step versus 157.9 for Playwright MCP.

Invalid actions are the fraction of turns with an unparseable reply or an unresolved target. Of 211 such turns for full views, 56 had invalid replies and 155 failed during target resolution. Three tasks accounted for 90 of those lookup failures. The command set lacks drag and direct coordinate actions. All tasks remain in the denominator.

### Run a new comparison

The published study allowed several commands per turn. The current runner requests one action per observation and uses the same prompt across formats. Compare runs using the same protocol.

```sh
cd bench
uv run pageon-bench setup            # once: Chromium and MiniWoB++, pinned
mrun serve --model qwen3.5           # or any OpenAI-compatible local server
uv run --locked --extra baselines pageon-bench run --runs 3
```

The report separates invalid replies, unresolved targets and missing boxes. Filtered runs and incomplete comparisons remain inconclusive.

### Spatial actions

Add `--spatial` to the benchmark command to give every format the same viewport centers.
The runner lists visible list items, draggable elements and SVG circles, rectangles and ellipses
in the top document. Targets share the observation budget with the text.

For example, given the following row, `point 80 40` selects the second center.
`drag 20 40 80 40` moves the pointer from the first to the second with the mouse held down.

```text
20 40 li "Alpha" | 80 40 li "Beta"
```

On regular SVG grids with visible integer labels for each row and column, the runner
can also show a **Chart** block. Use `plot 20 -5` to select X = 20 and Y = −5 on those
axes. If labels are missing or ambiguous, use the displayed pixel centers instead.

Only listed centers are valid. The runner rechecks the hit and position before each gesture.
These commands apply to the comparison runner. For pageon sessions, see [typed actions](@/docs/actions.md).
Compare spatial runs separately from the published text study.

## Engine conformance

| Suite | Result |
| --- | --- |
| html5lib tree construction | 1,787/1,792, the same as html5ever's reference |
| Web Platform Tests: roles · names | 323/323 · 539/572 |
| WPT cookies (`http-state`) | 161/161 |
| Native `ax` view vs the Chromium-based view | 204/204 lines on the corpus pages |
| Layout vs Chromium (19 pages) | 96.8 % of boxes within 2 px, 98.0 % within 8 px |
| Screenshots vs Chromium 158 | Mean SSIM 0.980 across 15 local pages |
| MiniWoB++ task pages | 124/130 run their scripts without an error |
| Puppeteer · Playwright · BiDi suites | pass in the sandbox and in-process |

## Loading pages

Eight public pages (the [audit](@/docs/audit.md)'s), recorded once and replayed offline, so
every engine gets the same bytes and the network is not measured. Apple M4 Pro, release build,
median of 5 runs (`pageon bench`) or 3 (`pageon-bench engines`).

| Page | First view | Warm | CPU | Memory | Layouts |
| --- | --- | --- | --- | --- | --- |
| github.com | 1.26 s | 1.08 s | 1.25 s | 314 MB | 79 |
| bbc.com/news | 737 ms | 619 ms | 733 ms | 234 MB | 29 |
| crates.io search | 118 ms | 27 ms | 113 ms | 120 MB | 1 |
| todomvc.com | 81 ms | 7 ms | 77 ms | 100 MB | 1 |
| gov.uk | 101 ms | 17 ms | 97 ms | 111 MB | 0 |
| news.ycombinator.com | 101 ms | 20 ms | 97 ms | 100 MB | 0 |
| docs.python.org | 87 ms | 9 ms | 83 ms | 104 MB | 2 |
| rust-lang.org | 81 ms | 5 ms | 77 ms | 99 MB | 0 |

First view is a `pageon fetch --dump ax` process, caged, start to exit; warm opens the page in
a started process; memory is the largest process; layouts are those the page's scripts forced.

Beside Chromium's headless shell (Playwright 1.65, the same recordings served as a HAR),
from launch to Playwright's AI snapshot, CPU and memory summed over each engine's processes:

| Page | pageon first view · CPU · memory | Chromium first view · CPU · memory |
| --- | --- | --- |
| github.com | 1.28 s · 1.24 s · **375 MB** | **574 ms · 0.69 s** · 480 MB |
| bbc.com/news | 742 ms · 0.72 s · **263 MB** | **442 ms · 0.72 s** · 427 MB |
| crates.io search | **124 ms · 0.10 s · 137 MB** | 160 ms · 0.20 s · 277 MB |
| todomvc.com | **99 ms · 0.06 s · 117 MB** | 163 ms · 0.19 s · 296 MB |
| gov.uk | **108 ms · 0.08 s · 129 MB** | 177 ms · 0.23 s · 324 MB |
| news.ycombinator.com | **104 ms · 0.08 s · 116 MB** | 157 ms · 0.19 s · 298 MB |
| docs.python.org | **108 ms · 0.07 s · 120 MB** | 169 ms · 0.21 s · 322 MB |
| rust-lang.org | **96 ms · 0.06 s · 116 MB** | 161 ms · 0.20 s · 290 MB |

**What this shows.** On documents and light apps pageon reaches its view in about two thirds of
Chromium's time, with under half its CPU and memory. On heavy script apps Chromium is
faster (2× on GitHub): its JIT tiers and threads pay off, and GitHub forces 79 layouts while
loading. Memory stays lower on every page.

```sh
pageon bench https://github.com https://news.ycombinator.com      # recorded once, then offline
cd bench && uv run pageon-bench engines ~/.cache/pageon/bench/*.rec.json --pageon "$(which pageon)"
```

## Speed

Release build on an Apple M4 Pro (lookahead on Linux), in the sandbox unless noted:

| Operation | Time |
| --- | --- |
| Click (action, settle, outcome) | 2.2 ms |
| Viewport screenshot (PNG, in-process) | 1.7 ms |
| Lookahead on a fork (Linux) | 5.2 ms |
| Reset to step 3 | 11 ms |
| Workflow step (in-process) | 1.0 ms |
| WebMCP tool call (in-process) | 0.07 ms |
| MiniWoB++ step through BrowserGym | 9 ms |
