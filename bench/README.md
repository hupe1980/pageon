# pageon-bench

Measure pageon: speed and memory of builds, a comparison with Chromium, live fetching on Webstone,
offline agent tasks, and observation formats with a local model. Published results are on the
[benchmarks page](https://hupe1980.github.io/pageon/docs/benchmarks/).

## Compare browser builds on the same input

From the repository root, point `BEFORE` and `AFTER` at two release binaries. Keep the machine, cache, options and run count the same.

```sh
url="file://$PWD/bench/fixtures/pages/checkout.html"
"$BEFORE" bench "$url" --runs 11 --json -- --allow-files > before.json
"$AFTER" bench "$url" --runs 11 --against before.json -- --allow-files
```

- The table shows median times and the highest fetch RSS in MiB.
- `--samples` with `--json` adds individual runs. Only fetch wall time, CPU and peak RSS at one index belong to the same process; cold session and warm timings come from separate loops.
- A skipped comparison says why. After refreshing a recording (`--refresh`), measure both builds again.
- The percentages describe these runs only. Use alternating paired trials for performance claims.
- Reports and recordings can identify the pages you visited. Keep them private.

## Compare pageon and Chromium

With a release build on your PATH, run these commands from `bench`. Use a single-page recording made with `pageon fetch URL --record ep.json`.

```sh
uv run --locked playwright install chromium
uv run --locked pageon-bench engines ep.json --runs 5 --json
```

If either engine fails, the command exits nonzero and keeps the other result. Check the [timing boundaries](https://hupe1980.github.io/pageon/docs/benchmarks/#compare-pageon-and-chromium) before interpreting differences.

## Score live fetching on Webstone

`webstone` runs LexBench-Web-Fetch (532 tasks, the harness's `category-balanced` set) through the [Webstone](https://github.com/lexmount/webstone) harness at a pinned commit, scored by the harness's own code with no model judge. It reads live sites and needs Node, uv and a pageon built with the `chrome` feature.

| Row | What runs |
| --- | --- |
| `pageon` | The defaults: an agent that says so |
| `pageon-browser` | `--profile chrome`: one Chrome 159 at the protocol layers (TLS, HTTP/2, headers, client hints). `--no-browser-profile` skips it |
| `pageon-hidden` | With `--hidden`: also reads what a page does not show, as the harness's Chromium row does |
| Chromium | The harness's own row, on the same host and day. `--no-chromium` skips it |

The pageon rows read the whole page (`fetch --dump markdown --whole-page`), as the harness scores whole pages. None checks robots.txt, which is for crawlers.

```sh
cargo build --release -p pageon --features chrome
cd bench
uv run --locked playwright install chromium
uv run --locked pageon-bench webstone --pageon ../target/release/pageon
```

The run goes to `runs/webstone-<date>/`:

| File | Holds |
| --- | --- |
| `run.json` | Versions, host, each row's flags and the tasks left out |
| `tasks.jsonl` | One line per task and engine: URL, verdict, cause and timing. Never headers, cookies or bodies |
| `summary.md` | Every category and both totals, with and without the access-restricted (bot-protected) tasks, failures by cause, and the tasks another engine passed |

- 16 image and video tasks that the harness's preflight refuses for every engine are left out.
- `--cases ID,…` runs a subset, which is no headline result.
- `--shards N` sets the harness processes that run side by side (default 6).
- The runner replaces one pattern of the harness's scorer, which can stall a run for hours on padded tables, with an equivalent one that runs in linear time. `run.json` names both.

## Measure sandbox startup

Run this from the repository root on an idle host.

```sh
cargo test --locked --release -p pageon --test sandbox sandbox_startup -- --ignored --exact --nocapture
```

Each of 11 fresh test processes launches two sandboxed renderers in sequence; the second can reuse process-local resources. The timer runs from `Sandbox::new` to the protocol greeting, without host startup, teardown or page loading.

The `ready` row measures the whole call. The other rows use `Sandbox::startup()` to split it into consecutive host intervals.

| Row | Includes |
| --- | --- |
| `prepare` | Resolve the executable, prepare the policy and cage, build the command |
| `spawn` | Launch the renderer through the cage |
| `handshake` | Set up broker I/O and validate the renderer greeting |

Compare first and second medians in microseconds. Independent phase medians need not sum to the median total. The raw samples show outliers, including the first launch after a rebuild. For the full cost of a new CLI process, use `pageon bench`.

## Profile a text view

From the repository root, run the following on an idle machine.

```sh
cargo test --locked --release -p pageon --test observe_perf observation_stages -- --ignored --nocapture
```

Each row reports median microseconds across 11 fresh documents after one warm-up, without JavaScript, network and process startup:

| Column | Measures |
| --- | --- |
| `parse` | HTML parsing |
| `style_layout` | Style and layout |
| `capture` | The accessibility snapshot, using that layout |
| `ax_view` | Formatting the agent view at 4,000 o200k tokens |

Stage medians do not add up to an end-to-end median.

To profile one local page, set `PAGEON_PROFILE_HTML` to the absolute path of a UTF-8 file. External resources are ignored and the row is labelled `local.html`. For a scripted page, save the rendered HTML first.

```sh
PAGEON_PROFILE_HTML="$PWD/bench/fixtures/pages/checkout.html" cargo test --locked --release -p pageon --test observe_perf observation_stages -- --ignored --nocapture
```

### Profile one stage

Run these from the repository root with `cargo test --locked --release`, followed by `-- --ignored --nocapture`.

| Stage | Arguments | Reports |
| --- | --- | --- |
| Broker JSON | `-p pageon --lib profile_view_reply` | Median nanoseconds to encode and decode a view reply in memory, over 31 round trips |
| Formatting and token counts | `-p pageon-agent --test perf` (add `--test-threads=1` at the end) | `page_join` joins DOM, layout and accessibility data; `ax_view` is the complete view, join included |
| Page join alone | `-p pageon-agent --test perf profile_page_join` | The same two rows for the three bundled captures |
| Accessible names | `-p pageon-ax --lib profile_names` | A product list beside 1,000 buttons that share one hidden label |
| CSS serialization | `-p pageon-layout --test perf profile_snapshot_styles` | Repeated styles beside 3,000 distinct z-index values |
| Dense paragraph | `-p pageon --test observe_perf dense_inline_capture` | Capture time of 3,000 adjacent spans, without parsing and layout |
| Layout | `-p pageon-layout --test perf layout_is_fast` | Fresh layouts per fixture, without parsing and paint |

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

Six cases run through CLI sessions, raw MCP tool calls and the Python binding, without a model or an account:

| Case | Checks |
| --- | --- |
| `recover` | Recovery after a denied navigation |
| `find` | Product 777 among 800 controls |
| `read` | Reading and following a link within the default budget |
| `confirm` | Confirming once sends one write |
| `password` | A literal password is refused |
| `cover` | Recovery from a covered control |

Each worker gets a private home, one approved loopback origin, a synthetic secret handle and a 30-second deadline. A guard authorizes only the fixture origin, and the server counts POSTs independently. The checks do not exercise human approvals. Run only trusted local builds.

- **Exit code:** covers the requested cells. A filtered run cannot qualify the suite. JSON retains every trial, including unfinished cells.
- **Times:** client work through the first observation, guard startup included, then individual calls in the same session.
- **Tokens:** include returned diagnostics and retries.
- **Sampled RSS:** sums visible child processes at roughly 10 ms intervals. It can miss short peaks and double-count shared pages. Use `pageon bench` for memory decisions.
- **CI:** the Linux x86_64 job runs two full passes against a release build, 120 seconds each. The `journeys-linux-x86_64` artifact holds the JSON reports; `completion.candidate` must be 18.

To compare two binaries, add `--against /absolute/path/to/other/pageon --runs 30 --json` on an idle host. The runner alternates pairs with the same installed binding and compares only complete matrices with matching settings. Intervals use 2,000 paired bootstrap resamples of the median difference (candidate minus comparison). Treat p95 as exploratory below 100 pairs.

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
