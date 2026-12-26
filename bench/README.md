# pageon-bench

## Compare browser builds on the same input

Use two builds that understand the same recording format and report `recording_sha256`. Refresh v1 caches before collecting a v2 baseline. Keep the cache, machine, options and run count the same. From the repository root, point `BEFORE` and `AFTER` at two release binaries. Keep the report and recordings private. They can identify the pages you visited.

```sh
url="file://$PWD/bench/fixtures/pages/checkout.html"
"$BEFORE" bench "$url" --runs 11 --json -- --allow-files > before.json
"$AFTER" bench "$url" --runs 11 --against before.json -- --allow-files
```

Add `--samples` alongside `--json` to inspect individual runs. The table shows median times and the highest fetch RSS in MiB. Only fetch wall time, CPU and peak RSS belong to the same process at each index. Cold session and warm timings come from separate loops.

A skipped comparison includes a reason. If you refresh the recording, collect both measurements again. The percentages describe these runs only. Use alternating paired trials for performance claims.

## Compare pageon and Chromium

With a release build on your PATH, run these commands from `bench`. Use a single-page recording made with `pageon fetch URL --record ep.json`.

```sh
uv run --locked playwright install chromium
uv run --locked pageon-bench engines ep.json --runs 5 --json
```

If either engine fails, the command exits nonzero and keeps the other result. Check the [timing boundaries](https://hupe1980.github.io/pageon/docs/benchmarks/#compare-pageon-and-chromium) before interpreting differences.

## Score live fetching on Webstone

`webstone` runs LexBench-Web-Fetch (532 tasks, the harness's `category-balanced` set) through the [Webstone](https://github.com/lexmount/webstone) harness at a pinned commit, scored by the harness's own code with no model judge. pageon runs twice beside Chromium on the same host and day: `pageon` with its defaults (an agent that says so), and `pageon-browser` as a person's visit (`--profile chrome`: Chrome 159 at every layer). Neither checks robots.txt, which is for crawlers. Both rows read the whole page (`fetch --dump markdown --whole-page`, scrolled through, navigation and footer kept), as the harness scores whole pages. It reads live sites and needs Node, uv and a pageon built with the `chrome` feature.

```sh
cargo build --release -p pageon --features chrome
cd bench
uv run --locked playwright install chromium
uv run --locked pageon-bench webstone --pageon ../target/release/pageon
```

The run goes to `runs/webstone-<date>/`. `run.json` holds the versions, host and each row's flags. `tasks.jsonl` has one line per task and engine with the URL, verdict, cause and timing; headers, cookies and bodies are never kept. `summary.md` lists every category and both totals, with and without the access-restricted (bot-protected) tasks. Failures are grouped by cause (refused, robots, timeout, engine error, empty content, wrong region), and for each pageon row the tasks another engine passed are ranked. Tasks the pinned harness's own preflight refuses for every engine (16 image and video tasks in this edition) are left out and listed in `run.json`. `--no-browser-profile` skips the second row; `--hidden` adds the row `pageon-hidden`, which also reads what a page does not show, as the harness's Chromium row does; `--cases ID,…` runs a subset, which is no headline result. The harness scores every answer in Python under one lock, so the tasks run in 6 harness processes side by side (`--shards N`). One pattern of its scorer takes cubic time on padded tables and can stall a run for hours; the runner replaces it with one that finds the same matches in linear time, and `run.json` names both.

## Measure sandbox startup

Run this from the repository root on an idle host.

```sh
cargo test --locked --release -p pageon --test sandbox sandbox_startup -- --ignored --exact --nocapture
```

Each of 11 fresh test processes launches two sandboxed renderers in sequence. Both start from scratch. The host can reuse process-local resources for the second launch. The timer starts at `Sandbox::new` and stops after the protocol greeting. It excludes host startup, renderer teardown and page loading.

The `ready` row measures the whole call. The other rows use `Sandbox::startup()` to split it into consecutive host intervals.

| Row | Includes |
| --- | --- |
| `prepare` | Resolve the executable, prepare the policy and cage, build the command |
| `spawn` | Launch the renderer through the cage |
| `handshake` | Set up broker I/O and validate the renderer greeting |

Compare first and second medians in microseconds. Use the measured total for each launch. Independent phase medians need not sum to the median total. The raw samples show outliers, including the first launch after a rebuild. Use the same binary and host for comparisons. Use `pageon bench` above for the full cost of a new CLI process.

## Profile a text view

From the repository root, run the following on an idle machine.

```sh
cargo test --locked --release -p pageon --test observe_perf observation_stages -- --ignored --nocapture
```

Each row reports median microseconds across 11 fresh documents after one warm-up. Read across from HTML parsing to style and layout, accessibility capture with that layout, then formatting the agent view at 4,000 o200k tokens. Stage medians do not add up to an end-to-end median. The test skips JavaScript, network and process startup. Use the replay above to measure startup.

To profile one local page, set `PAGEON_PROFILE_HTML` to the absolute path of a UTF-8 file. Cargo starts the test in the package directory. The runner reads it once outside the timed section and labels the result `local.html`. It uses a fixed base URL and ignores external resources. For a scripted page, save the rendered HTML or use replay.

```sh
PAGEON_PROFILE_HTML="$PWD/bench/fixtures/pages/checkout.html" cargo test --locked --release -p pageon --test observe_perf observation_stages -- --ignored --nocapture
```

### Is the broker spending time on JSON?

Run `cargo test --locked --release -p pageon --lib profile_view_reply -- --ignored --nocapture`. The test checks the reply ID and exact text on all 31 round trips. Divide the median nanoseconds by 1,000,000 to compare with milliseconds. The test uses in-memory buffers and excludes pipe I/O.

### How much time goes into formatting and token counting?

Run `cargo test --locked --release -p pageon-agent --test perf -- --ignored --nocapture --test-threads=1`. Use the `profile_page_join` filter for the three bundled captures. Each row compares 15 builds of the joined page (`page_join`) with 15 complete stateless views at 4,000 o200k tokens (`ax_view`). Both start from a loaded capture. The view includes the join. Compare the product list with checkout, where a label can appear before its control. The real-page test measures formatting with a warm tokenizer. The first-count test times 10,000 bytes in each of two new processes. One input uses printable ASCII. The other begins with an accented letter and exercises the full split pattern.

### Is accessible naming expensive?

```sh
cargo test --locked --release -p pageon-ax --lib profile_names -- --ignored --nocapture
```

Compare the product list with 1,000 buttons pointing to one hidden label. Each row gives the median of 11 passes in microseconds. The test builds the tree and label index first and checks every name after each pass. Use the capture measurement above to check the impact on a whole snapshot. A change to how often the tree is built can affect capture time even when each naming pass costs the same.

### How much time goes into serializing CSS?

Run `cargo test --locked --release -p pageon-layout --test perf profile_snapshot_styles -- --ignored --nocapture`. Compare the repeated product list with 3,000 distinct z-index values. Each pass reads the same layout.

To include geometry and the accessibility tree, run `cargo test --locked --release -p pageon --test observe_perf dense_inline_capture -- --ignored --nocapture` on the same 3,000-span control. The reported capture time excludes parsing and layout.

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
A command guard authorizes only the fixture origin. The server counts POSTs independently. Guard startup is included in journey time. These checks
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

Start a local OpenAI-compatible server with the model you want to test. From `bench/` run

```sh
uv run pageon-bench setup
uv run --locked --extra baselines pageon-bench smoke --model "$MODEL"
```

For a resumable run, set `MODEL_SHA256` to the 64 lowercase hex digits of the exact model
artifact. Verify which weights the server is using. The runner records your declaration and
cannot attest a remote server. Use the local MiniWoB++ fixtures installed by setup.

```sh
uv run --locked --extra baselines pageon-bench run --model "$MODEL" \
  --model-family "$FAMILY" --model-digest "$MODEL_SHA256" --quantization "$PRECISION" \
  --run-dir runs/first
```

Repeat with a distinct model family and `runs/second`. Set a time and spending limit before
starting either run. `--max-hours` stops scheduling new episodes. It cannot stop a request
already in flight or enforce a provider bill.

```sh
uv run --locked --extra baselines pageon-bench compare runs/first runs/second
```

This offline command reads 3,750 trials across 125 tasks, three seeds, five formats and two
models. It compares `pageon_full` with `playwright_mcp` in that order. A pass requires a
positive lower 95% bound on paired task success and no higher observation tokens per success
in both families. The interval uses 10,000 bootstrap samples of tasks with seed 42. Exit 0
means pass and 4 means inconclusive. The single-run `gate` is exploratory.

## Read the report

`report.md` and `report.json` count observation tokens from failed turns and failed episodes.
Three 100-token attempts with two successes cost 150 observation tokens per success.
Zero successes or missing token data make that ratio unavailable. Provider usage and elapsed
time are separate. Automatic SDK retries are disabled. Running a new turn counts again.

Resume with the same command and dependencies. A changed model, adapter, native extension or
fixture requires a new directory. Missing, duplicate or interrupted trials prevent a decisive
comparison. Reports use numbered task IDs in configuration order. Keep the configuration,
captures, model replies and error logs private.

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
| `revisit` | First view cold and warm from the state directory's HTTP cache |
| `geometry-oracle`, `scroll-oracle` | Refresh Chromium's reference values for the layout tests |

## Development

```sh
uv run pytest           # statistics, gate rule, action parsing; no browser, no model
uv run ruff check src tests
```
