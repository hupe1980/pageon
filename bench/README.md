# pageon-bench

## Compare browser builds on the same input

Use two builds that report `recording_sha256`. Keep the cache, machine, options and run count the same. From the repository root, point `BEFORE` and `AFTER` at two release binaries. Keep the report and recordings private. They can identify the pages you visited.

```sh
url="file://$PWD/bench/fixtures/pages/checkout.html"
"$BEFORE" bench "$url" --runs 11 --json -- --allow-files > before.json
"$AFTER" bench "$url" --runs 11 --against before.json -- --allow-files
```

A skipped comparison includes a reason. If you refresh the recording, collect both measurements again. The percentages describe these runs only. Use alternating paired trials for performance claims.

## Check a local build

From the repository root, build the binary and run the offline journeys. Dependency installation may need network access.

```sh
cargo build --locked --release -p pageon
cd bench
uv sync --locked
uv run python -m pageon_bench.journeys --binary ../target/release/pageon --runs 2 --json > journeys.json
uv run python -m pageon_bench.journeys --binary ../target/release/pageon --case password --surface cli
PAGEON_BIN="$PWD/../target/release/pageon" uv run pytest -q tests/test_journeys.py
```

The six cases check recovery after denied navigation, Product 777 among 800 controls,
reading and following a link within the default budget, confirming once, refusing a literal
password and recovering from a covered control. Each runs through CLI sessions, raw MCP
tool calls and the Python binding. No model or account is required. Each worker gets
a private home, one approved loopback origin, a synthetic handle and a 30-second deadline.
A fixture counts POSTs. Confirmation tests authorize that fixture in advance. These checks
do not exercise human approvals. Run only trusted local builds.

The Linux x86_64 CI job runs two full passes against a release build. Each pass has a
120-second limit. The `journeys-linux-x86_64` artifact contains a JSON report for each
attempt. Check `completion.candidate` for 18 successful cells and `elapsed_ms` for the
wall time of the matrix, including worker setup and teardown.

The exit code covers the requested cells. A filtered rerun cannot qualify the suite.
Use the case, surface and first failing step to reproduce an error. JSON retains every
trial including unfinished cells. Times include client work through the first observation
(including the refused open in recover), then individual calls in the same session.
Token totals include returned diagnostics and retries. Sampled RSS sums visible child
processes including the detached CLI session at roughly 10 ms intervals. It can miss
short peaks and double-count shared pages. Use the engine benchmark for memory decisions.

Add `--against /absolute/path/to/other/pageon --runs 30 --json` on an idle host for
alternating pairs with the same installed binding. Only complete matrices with matching
settings qualify. Intervals use 2,000 paired bootstrap resamples of the median difference
(candidate minus comparison). Keep p95 exploratory below 100 pairs. The runner makes no
cross-host ranking or overall speed claim.

## Observation format study

Compare observation formats on MiniWoB++ through BrowserGym using a local model. Record the browser, model and adapter versions with each run.

| Format | Source |
| --- | --- |
| `pageon_full`, `pageon_diff` | pageon's `ax` view (`crates/pageon-agent`) |
| `playwright_mcp` | Playwright's `page.aria_snapshot(mode="ai")`, the snapshot Playwright MCP sends |
| `browsergym` | BrowserGym's `flatten_axtree_to_str` |
| `browser_use` | browser-use 1.0's own `state()` code |

### Comparison controls

- **Same page state.** Each format starts with the same task seed. Its actions determine subsequent states.
- **Same model and prompt.** One model and one prompt serve every format.
- **Same budget.** Every format is cut to the same o200k budget.
- **Same actions.** Each turn sends one of `click`, `fill`, `select`, `press`, `scroll` or `done`. Drag and coordinate-only tasks remain in the denominator for the default text protocol.

## Run

```sh
uv run pageon-bench setup                       # once: Chromium + MiniWoB++ (pinned)
mrun serve --model qwen3.5                      # or any OpenAI-compatible local server
uv run --locked --extra baselines pageon-bench smoke
uv run --locked --extra baselines pageon-bench run --runs 3
uv run pageon-bench gate runs/RUN_ID              # exit 0 PASS · 3 FAIL · 4 INCONCLUSIVE
```

`report.md` lists success, paired intervals, token counts, cache hits and action errors. In
`report.json`, inspect `unknown_refs_by_task` and `resolution_failures` to distinguish unknown,
stale and covered targets. Older batch runs group those failures together.

The gate reads the episode log again. Filtered runs, fewer than three repeats, infrastructure
failures, duplicates, missing trials and seed mismatches are inconclusive. Resume with the same
settings and dependencies. Use a new `--run-dir` when changing the protocol or repairing a
broken run. Token sizes are measured once when a new run starts.

## Spatial actions

Use `--spatial` to test point selection and list reordering with the same extra information
for every format. Start the model as above, then run a focused check.

```sh
uv run --locked --extra baselines pageon-bench run --spatial --tasks drag-items --runs 1
```

The observation lists up to 48 visible centers in the top document, grouped by row.
Copy a displayed pair into `point X Y` or two pairs into `drag X1 Y1 X2 Y2`. Coordinates
are viewport CSS pixels measured from the top left. The runner checks both endpoints again
before sending input. The map uses at most half the observation budget. Its cost is included
in tokens per step. Offline text-only ratios are unavailable for spatial runs.

When a chart lists axes, use `plot X Y` with the printed values. For example, `plot 20 -5`
selects the intersection of column 20 and row −5. The runner needs a regular SVG grid
of at least three rows and three columns with unambiguous integer labels on both axes.
It checks the labels again before clicking. For pixel actions on these grids, combine
any listed pixel X with any listed pixel Y. Compare only runs with the same protocol.

To verify actual fixture rewards with a scripted controller, install the fixtures and Chromium
with `pageon-bench setup`, then run the following without a model.

```sh
PAGEON_TEST_CHROMIUM=1 PAGEON_TEST_MINIWOB=1 uv run --locked --extra baselines pytest -q tests/test_spatial.py
```

## Other commands

| Command | Purpose |
| --- | --- |
| `observe <url or capture> --all` | Every format side by side, with token counts |
| `capture <url> -o file` | Capture a real page for the corpus (honours robots.txt) |
| `corpus` | Rebuild the constructed corpus from `fixtures/` |
| `paint-parity [--out PATH]` | Compare screenshots with Chromium and write Markdown to stdout or a file |
| `fidelity` | Check the baseline reproductions against their reference implementations |

## Development

```sh
uv run pytest           # statistics, gate rule, action parsing; no browser, no model
uv run ruff check src tests
```
