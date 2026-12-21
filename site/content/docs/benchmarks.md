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

### How much time does sandbox startup take?

From the repository root, run the following command on an idle machine.

```sh
cargo test --locked --release -p pageon --test sandbox sandbox_startup -- --ignored --exact --nocapture
```

Each of 11 fresh hosts starts two independent renderers. The first and second columns show microseconds from sandbox creation through the renderer greeting. The second launch can reuse resources in the host. Neither launch loads a page. For the time a user waits for a view, use the replay benchmark above.

### Why is a text view slow?

Run this from the repository root to locate the cost.

```sh
cargo test --locked --release -p pageon --test observe_perf observation_stages -- --ignored --nocapture
```

Each row shows median microseconds for 11 fresh documents in a warm process. `parse` reads HTML, `style_layout` computes geometry, `capture` builds the accessibility snapshot using that geometry, and `ax_view` formats it within 4,000 tokens. Scripts and network access are disabled. Use replay above for startup time.

To time your own page, prefix the command with `PAGEON_PROFILE_HTML="$PWD/bench/fixtures/pages/checkout.html"`. Use an absolute path for your own UTF-8 file. Cargo runs the test in the package directory. The timer excludes file I/O. The row is labeled `local.html`, so you can share the timings without including the filename.

If `capture` dominates, run `cargo test --locked --release -p pageon-ax --lib profile_names -- --ignored --nocapture`. This isolates accessible names on a product list and on 1,000 buttons sharing one hidden label. The test reuses the layout and tree. Its times are already part of capture.

If `ax_view` dominates, run `cargo test --locked --release -p pageon-agent --test perf -- --ignored --nocapture --test-threads=1`. This measures view formatting on saved pages and first-use token counting in fresh processes for ASCII and Unicode.

If layout dominates, run `cargo test --release -p pageon-layout --test perf -- --ignored --nocapture` from the repository root. This measures 11 fresh layouts per fixture after one warm-up. It excludes process startup, HTML parsing, screenshots and output formatting. Use the full replay command above to check what changed for the caller.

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

The 95% interval for the Playwright MCP comparison includes zero. This study establishes neither superiority nor equivalence. The other two intervals favor pageon. Diffs used 31% fewer tokens per step than full views.

The token ratios are medians of per-page ratios on 11 separate, untruncated captures. On MiniWoB++ itself, full views averaged 155.6 tokens per step versus 157.9 for Playwright MCP.

Invalid actions are the fraction of turns with an unparseable reply or an unresolved target. Of 211 such turns for full views, 56 had invalid replies and 155 failed during target resolution. Three tasks accounted for 90 of those lookup failures. The command set lacks drag and direct coordinate actions. All tasks remain in the denominator.

### Run a new comparison

The published study allowed several commands per turn. The current runner requests one action per observation and uses the same prompt across formats. Compare runs using the same protocol.

```sh
cd bench
uv run pageon-bench setup            # once: Chromium and MiniWoB++, pinned
mrun serve --model qwen3.5           # or any OpenAI-compatible local server
uv run --locked --extra baselines pageon-bench smoke --model qwen3.5
```

The report separates refusals, invalid replies, unresolved targets and missing boxes.
**Observation tokens per success** counts every attempted turn, including failures.
For example, 300 tokens across two successes and one failure cost 150 tokens per success.
With no success the ratio is unavailable.

For a resumable study, supply the model build digest, family and quantization for each run.
The [two-family comparison](https://github.com/hupe1980/pageon/blob/main/bench/README.md#run)
checks full views against Playwright MCP snapshots. Both families must show a positive lower
95% bound on task success improvement and use no more observation tokens per success.
The runner relies on your model declaration. Incomplete runs cannot pass.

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
| Layout vs Chromium (19 pages) | 98.0% of 3,223 boxes within 8 px, 74.7% when each page has equal weight |
| Screenshots vs Chromium 158 | Mean SSIM 0.980 across 15 local pages |
| MiniWoB++ task pages | 124/130 run their scripts without an error |
| Puppeteer · Playwright · BiDi suites | pass in the sandbox and in-process |

The long list contributes most of the boxes. Use the per-page mean to judge consistency across layouts. For example, none of the 24 boxes in the table fixture landed within 8 px. Reproduce the breakdown from the repository root.

```sh
cargo test --locked --release -p pageon-layout --test geometry -- --nocapture
```

## Compare pageon and Chromium

From the repository root, [record a page](@/docs/replay.md) as `ep.json` with a single `fetch`. Use a public page without credentials. With the release build on your PATH, run the comparison from `bench`.

```sh
cd bench
uv run --locked playwright install chromium
uv run --locked pageon-bench engines ../ep.json --runs 5 --json
```

Each run starts fresh. pageon replays the recording through `fetch --dump ax`. Chromium receives the recorded responses through Playwright’s HAR routing. Missing requests fail.

Compare the cost of getting a usable view. The pageon timer ends at process exit. The Chromium timer ends when Playwright returns an accessibility snapshot after load. CPU and memory cover each engine’s process tree and exclude the Python harness and Playwright driver.
