# pageon-bench

Measure pageon: speed and memory of builds, a comparison with Chromium, live fetching on Webstone
and offline agent tasks. Published results are on the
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

## Other commands

| Command | Purpose |
| --- | --- |
| `setup` | Install Chromium and the pinned MiniWoB++ pages that pageon's own tests load |
| `capture <url> -o file` | Capture a real page for the corpus (honours robots.txt) |
| `corpus` | Rebuild the constructed corpus from `fixtures/` |
| `paint-parity [--out PATH]` | Compare screenshots with Chromium and write Markdown to stdout or a file |
| `revisit` | First view cold and warm from the state directory's HTTP cache |
| `geometry-oracle`, `scroll-oracle` | Refresh Chromium's reference values for the layout tests |

## Development

```sh
uv run pytest           # no browser, no model
uv run ruff check src tests
```
