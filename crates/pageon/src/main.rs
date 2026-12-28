//! The `pageon` command line.

#[cfg(unix)]
/// As the standard one, but a reader that has gone (`| head -1`) is no error.
macro_rules! println {
    ($($part:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($part)*);
    }};
}

mod bench;
mod cli;
mod crawl_cmd;
mod duration;

// mimalloc: 13 % faster parse, layout, capture and view than the macOS system allocator on
// a 1,000-item page (alternating runs), and the content process is this binary too.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use pageon::{
    Action, Budget, Dump, Effect, Env, Identity, LoadError, LoadOptions, Mode, Recording, Replay,
    Sandbox, SandboxOptions, Session, StorageState,
};
use serde_json::{Value, json};

/// A browser engine for autonomous agents.
#[derive(Parser)]
#[command(name = "pageon", version, about, propagate_version = true)]
struct Cli {
    /// The named session of open, click, view and the other session commands.
    #[arg(
        short,
        long = "session",
        value_name = "NAME",
        env = "PAGEON_SESSION",
        default_value = "default"
    )]
    session_name: String,
    #[command(subcommand)]
    command: Command,
}

// Parsed once per run: the size difference between the subcommands does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    #[cfg(unix)]
    #[command(flatten)]
    Session(cli::SessionCommand),
    /// Load a page and print it.
    ///
    /// Examples:
    ///   pageon fetch https://example.com
    ///   pageon fetch https://example.com --dump tree
    ///   pageon fetch https://example.com --dump ax --budget 2000
    ///   pageon fetch https://example.com --dump markdown
    ///   pageon fetch https://example.com --dump errors
    ///   pageon fetch https://example.com --no-js
    ///   pageon fetch https://example.com --dump requests
    ///   pageon fetch localhost:3000 --local
    ///   pageon fetch https://app.example --state state.json --save-state state.json
    ///   pageon fetch https://shop.example --origin https://shop.example --approve
    ///   pageon fetch https://example.com --act "click e3" --act "type e5 hello" --dump ax
    ///   PAGEON_SECRET_SHOP=… pageon fetch https://shop.example/login --secret shop@https://shop.example --act 'type e2 secret://shop'
    ///   pageon fetch https://example.com --record example.rec.json
    ///   pageon fetch https://example.com --replay example.rec.json   (offline)
    ///   pageon fetch https://example.com --screenshot page.png
    ///   pageon fetch https://example.com --screenshot marks.png --marks   (legend on stdout)
    ///   pageon fetch https://example.com --screenshot pay.png --ref e9   (provenance on stdout)
    #[command(verbatim_doc_comment)]
    Fetch {
        /// Allow the target's loopback origin, including its port (plus any --origin and
        /// --read-origin).
        #[arg(long, conflicts_with_all = ["private_network", "deny_network"])]
        local: bool,
        /// URL (http, https, file) or path to a local file.
        target: String,
        /// What to print [default: text, or nothing with --screenshot].
        #[arg(long, value_enum)]
        dump: Option<DumpArg>,
        /// Print records extracted with a schema (JSON or @FILE) instead of a dump.
        #[arg(long, value_name = "SCHEMA", conflicts_with = "dump")]
        extract: Option<String>,
        /// Viewport for `--dump boxes`, `ax` and `markdown`, e.g. `1280x720`.
        #[arg(long, value_name = "WxH", default_value = "1280x720", value_parser = parse_viewport)]
        viewport: pageon::Viewport,
        /// Act on the page after loading, in order (repeatable): `click e5`, `type e3 hello`,
        /// `press Enter`, `select e7 Germany`, `hover e2`, `wait 500`, `goto URL`, `back`.
        /// Refs are those of `--dump ax`.
        #[arg(long = "act", value_name = "ACTION")]
        acts: Vec<String>,
        /// Ask on the terminal before every write (POST, PUT, …) to an --origin.
        #[arg(long)]
        approve: bool,
        /// After the last --act: an expectation to check (repeatable; exit 8 when one
        /// fails): `url /done`, `see "Thanks"`, `see button "Pay"`, `no "Error"`,
        /// `request POST /orders 2xx`, `download *.pdf`.
        #[arg(long = "expect", value_name = "CHECK")]
        expect: Vec<String>,
        /// Ask for the site's Markdown rendition first (`Accept: text/markdown`), for crawls;
        /// a Markdown answer is labelled `source:server-markdown`.
        #[arg(long)]
        prefer_markdown: bool,
        /// With `--dump markdown` or `text`: the part that begins at this position, within
        /// `--budget`. The last line of a part (`@more`) names where the next begins.
        #[arg(long, value_name = "N")]
        from: Option<usize>,
        /// With `--dump markdown`: the whole page, scrolled through to its end first so
        /// content that loads in view is there, with navigation, header, footer and asides,
        /// not only the main content.
        #[arg(long)]
        whole_page: bool,
        /// With `--dump markdown`: after the visible text, also what the page holds but does not
        /// show (closed menus, dialogs), after the mark `@hidden`. Injected instructions hide
        /// there.
        #[arg(long)]
        hidden: bool,
        #[command(flatten)]
        paint: PaintArgs,
        #[command(flatten)]
        session: SessionArgs,
    },
    /// Read a site into Markdown files: one origin under a path, politely.
    ///
    /// Examples:
    ///   pageon crawl https://docs.example/guide/
    ///   pageon crawl docs.example/guide --limit 500 --out guide --state-dir ~/.cache/pageon
    ///   pageon crawl https://docs.example/ --exclude '/v1/**' --json
    ///   pageon crawl https://docs.example/ --map          (list URLs, save nothing)
    ///   pageon crawl https://docs.example/ --query "rate limits" --limit 30
    ///   pageon crawl https://docs.example/ --external --warc
    ///   pageon crawl localhost:3000 --local
    ///
    /// Writes <out>/pages/…md, <out>/index.md and <out>/manifest.jsonl (one line per URL).
    /// Crawls identify as pageon-crawler, respect robots.txt (Crawl-delay included; --robots ignore turns it off),
    /// wait at least 0.5 s between requests to a site, back off on 429/503 and never submit
    /// forms. A recrawl with --state-dir revalidates instead of downloading again.
    #[command(verbatim_doc_comment)]
    Crawl {
        /// Allow the target's loopback origin, including its port (plus any --origin and
        /// --read-origin).
        #[arg(long, conflicts_with_all = ["private_network", "deny_network"])]
        local: bool,
        /// The start URL; the crawl stays on its origin, under its directory.
        target: String,
        /// The output directory [default: ./<host>].
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Crawl into --out even though it holds another site's crawl (its pages are removed).
        #[arg(long)]
        replace: bool,
        /// Pages to save (1 to 10000).
        #[arg(long, value_name = "N", default_value_t = 100)]
        limit: usize,
        /// Links to follow from the start page (0 to 20).
        #[arg(long, value_name = "N", default_value_t = 3)]
        depth: u32,
        /// How long the crawl may run: 90s, 10m, 2h (at most 24h).
        #[arg(long, value_name = "DURATION", default_value = "10m", value_parser = duration::parse)]
        time: Duration,
        /// Only paths under this prefix [default: the start URL's directory].
        #[arg(long, value_name = "PATH")]
        prefix: Option<String>,
        /// Skip paths matching this glob: `*` within a segment, `**` across (repeatable).
        #[arg(long, value_name = "GLOB")]
        exclude: Vec<String>,
        /// Run page scripts: `auto` only for pages that are empty without them.
        #[arg(long, value_enum, value_name = "WHEN", default_value_t = ScriptsArg::Auto, conflicts_with = "no_js")]
        scripts: ScriptsArg,
        /// List URLs, save nothing: the start page's links (it is loaded once), then those
        /// llms.txt and sitemaps name.
        #[arg(long)]
        map: bool,
        /// Visit the pages most relevant to these words first (BM25 over link texts and URLs);
        /// the index lists saved pages best match first.
        #[arg(long, value_name = "WORDS")]
        query: Option<String>,
        /// Also save the pages of other sites that crawled pages link to: one hop, each site's
        /// own robots.txt and pacing; their links are not followed.
        #[arg(long)]
        external: bool,
        /// Archive every request and response as WARC/1.1 in <out>/warc/.
        #[arg(long, conflicts_with = "map")]
        warc: bool,
        /// Extract records from every saved page with a schema (JSON or @FILE) into
        /// <out>/data.jsonl, one {url, data} line per record.
        #[arg(long, value_name = "SCHEMA", conflicts_with = "map")]
        extract: Option<String>,
        /// Also save what a page holds but does not show (closed menus, dialogs), after the mark
        /// `@hidden`. Injected instructions hide there.
        #[arg(long, conflicts_with = "map")]
        hidden: bool,
        /// Print the summary (or the map) as JSON.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        session: SessionArgs,
    },
    /// How ready a page is for agents: names, actions, page tools, what the agent's view costs,
    /// access and health, scored with what to fix first.
    ///
    /// Examples:
    ///   pageon audit https://example.com
    ///   pageon audit https://example.com --json > audit.json
    ///   pageon audit localhost:3000 --local --fail-under 80   (CI)
    ///
    /// Also reads the site's /robots.txt and /llms.txt and asks for the page as Markdown,
    /// under the same options.
    #[command(verbatim_doc_comment)]
    Audit {
        /// Allow the target's loopback origin, including its port (plus any --origin and
        /// --read-origin).
        #[arg(long, conflicts_with_all = ["private_network", "deny_network"])]
        local: bool,
        /// URL (http, https, file) or path to a local file.
        target: String,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
        /// Exit 9 when the score is under this (0 to 100).
        #[arg(long, value_name = "SCORE", value_parser = clap::value_parser!(u8).range(0..=100))]
        fail_under: Option<u8>,
        #[command(flatten)]
        session: SessionArgs,
    },
    /// Measure first view, cold and warm opens, CPU time, peak RSS, layouts and tokens.
    ///
    /// Examples:
    ///   pageon bench https://news.ycombinator.com https://github.com
    ///   pageon bench ep.json --runs 10            (a recording made with --record)
    ///   pageon bench https://example.com --json --samples > before.json
    ///   pageon bench https://example.com --against before.json
    ///   pageon bench localhost:3000 --local
    ///
    /// A URL is recorded once (cached under ~/.cache/pageon/bench) and every run replays it
    /// offline. Each fresh `pageon fetch` supplies first view, CPU time and peak RSS.
    /// Cold opens start fresh sessions. Warm opens reuse one session after a warm-up.
    #[command(verbatim_doc_comment)]
    Bench {
        /// Allow the target's loopback origin, including its port (plus any --origin and
        /// --read-origin).
        #[arg(long, conflicts_with = "options")]
        local: bool,
        /// Pages: URLs, or recordings made with --record.
        #[arg(required = true)]
        pages: Vec<String>,
        /// Runs per page.
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=1000))]
        runs: u32,
        /// Record the URLs again instead of using the cached recordings.
        #[arg(long)]
        refresh: bool,
        /// Print the results as JSON.
        #[arg(long)]
        json: bool,
        /// Include individual measurements in the JSON report.
        #[arg(long, requires = "json")]
        samples: bool,
        /// Compare matching offline replays with an earlier JSON report.
        #[arg(long, value_name = "FILE", conflicts_with = "json")]
        against: Option<PathBuf>,
        /// Session options for every run, after `--` (as for `pageon fetch`).
        #[arg(last = true, value_name = "OPTIONS")]
        options: Vec<String>,
    },
    /// Re-run a recorded session and check that every step reaches the same page.
    ///
    /// Examples:
    ///   pageon fetch https://shop.example/login --act "type e3 ada" --act "click e5" --record ep.json
    ///   pageon replay ep.json              # ✓ per step; exit 0 identical, 5 diverged
    ///   pageon replay ep.json --to 1       # the agent view at step 1
    ///   pageon replay ep.json --live       # against the live site: has it changed since?
    ///   pageon replay ep.json --trace trace.zip && npx playwright show-trace trace.zip
    ///
    /// Offline replays serve every request from the recording; nothing leaves the machine.
    #[command(verbatim_doc_comment)]
    Replay {
        /// A recording made with --record (by `pageon fetch --act` or `pageon mcp`).
        file: PathBuf,
        /// Stop after this step and print the page as it was then (see --dump).
        #[arg(long, value_name = "N")]
        to: Option<usize>,
        /// Re-run against the live network instead of the recording, under this command's
        /// options (not the recording's). Recorded writes are held: refused, or asked with
        /// --approve.
        #[arg(long)]
        live: bool,
        /// With --live: ask on the terminal before each recorded write instead of refusing it.
        #[arg(long, requires = "live")]
        approve: bool,
        /// With --to: what to print [default: ax].
        #[arg(long, value_enum)]
        dump: Option<DumpArg>,
        /// Also write a Playwright trace of the replay (actions, pages, network, console).
        #[arg(long, value_name = "FILE")]
        trace: Option<PathBuf>,
        /// Print what each step cost (tokens, wall and page time) with totals and
        /// p50/p95/p99, from the recording, without re-running it.
        #[arg(long, conflicts_with_all = ["to", "live", "trace"])]
        report: bool,
        #[command(flatten)]
        session: SessionArgs,
    },
    /// Serve a sandboxed browser to an agent over MCP (stdio, or Streamable HTTP with --http).
    ///
    /// Add it to an agent host:
    ///   Claude Code:     claude mcp add pageon -- pageon mcp
    ///   Claude Desktop, Cursor (mcpServers in their JSON config):
    ///     "pageon": { "command": "pageon", "args": ["mcp"] }
    ///   Over HTTP:       pageon mcp --http 8931, then add the printed URL
    ///
    /// Protocol: MCP 2026-07-28 (no handshake) and 2024-11-05 … 2025-11-25 (initialize).
    ///
    /// Tools (--tools picks groups; default core = read, act, recover, page, people):
    ///   read      browser_open, browser_observe, browser_view, browser_find, browser_tabs,
    ///             browser_screenshot
    ///   act       browser_click, browser_type, browser_press, browser_select, browser_paste,
    ///             browser_hover, browser_drag, browser_scroll, browser_wait, browser_back,
    ///             browser_forward, browser_upload
    ///   recover   browser_receipt, browser_reset (back to any step, sending nothing again),
    ///             browser_lookahead (try actions on a fork; writes are held)
    ///   page      browser_call_tool (tools the page declares)
    ///   people    browser_takeover (a live view for a person: CAPTCHAs, second factors)
    ///   workflow  browser_workflow_save, browser_workflow_run
    ///   crawl     browser_crawl
    ///
    /// Every reply ends with its step number. Logs go to stderr; over stdio, stdout carries the
    /// protocol.
    #[command(verbatim_doc_comment)]
    Mcp {
        /// The development server on this machine that pages may use (`localhost:3000`). Grants
        /// that one origin, like `open --local`; other origins of this machine stay refused.
        #[arg(long, value_name = "ADDRESS", conflicts_with = "private_network")]
        local: Option<String>,
        /// Serve MCP 2026-07-28 over Streamable HTTP on 127.0.0.1 instead of stdio, at the
        /// printed URL (it holds a per-run token); no value or 0 picks a free port.
        #[arg(long, value_name = "PORT", num_args = 0..=1, default_missing_value = "0")]
        http: Option<u16>,
        /// With --http: allow calls from a web origin (repeatable; `*` for any). Browsers send
        /// an Origin, other clients do not.
        #[arg(long, value_name = "ORIGIN", requires = "http")]
        allow_origin: Vec<String>,
        /// Let the vendor toolsets run `javascript_exec`: model-written expressions, in an
        /// isolated world over the page (its DOM, cookies and same-origin requests).
        #[arg(long)]
        allow_javascript_exec: bool,
        /// Send one OpenTelemetry span per tool call to this OTLP/HTTP collector
        /// (http://localhost:4318); a client's `_meta.traceparent` becomes the parent.
        #[arg(long, value_name = "URL")]
        otlp: Option<String>,
        /// How much views show at the start: full, or compact (no text runs; agents read
        /// text with browser_view markdown). browser_observe changes it.
        #[arg(long, value_name = "LEVEL", default_value = "full", value_parser = ["full", "compact"])]
        detail: String,
        /// Where browser_crawl writes, one directory per site [default:
        /// $XDG_CACHE_HOME/pageon/crawls].
        #[arg(long, value_name = "DIR")]
        crawl_dir: Option<PathBuf>,
        /// The crawler identity browser_crawl signs with (`pageon identity new --crawler`);
        /// crawls never sign with --identity.
        #[arg(long, value_name = "FILE")]
        crawl_identity: Option<PathBuf>,
        /// The tools to list: core, read, all, groups or tool names, comma-separated (e.g.
        /// core,crawl). Fewer tools cost the agent fewer tokens on every connection.
        #[arg(long, value_name = "SET", default_value = "core", value_parser = pageon::mcp::Tools::parse)]
        tools: pageon::mcp::Tools,
        #[command(flatten)]
        watch: Watch,
        #[command(flatten)]
        session: SessionArgs,
    },
    /// Serve a sandboxed browser over the Chrome DevTools Protocol and WebDriver BiDi, for
    /// Puppeteer, Playwright and BiDi clients. Tested with puppeteer-core 26.3.0 and playwright-core 1.66.1.
    ///
    /// Connect with the ws:// URLs it prints (they hold a per-run secret):
    ///   puppeteer.connect({ browserWSEndpoint: 'ws://127.0.0.1:9222/devtools/browser/<secret>' })
    ///   chromium.connectOverCDP('ws://127.0.0.1:9222/devtools/browser/<secret>')
    ///   puppeteer.connect({ browserWSEndpoint: 'ws://127.0.0.1:9222/session/<secret>',
    ///                       protocol: 'webDriverBiDi' })
    /// Clients that connect to http://127.0.0.1:9222 need --discovery.
    ///
    /// pageon implements the CDP subset Puppeteer and Playwright use: pages, frames and
    /// navigation, evaluate and handles, selectors, locators and waiting, clicks and typing,
    /// cookies, events and screenshots. Methods it lacks fail at once with what to use
    /// instead. The agent view is one call away:
    /// `(await page.createCDPSession()).send('Pageon.observe')`, and set-of-marks another:
    /// `send('Pageon.screenshot', {marks: true})`. Over BiDi: `pageon:observe` and `pageon:act`.
    ///
    /// Listens on 127.0.0.1 only; serves one client and exits when it disconnects.
    #[command(verbatim_doc_comment, visible_alias = "bidi")]
    Cdp {
        /// The development server on this machine that pages may use (`localhost:3000`). Grants
        /// that one origin, like `open --local`; other origins of this machine stay refused.
        #[arg(long, value_name = "ADDRESS", conflicts_with = "private_network")]
        local: Option<String>,
        /// Port on 127.0.0.1 (0: pick a free one).
        #[arg(long, default_value_t = 9222)]
        port: u16,
        /// Allow WebSocket connections from a web origin (repeatable; `*` for any). Browsers
        /// send an Origin, Node clients do not.
        #[arg(long, value_name = "ORIGIN")]
        allow_origin: Vec<String>,
        /// Serve `/json/version` and `/json/list` for clients that discover the WebSocket URL
        /// over HTTP (Playwright's `connectOverCDP('http://…')`). Any local process can then
        /// read the URL; prefer connecting to the printed `ws://` URL.
        #[arg(long)]
        discovery: bool,
        #[command(flatten)]
        session: SessionArgs,
    },
    /// Create and publish a signed agent identity (Web Bot Auth).
    ///
    /// Examples:
    ///   pageon identity new --agent https://bot.example
    ///   pageon identity directory > http-message-signatures-directory
    ///   pageon fetch https://example.com --identity pageon-identity.json
    ///
    /// With --identity (or PAGEON_IDENTITY), every request pageon sends carries a Web Bot Auth
    /// signature (RFC 9421, Ed25519) that sites and CDNs can verify against your directory.
    #[command(verbatim_doc_comment)]
    Identity {
        #[command(subcommand)]
        command: IdentityCommand,
    },
    /// Compile a recorded session into a workflow, and run workflows without a model.
    ///
    /// Examples:
    ///   pageon workflow compile ep.json -o report.flow.json
    ///   pageon workflow run report.flow.json --param user=bob --origin https://shop.example --secret shop@https://shop.example --approve
    ///
    /// A workflow names elements as the agent saw them (role and name), with parameters for
    /// typed values. A run stops with `drifted` (exit 7) when the site has moved on; repair by
    /// acting by hand and compiling again.
    #[command(verbatim_doc_comment)]
    Workflow {
        #[command(subcommand)]
        command: WorkflowCommand,
    },
    /// The caged content process (started by pageon itself).
    #[command(hide = true)]
    Content {
        /// Run the cage self-test.
        #[arg(long)]
        probe: bool,
    },
}

#[derive(Subcommand)]
// Parsed once per run: the size difference between the subcommands does not matter.
#[allow(clippy::large_enum_variant)]
enum WorkflowCommand {
    /// Compile the steps of a recording (`--record`) into a workflow.
    Compile {
        /// The recording.
        recording: PathBuf,
        /// Where to write the workflow [default: stdout].
        #[arg(short, long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Write a workflow as a Playwright test (`@playwright/test`): the same steps on
    /// role-and-name locators, its checks as assertions.
    Export {
        /// The workflow (`-` reads stdin).
        file: PathBuf,
        /// Where to write the test [default: stdout].
        #[arg(short, long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Run a workflow live; exit 0 done, 7 drifted.
    Run {
        /// The workflow.
        file: PathBuf,
        /// A parameter value (repeatable): NAME=VALUE.
        #[arg(long = "param", value_name = "NAME=VALUE")]
        params: Vec<String>,
        /// Ask on the terminal before each write to an allowed origin.
        #[arg(long)]
        approve: bool,
        #[command(flatten)]
        session: SessionArgs,
    },
}

#[derive(Subcommand)]
enum IdentityCommand {
    /// Create a new Ed25519 identity.
    New {
        /// Your Signature-Agent URL (https): where verifiers find your key directory.
        #[arg(long, value_name = "URL")]
        agent: String,
        /// The key file to write (never overwritten; readable by you only).
        #[arg(long, value_name = "FILE", default_value = "pageon-identity.json")]
        out: PathBuf,
        /// A crawler identity: signs `pageon crawl` only (sites can tell crawls from sessions).
        #[arg(long)]
        crawler: bool,
    },
    /// Print the key directory to host (body on stdout, response headers on stderr).
    Directory {
        /// The key file.
        #[arg(
            long,
            value_name = "FILE",
            env = "PAGEON_IDENTITY",
            default_value = "pageon-identity.json"
        )]
        identity: PathBuf,
        /// Days the directory's signature stays valid.
        #[arg(long, value_name = "DAYS", default_value_t = 90)]
        days: u64,
    },
}

/// What an agent's session adds to the page options: supervision and sign-ins.
#[derive(Args)]
struct Watch {
    /// Lower the sandbox request ceiling (0–10000), shared by tabs, redirects and previews.
    #[arg(long, value_name = "N", conflicts_with = "no_sandbox")]
    max_requests: Option<usize>,
    /// Lower the shared decoded payload ceiling in bytes (0–268435456), across both directions.
    #[arg(long, value_name = "N", conflicts_with = "no_sandbox")]
    max_payload_bytes: Option<usize>,
    /// A sign-in workflow (`pageon workflow compile` of a recorded login) whose start page is
    /// the site's sign-in page: when an action finds the session signed out of that site,
    /// pageon runs it and opens the page again (repeatable, one per site).
    #[arg(long = "sign-in", value_name = "FILE")]
    sign_in: Vec<PathBuf>,
    /// Serve a page that shows each step and pauses the session (its URL on stderr).
    #[arg(long)]
    ui: bool,
    /// Ask before each write the policy holds (writes to an --origin, after reading another
    /// site with --cross-site-writes refuse, a guard's ask): in the viewer page (`ui`, the
    /// default; implies --ui), or in the MCP client's own dialog (`client`: form elicitation).
    #[arg(long, value_name = "WHERE", num_args = 0..=1, require_equals = true, default_missing_value = "ui")]
    approve: Option<Approve>,
}

/// Where `pageon mcp --approve` asks.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Approve {
    /// The viewer page.
    Ui,
    /// The MCP client's user, through form elicitation.
    Client,
}

impl Watch {
    /// The sign-ins, loaded and checked.
    fn sign_ins(&self) -> Result<Vec<pageon::sign_in::SignIn>, ExitCode> {
        let all = self
            .sign_in
            .iter()
            .map(|p| pageon::sign_in::SignIn::load(p))
            .collect::<Result<Vec<_>, _>>()
            .and_then(|all| pageon::sign_in::check(&all).map(|()| all));
        all.map_err(|e| {
            eprintln!("error: {e}");
            ExitCode::from(2)
        })
    }

    /// The client approvals with --approve=client, made the session's approver.
    fn client(&self, config: &mut pageon::Config) -> Option<pageon::mcp::ClientApprovals> {
        if self.approve != Some(Approve::Client) {
            return None;
        }
        let approvals = pageon::mcp::ClientApprovals::new();
        *config = config.clone().approver(approvals.approver());
        Some(approvals)
    }

    /// Starts the viewer when asked and makes it the approver with --approve.
    fn start(
        &self,
        config: &mut pageon::Config,
    ) -> Result<Option<pageon::viewer::Viewer>, ExitCode> {
        if !self.ui && self.approve != Some(Approve::Ui) {
            return Ok(None);
        }
        let viewer = pageon::viewer::Viewer::start().map_err(|e| {
            eprintln!("error: cannot serve the viewer: {e}");
            ExitCode::from(2)
        })?;
        eprintln!("viewer: {}", viewer.url());
        if self.approve == Some(Approve::Ui) {
            *config = config.clone().approver(viewer.approver());
        }
        Ok(Some(viewer))
    }
}

/// Pixels, after loading and any --act.
#[derive(Args)]
struct PaintArgs {
    /// Write a screenshot of the viewport to FILE (.png, or .jpg/.jpeg).
    #[arg(long, value_name = "FILE")]
    screenshot: Option<PathBuf>,
    /// The whole page instead of the viewport (capped at 16384 px).
    #[arg(long, requires = "screenshot")]
    full_page: bool,
    /// Set-of-marks: outline and label every visible control with its ref; the legend goes
    /// to stdout.
    #[arg(long, requires = "screenshot")]
    marks: bool,
    /// Only this element (a ref of `--dump ax`), with where its pixels come from on stdout.
    #[arg(long = "ref", value_name = "REF", requires = "screenshot", conflicts_with_all = ["full_page", "marks"])]
    element: Option<String>,
    /// Device pixels per CSS pixel, 0.25 to 2.
    #[arg(long, default_value_t = 1.0, requires = "screenshot")]
    scale: f32,
    /// Paint over third-party frames and text a person cannot read (for vision models reading
    /// untrusted pages); the notes say what was masked.
    #[arg(long, requires = "screenshot")]
    mask: bool,
}

/// What every page session needs: network, sandbox, policy, secrets, state, recordings.
#[derive(Args)]
struct SessionArgs {
    /// Default answer to confirm and prompt during this session.
    #[arg(long, default_value="dismiss",value_parser=["accept","dismiss"])]
    dialogs: String,
    /// Record everything the session used to this file.
    #[arg(long, value_name = "FILE", conflicts_with = "replay")]
    record: Option<PathBuf>,
    /// Look up offline fixtures by method and URL (accepts v1). Use pageon replay for step validation.
    #[arg(long, value_name = "FILE")]
    replay: Option<PathBuf>,
    /// How long a request may take (`30s`, `2m`); `fetch` gives the whole page this budget and answers with what loaded by then.
    #[arg(long, value_name = "DURATION", default_value = "30s", value_parser = duration::parse)]
    timeout: Duration,
    /// Maximum response size in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = 50 * 1024 * 1024)]
    max_bytes: u64,
    /// Do not run the page's scripts.
    #[arg(long)]
    no_js: bool,
    /// Token budget (o200k) of the agent views (`ax`, `markdown`).
    #[arg(long, value_name = "TOKENS", default_value_t = 4000)]
    budget: usize,
    /// Whether the page may reach the private network (localhost, 10.0.0.0/8, 169.254.0.0/16,
    /// …). Denied by default.
    #[arg(long, value_enum, value_name = "POLICY", default_value_t = PrivateNetwork::Deny)]
    private_network: PrivateNetwork,
    /// Start with this state: a Playwright storageState file (cookies and localStorage) or a
    /// cookie array.
    #[arg(long, value_name = "FILE")]
    state: Option<PathBuf>,
    /// Write the session's cookies and localStorage (Playwright storageState) here at the end.
    #[arg(long, value_name = "FILE")]
    save_state: Option<PathBuf>,
    /// Run the page in-process instead of the sandbox (pages then run with your rights).
    #[arg(long)]
    no_sandbox: bool,
    /// Let sessions, clients, recordings and workflows open local files (file: URLs and paths)
    /// as pages. `fetch` opens the file you name without it; web pages never load local files.
    #[arg(long)]
    allow_files: bool,
    /// Grant an HTTP(S) destination (repeatable). Live writes also require approval
    /// or a guard. With any --origin or --read-origin, other destinations are refused.
    #[arg(long, value_name = "ORIGIN")]
    origin: Vec<String>,
    /// An origin the task may only read (repeatable).
    #[arg(long, value_name = "ORIGIN")]
    read_origin: Vec<String>,
    /// Deny all network origins for page requests. File access is controlled separately.
    #[arg(long, conflicts_with_all = ["origin", "read_origin"])]
    deny_network: bool,
    /// A secret for `type eN secret://NAME`, bound to ORIGIN: NAME@ORIGIN, value from
    /// PAGEON_SECRET_<NAME>; NAME:totp@ORIGIN for a TOTP seed (repeatable).
    #[arg(long, value_name = "NAME@ORIGIN")]
    secret: Vec<String>,
    /// A file the agent may upload as NAME (`upload eN NAME`), to pages of ORIGIN (several
    /// comma-separated): NAME@ORIGIN=PATH (repeatable). Read when uploaded; never a path the
    /// agent chooses.
    #[arg(long = "file", id = "staged_file", value_name = "NAME@ORIGIN=PATH")]
    staged_file: Vec<String>,
    /// Refuse the requests an ad block list names (Adblock Plus syntax, such as EasyList;
    /// repeatable). The pages the agent opens are never refused.
    #[arg(long, value_name = "FILE")]
    block: Vec<PathBuf>,
    /// Send every request, WebSocket and event stream through this proxy: http://, https://,
    /// socks5:// (pageon resolves and vets names) or socks5h:// (the proxy resolves), with
    /// credentials in the URL. Without it HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / NO_PROXY apply.
    #[arg(long, value_name = "URL", conflicts_with = "replay")]
    proxy: Option<String>,
    /// Keep the HTTP cache in this directory across runs: revisits reuse fresh responses and
    /// validate stale ones (304) instead of downloading them again. Created readable by you
    /// only; one cache per profile.
    #[arg(long, value_name = "DIR", conflicts_with = "replay")]
    state_dir: Option<PathBuf>,
    /// Ask this program about every request but reads of known origins: one JSON
    /// effect per line on its stdin, one JSON verdict (`{"verdict": "allow"|"deny"|"ask"}`)
    /// per line on its stdout; it fails closed.
    #[arg(long, value_name = "COMMAND", env = "PAGEON_GUARD")]
    guard: Option<String>,
    /// Read opened files of a type with this program: it gets the file on its stdin and prints
    /// Markdown, such as `audio/*=transcribe` or `application/pdf=ocr` (repeatable).
    #[arg(long, value_name = "TYPE=COMMAND", conflicts_with = "replay")]
    convert: Vec<String>,
    /// Sign every request with this identity (Web Bot Auth; `pageon identity new`).
    #[arg(long, value_name = "FILE", env = "PAGEON_IDENTITY")]
    identity: Option<PathBuf>,
    /// Sign in with the passkeys in this store (created 0600 when missing; passkeys a site
    /// creates are added). Keys never reach the page process.
    #[arg(long, value_name = "FILE", env = "PAGEON_PASSKEYS")]
    passkeys: Option<PathBuf>,
    /// Who pageon says it is: an automated agent, or a pinned, coherent Chrome.
    #[arg(long, value_enum, value_name = "PROFILE", default_value_t = ProfileArg::Agent, env = "PAGEON_PROFILE")]
    profile: ProfileArg,
    /// The Chrome profile's platform: the machine's own (`host`), or another.
    #[arg(long, value_enum, value_name = "PLATFORM", env = "PAGEON_PLATFORM")]
    platform: Option<PlatformArg>,
    /// Writes to a site after the agent read another site's content: `allow` (labelled for
    /// the guard and the approver) or `refuse` (unless the approver approves).
    #[arg(long, value_enum, value_name = "POLICY", default_value_t = CrossSiteArg::Allow, env = "PAGEON_CROSS_SITE_WRITES")]
    cross_site_writes: CrossSiteArg,
    /// The tag request signatures carry (`web-bot-auth`; a payment network's agent program may
    /// name another, e.g. `agent-browser-auth`).
    #[arg(long, value_name = "TAG", env = "PAGEON_SIGNATURE_TAG")]
    signature_tag: Option<String>,
    /// Whether to honour robots.txt: single pages ignore it by default, like a browser; crawls
    /// respect it unless this says `ignore`.
    #[arg(long, value_enum, value_name = "POLICY")]
    robots: Option<RobotsArg>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ScriptsArg {
    /// Without scripts; with scripts when a page is empty without them.
    Auto,
    /// Always.
    On,
    /// Never.
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ProfileArg {
    /// pageon, an automated agent (honest user agent, navigator.webdriver true).
    Agent,
    /// Chrome 159, coherent across TLS, HTTP/2, headers, client hints and scripts.
    Chrome,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CrossSiteArg {
    /// Allow them; the guard and the approver see which sites were read.
    Allow,
    /// Refuse them unless the approver approves.
    Refuse,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum PlatformArg {
    /// This machine's operating system.
    Host,
    /// Windows 11.
    Windows,
    /// macOS.
    Macos,
    /// Linux.
    Linux,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum RobotsArg {
    /// Honour robots.txt (RFC 9309, product token `pageon`).
    Respect,
    /// Do not check it (the default for single pages; crawls too when given).
    Ignore,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum PrivateNetwork {
    /// Refuse loopback, private and link-local destinations.
    Deny,
    /// Allow only localhost and literal loopback addresses in addition to public sites.
    Loopback,
    /// Allow them (local development).
    Allow,
}

#[derive(Clone, Copy, ValueEnum)]
enum DumpArg {
    /// Plain text of what the page shows.
    Text,
    /// HTML serialization.
    Html,
    /// Element outline.
    Tree,
    /// Element outline with boxes and flags (hidden, offscreen, covered-by).
    Boxes,
    /// The agent view: landmarks, headings, quoted text, elements with refs.
    Ax,
    /// The main content as Markdown (visible text only; links carry refs, or URLs in `fetch`).
    Markdown,
    /// Script errors of the page and its frames, one per line.
    Errors,
    /// Recent console messages and script errors from a live tab.
    Console,
    /// Every request of the load (frames, scripts, fetch, XHR), with blocked ones and why.
    Requests,
    /// What made the page compute styles and layouts (`offsetWidth`, `IntersectionObserver`,
    /// …): asks, cache hits, restyles (full ones by reason) and layouts per cause.
    Layouts,
    /// What the page says about itself: metadata, feeds and JSON-LD, as JSON.
    Data,
}

fn parse_viewport(s: &str) -> Result<pageon::Viewport, String> {
    let (w, h) = s
        .split_once(['x', '×'])
        .ok_or_else(|| format!("{s:?}: expected WxH, e.g. 1280x720"))?;
    let num = |v: &str| {
        v.trim()
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=16384).contains(n))
    };
    match (num(w), num(h)) {
        (Some(width), Some(height)) => Ok(pageon::Viewport { width, height }),
        _ => Err(format!(
            "{s:?}: width and height must be 1–16384, e.g. 1280x720"
        )),
    }
}

fn diagnostic(text: &str) -> String {
    terminal_safe(&pageon_env::redact_params(text)).into_owned()
}

fn load_guidance(e: &LoadError) -> String {
    e.guidance_for(pageon::Surface::Cli)
}

fn fail(e: &LoadError) -> ExitCode {
    eprintln!(
        "{}",
        diagnostic(&format!("error: {e}\n  {}", load_guidance(e)))
    );
    ExitCode::from(e.exit_code())
}

fn dump_kind(d: DumpArg) -> Dump {
    match d {
        DumpArg::Text => Dump::Text,
        DumpArg::Html => Dump::Html,
        DumpArg::Tree => Dump::Tree,
        DumpArg::Boxes => Dump::Boxes,
        DumpArg::Ax => Dump::Ax,
        DumpArg::Markdown => Dump::Markdown(pageon::MarkdownOptions::default()),
        DumpArg::Console => Dump::Console,
        DumpArg::Errors => Dump::Errors,
        DumpArg::Requests => Dump::Requests,
        DumpArg::Layouts => Dump::Layouts,
        DumpArg::Data => Dump::Data,
    }
}

/// Asks on the terminal whether a write may leave (deny without a terminal).
fn ask(effect: &Effect) -> bool {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::time::Duration;
    let Ok(mut tty) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/tty")
    else {
        eprintln!("policy: {effect} refused (no terminal to ask on)");
        return false;
    };
    eprint!("allow {effect}? [y/N] ");
    // macOS can report /dev/tty ready before a complete line is available.
    // Wait only while a person is being prompted. Partial input never approves.
    let mut line = [0; 128];
    loop {
        let left = pageon_env::command_remaining().unwrap_or(Duration::MAX);
        if left.is_zero() || pageon_env::PayloadBudget::current_stopped() {
            return false;
        }
        match tty.read(&mut line) {
            Ok(n) => {
                let Ok(answer) = std::str::from_utf8(&line[..n]) else {
                    return false;
                };
                return answer.ends_with('\n') && matches!(answer.trim(), "y" | "Y" | "yes");
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
            Err(_) => return false,
        }
    }
}

/// The session flags alone, parsed from arguments (for `pageon bench`'s warm runs).
#[derive(Parser)]
struct Flags {
    #[command(flatten)]
    session: SessionArgs,
}

/// The session flags, checked: load options, the environment and the starting state.
struct Prepared {
    options: LoadOptions,
    config: pageon::Config,
    state: Option<StorageState>,
}

impl SessionArgs {
    fn scoped_config(&self) -> pageon::Config {
        let config = pageon::Config::new();
        if self.deny_network || !self.origin.is_empty() || !self.read_origin.is_empty() {
            config.origins(&self.origin, &self.read_origin)
        } else {
            config
        }
    }
}

fn prepare(s: &SessionArgs) -> Result<Prepared, ExitCode> {
    prepare_with_output(s, None)
}

/// The identity profile `s` asks for.
fn profile_of(s: &SessionArgs) -> pageon::Profile {
    let platform = match s.platform {
        None | Some(PlatformArg::Host) => pageon::Platform::host(),
        Some(PlatformArg::Windows) => pageon::Platform::Windows,
        Some(PlatformArg::Macos) => pageon::Platform::Macos,
        Some(PlatformArg::Linux) => pageon::Platform::Linux,
    };
    match s.profile {
        ProfileArg::Agent => pageon::Profile::Agent,
        ProfileArg::Chrome => pageon::Profile::Chrome(platform),
    }
}

fn prepare_with_output(s: &SessionArgs, output: Option<&mut Output>) -> Result<Prepared, ExitCode> {
    if s.platform.is_some() && s.profile == ProfileArg::Agent {
        eprintln!(
            "error: --platform applies to --profile chrome\n  add --profile chrome, or drop --platform"
        );
        return Err(ExitCode::from(2));
    }
    let mut config = s
        .scoped_config()
        .timeout(s.timeout)
        .max_bytes(s.max_bytes)
        .profile(profile_of(s));
    if let Some(t) = &s.signature_tag {
        config = config.signature_tag(t);
    }
    config = config.refuse_cross_site_writes(s.cross_site_writes == CrossSiteArg::Refuse);
    for spec in &s.secret {
        config = config.secret_spec(spec);
    }
    for spec in &s.staged_file {
        config = config.file_spec(spec);
    }
    for spec in &s.convert {
        config = config.convert(spec);
    }
    if let Some(g) = &s.guard {
        config = config.guard(g);
    }
    if !s.block.is_empty() {
        config = config.block(&s.block).map_err(|e| config_failed(&e))?;
    }
    if let Some(p) = &s.proxy {
        config = config.proxy(p);
    }
    if let Some(d) = &s.state_dir {
        config = config.state_dir(d);
    }
    if let Some(p) = &s.identity {
        config = config.identity(p);
    }
    if let Some(p) = &s.passkeys {
        config = config.passkeys(p);
    }
    if let Some(p) = &s.record {
        config = config.record(p);
    }
    if let Some(p) = &s.replay {
        config = config.replay(p);
    }
    match config.check() {
        Ok(warnings) => {
            for w in warnings {
                eprintln!("warning: {w}");
            }
        }
        Err(e) => {
            if let Some(output) = output
                && matches!(e, pageon::ConfigError::Origin(_))
            {
                output.error("invalid_origin", &e.to_string(), &e.guidance());
            }
            return Err(config_failed(&e));
        }
    }
    let state = match &s.state {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| fail(&LoadError::Io(format!("{}: {e}", path.display()))))?;
            let state = StorageState::from_json(&text).map_err(|e| {
                fail(&LoadError::Io(format!(
                    "{}: not a storageState file or cookie array: {e}",
                    path.display()
                )))
            })?;
            let now = profile_of(s).name();
            if let Some(then) = state.profile.as_ref().filter(|p| **p != now) {
                eprintln!(
                    "note: {} was saved under the {then} profile and loads under {now}: sites \
                     bind challenge clearances to the browser that earned them, so a person may \
                     have to clear a challenge again",
                    path.display()
                );
            }
            Some(state)
        }
        None => None,
    };
    Ok(Prepared {
        options: LoadOptions {
            dialogs: if s.dialogs == "accept" {
                pageon::DialogPolicy::Accept
            } else {
                pageon::DialogPolicy::Dismiss
            },
            scripts: !s.no_js,
            allow_files: s.allow_files,
            allow_private_network: s.private_network == PrivateNetwork::Allow,
            loopback: if s.private_network == PrivateNetwork::Loopback {
                // Mirror a single local origin at the broker boundary as well.
                // (with --local, other origins may be granted besides: they are not loopback).
                let mut local = s
                    .origin
                    .iter()
                    .chain(&s.read_origin)
                    .filter_map(|o| url::Url::parse(o).ok())
                    .filter(|u| pageon::Loopback::Any.allows(u));
                match (local.next(), local.next()) {
                    (Some(url), None) => {
                        pageon::Loopback::Origin(url.origin().ascii_serialization())
                    }
                    _ => pageon::Loopback::Any,
                }
            } else {
                pageon::Loopback::None
            },
            robots: s.robots == Some(RobotsArg::Respect),
            ..LoadOptions::default()
        },
        config,
        state,
    })
}

/// `pageon crawl`: the session's flags, checked for a crawl, then the crawl.
fn crawl(ask: crawl_cmd::Ask, s: &SessionArgs) -> ExitCode {
    let refuse = |m: &str| {
        eprintln!("error: {m}");
        ExitCode::from(2)
    };
    if s.profile == ProfileArg::Chrome {
        return refuse("a crawl identifies as pageon's crawler\n  drop --profile chrome");
    }
    for (set, flag) in [
        (s.state.is_some(), "--state"),
        (s.save_state.is_some(), "--save-state"),
        (!s.secret.is_empty(), "--secret"),
        (!s.staged_file.is_empty(), "--file"),
        (s.passkeys.is_some(), "--passkeys"),
        (s.replay.is_some(), "--replay"),
    ] {
        if set {
            return refuse(&format!(
                "{flag} does not apply to crawls: a crawl reads public pages without signing in\n  drop {flag}"
            ));
        }
    }
    let prepared = match prepare(s) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let ask = crawl_cmd::Ask {
        robots: s.robots != Some(RobotsArg::Ignore),
        ..ask
    };
    crawl_cmd::run(ask, &prepared.config, prepared.options)
}

/// Prints a configuration error with its fix; the exit code (3 for files, else 2).
fn config_failed(e: &pageon::ConfigError) -> ExitCode {
    eprintln!("error: {e}\n  {}", e.guidance());
    ExitCode::from(if e.is_io() { 3 } else { 2 })
}

/// Runs `job` over the session's environment (with the terminal approver when asked; `keep`
/// keeps the steps in memory for MCP's resets).
fn with_env<T>(
    config: &pageon::Config,
    approve: bool,
    keep: bool,
    job: impl FnOnce(&dyn Env) -> Result<T, ExitCode>,
) -> Result<T, ExitCode> {
    let config = if approve {
        config.clone().approver(ask)
    } else {
        config.clone()
    };
    let r = if keep {
        config.run_keeping(job)
    } else {
        config.run(job)
    };
    r.map_err(|e| config_failed(&e))?
}

/// Writes the state to `--save-state`, if given, with the profile it was earned under.
fn save_state(args: &SessionArgs, s: &StorageState) -> Result<(), ExitCode> {
    if let Some(path) = &args.save_state {
        let s = StorageState {
            profile: Some(profile_of(args).name()),
            ..s.clone()
        };
        let text = serde_json::to_string_pretty(&s).unwrap_or_default() + "\n";
        pageon_env::write_private(path, text.as_bytes())
            .map_err(|e| fail(&LoadError::Io(format!("{}: {e}", path.display()))))?;
    }
    Ok(())
}

fn identity(command: IdentityCommand) -> ExitCode {
    match command {
        IdentityCommand::New {
            agent,
            out,
            crawler,
        } => {
            let purpose = if crawler {
                pageon::Purpose::Crawler
            } else {
                pageon::Purpose::Agent
            };
            let id = match Identity::generate(&agent)
                .map(|id| id.with_purpose(purpose))
                .and_then(|id| id.save(&out).map(|()| id))
            {
                Ok(id) => id,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            };
            let base = id.agent().trim_end_matches('/');
            println!("wrote {} (keyid {})", out.display(), id.keyid());
            println!("next:");
            println!(
                "  1. host the directory: pageon identity directory --identity {} \\",
                out.display()
            );
            println!("       > http-message-signatures-directory");
            println!("     at {base}/.well-known/http-message-signatures-directory");
            println!("     (serve it with the headers printed on stderr)");
            if crawler {
                println!(
                    "  2. sign crawls: pageon crawl <url> --identity {}",
                    out.display()
                );
            } else {
                println!(
                    "  2. sign requests: pageon fetch <url> --identity {}   (or PAGEON_IDENTITY)",
                    out.display()
                );
            }
            println!(
                "  3. register {base} with the verifiers you need (Cloudflare: Bot Submission Form)"
            );
            ExitCode::SUCCESS
        }
        IdentityCommand::Directory { identity, days } => {
            let id = match Identity::load(&identity) {
                Ok(id) => id,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            };
            let authority = url::Url::parse(id.agent())
                .ok()
                .and_then(|u| {
                    u.host_str().map(|h| {
                        u.port()
                            .map_or_else(|| h.to_string(), |p| format!("{h}:{p}"))
                    })
                })
                .unwrap_or_default();
            #[allow(clippy::disallowed_methods)] // the directory's validity is real time
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let (body, headers) = id.directory(&authority, now, now + days * 86_400);
            println!("{body}");
            for (k, v) in headers {
                eprintln!("{k}: {v}");
            }
            ExitCode::SUCCESS
        }
    }
}

/// Page text with control characters other than newline and tab escaped (`\u001b`), so a page
/// cannot drive the terminal it is printed to (titles, cursor moves, clearing, hyperlinks).
fn terminal_safe(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return s.into();
    }
    s.chars()
        .map(|c| match c {
            '\n' | '\t' => c.to_string(),
            c if c.is_control() => format!("\\u{:04x}", c as u32),
            c => c.to_string(),
        })
        .collect::<String>()
        .into()
}

/// Most pages `--whole-page` scrolls through to load lazy content.
const SCAN_PAGES: usize = 50;

/// Scrolls a page down, a page at a time as a reader does, until its end, `SCAN_PAGES` or
/// the deadline: content that loads when it comes into view (lazy sections, tables, images)
/// is then in the document.
fn scan(
    mut act: impl FnMut(Action) -> Result<pageon::Outcome, pageon::ActionError>,
    end: std::time::Instant,
) {
    for _ in 0..SCAN_PAGES {
        #[allow(clippy::disallowed_methods)] // a wall-clock budget for the operator
        if std::time::Instant::now() >= end {
            return;
        }
        let step = Action::Scroll {
            target: None,
            by: pageon::ScrollBy::Page(pageon::Direction::Down),
            point: None,
        };
        match act(step) {
            Ok(o) if o.scrolled.iter().any(|s| s.starts_with("scrolled")) => {}
            _ => return,
        }
    }
}

fn acted(
    r: Result<pageon::Outcome, pageon::ActionError>,
    output: &mut Output,
) -> Result<pageon::Outcome, ExitCode> {
    match r {
        Ok(o) => {
            eprintln!("{}", diagnostic(&o.to_string()));
            Ok(o)
        }
        Err(e) => {
            let guidance = if matches!(e, pageon::ActionError::PasswordRequiresSecret) {
                "use --act 'type REF secret://NAME' with --secret NAME@ORIGIN".into()
            } else {
                e.guidance_for(pageon::Surface::Cli)
            };
            output.error(e.kind(), &e.to_string(), &guidance);
            eprintln!("{}", diagnostic(&format!("error: {e}\n  {guidance}")));
            Err(ExitCode::from(3))
        }
    }
}

/// Checks `fetch`'s expectations, one line each on stderr; exit 8 when one fails.
fn expected(
    output: &mut Output,
    checks: &[(pageon::verify::Expect, String)],
    mut outcome: Option<pageon::Outcome>,
    facts: &mut dyn pageon::verify::Facts,
) -> Result<(), ExitCode> {
    if let Some(o) = &mut outcome {
        let wanted: Vec<_> = checks.iter().map(|(e, _)| e.clone()).collect();
        pageon::verify::wait_for(&wanted, o, pageon::verify::PATIENCE_MS, facts);
    }
    let mut failed = false;
    let mut evidence = Vec::new();
    for (e, w) in checks {
        let c = pageon::verify::check(e, w, outcome.as_ref(), facts);
        failed |= !c.ok;
        eprintln!("{}", diagnostic(&c.to_string()));
        if output.json {
            evidence.push(c);
        }
    }
    if !evidence.is_empty() {
        output.body["expectations"] = json!(evidence);
    }
    if failed {
        output.error(
            "expectation",
            "An expectation failed",
            "Inspect the evidence before retrying",
        );
        Err(ExitCode::from(8))
    } else {
        Ok(())
    }
}

/// Page facts of a caged tab.
struct RemoteFacts<'a, 's, E: Env>(&'a mut pageon::RemoteTab<'s, E>);

impl<E: Env> pageon::verify::Facts for RemoteFacts<'_, '_, E> {
    fn url(&mut self) -> Option<String> {
        self.0
            .observe_full()
            .ok()
            .and_then(|v| pageon::workflow::view_url(&v))
    }

    fn text(&mut self) -> Result<String, String> {
        self.0
            .read(pageon::Read::Page {
                filter: pageon_agent::Filter::All,
                depth: u32::MAX,
                root: None,
                budget: Budget::o200k(200_000),
            })
            .map_err(|e| e.to_string())
    }

    fn elements(&mut self, name: &str) -> Result<Vec<String>, String> {
        self.0
            .read(pageon::Read::Find {
                query: name.to_string(),
                limit: 50,
            })
            .map(|t| t.lines().map(str::to_string).collect())
            .map_err(|e| e.to_string())
    }

    fn pass(&mut self, ms: u64) -> Option<pageon::Outcome> {
        self.0.act(Action::Await(ms)).ok()
    }
}

/// Page facts of an in-process tab.
struct LocalFacts<'a, 'b, E: Env>(&'a mut pageon::Tab<'b, E>);

impl<E: Env> pageon::verify::Facts for LocalFacts<'_, '_, E> {
    fn url(&mut self) -> Option<String> {
        Some(self.0.url().to_string())
    }

    fn text(&mut self) -> Result<String, String> {
        self.0
            .read(&pageon::Read::Page {
                filter: pageon_agent::Filter::All,
                depth: u32::MAX,
                root: None,
                budget: Budget::o200k(200_000),
            })
            .map_err(|e| e.to_string())
    }

    fn elements(&mut self, name: &str) -> Result<Vec<String>, String> {
        self.0
            .read(&pageon::Read::Find {
                query: name.to_string(),
                limit: 50,
            })
            .map(|t| t.lines().map(str::to_string).collect())
            .map_err(|e| e.to_string())
    }

    fn pass(&mut self, ms: u64) -> Option<pageon::Outcome> {
        self.0.act(Action::Await(ms)).ok()
    }
}

fn broken(e: pageon::SandboxError) -> ExitCode {
    eprintln!("error: {e}\n  {}", e.guidance());
    ExitCode::from(3)
}

fn fetch_guidance(r: &pageon::Refusal) -> String {
    if r.kind == pageon::RefusalKind::Challenge {
        "Stop and ask a person. Fetch retains no tab for takeover".into()
    } else {
        r.guidance()
    }
}

/// What a fetch prints: the dump, the page's HTTP status and the site's refusal.
type Printed = (String, u16, Option<pageon::Refusal>);

struct Fetch<'a> {
    extract: Option<serde_json::Value>,
    target: &'a str,
    dump: Option<DumpArg>,
    paint: &'a PaintArgs,
    viewport: pageon::Viewport,
    actions: Vec<Action>,
    expect: Vec<(pageon::verify::Expect, String)>,
    /// Where the part to print begins.
    from: Option<usize>,
    /// Markdown of the whole page, not only the main content.
    whole_page: bool,
    /// Markdown also of what the page does not show.
    hidden: bool,
    budget: Budget,
    session: &'a SessionArgs,
    prepared: &'a Prepared,
}

/// Loads the page (caged by default), runs the actions (outcome lines to stderr), and
/// returns the dump.
fn fetch(env: &dyn Env, f: Fetch<'_>, output: &mut Output) -> Result<Printed, ExitCode> {
    let format = match &f.paint.screenshot {
        Some(p) => Some(
            pageon::Format::from_path(&p.to_string_lossy()).ok_or_else(|| {
                eprintln!(
                    "error: cannot tell the image format of {}\n  name the file .png, .jpg or .jpeg",
                    p.display()
                );
                ExitCode::from(2)
            })?,
        ),
        None => None,
    };
    let dump = match (f.dump, format) {
        (Some(d), _) => Some(d),
        (None, None) => Some(DumpArg::Text),
        (None, Some(_)) => None,
    };
    // No tab outlives a fetch, so its Markdown links carry destinations, not refs.
    let kind = match dump_kind(dump.unwrap_or(DumpArg::Text)) {
        Dump::Markdown(_) => Dump::Markdown(pageon::MarkdownOptions {
            links: pageon::MarkdownLinks::Inline,
            whole_page: f.whole_page,
            hidden: f.hidden,
            from: f.from.unwrap_or(0),
        }),
        _ if f.whole_page || f.hidden => {
            let flag = if f.whole_page {
                "--whole-page"
            } else {
                "--hidden"
            };
            eprintln!("error: {flag} applies to --dump markdown");
            return Err(ExitCode::from(2));
        }
        Dump::Text => f.from.map_or(Dump::Text, Dump::TextPart),
        _ if f.from.is_some() => {
            eprintln!("error: --from applies to --dump markdown and text");
            return Err(ExitCode::from(2));
        }
        other => other,
    };
    if f.paint.screenshot.is_some() && f.viewport != pageon::Viewport::default() {
        eprintln!(
            "error: --viewport applies to --dump ax, boxes and markdown; screenshots are of a 1280x720 window"
        );
        return Err(ExitCode::from(2));
    }
    let acted_ax = matches!(kind, Dump::Ax) && !f.actions.is_empty();
    let options = f.prepared.options.clone().for_target(f.target);
    if !f.session.no_sandbox {
        let mut sb = Sandbox::new(env, SandboxOptions::default()).map_err(broken)?;
        // `--timeout` bounds the page, not each request: requests still open then fail and
        // the page answers with what loaded, a few seconds later at most.
        let budget = f.session.timeout;
        #[allow(clippy::disallowed_methods)] // a wall-clock budget for the operator
        let end = std::time::Instant::now() + budget;
        sb.set_work_budget(budget);
        sb.set_command_timeout((budget + Duration::from_secs(10)).max(Duration::from_secs(60)));
        if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
            eprintln!("{}", sb.receipt());
        }
        if let Some(s) = &f.prepared.state {
            sb.set_storage_state(s).map_err(broken)?;
        }
        let (text, status, refusal) = {
            let mut tab = sb.open(f.target, options).map_err(|e| {
                output.error("navigation", &e.to_string(), &load_guidance(&e));
                fail(&e)
            })?;
            if !f.actions.is_empty() {
                tab.observe().map_err(broken)?;
            }
            let mut last = None;
            for a in f.actions {
                last = Some(acted(tab.act(a), output)?);
            }
            expected(output, &f.expect, last, &mut RemoteFacts(&mut tab))?;
            if f.whole_page {
                scan(|a| tab.act(a), end);
            }
            let (line, code, refusal) = tab.status().map_err(broken)?;
            eprintln!("{}", terminal_safe(&pageon_env::redact_params(&line)));
            let mut text = match (&f.extract, dump) {
                (Some(schema), _) => tab
                    .read(pageon::Read::Extract {
                        schema: schema.clone(),
                    })
                    .map_err(|e| {
                        eprintln!("error: {e}");
                        ExitCode::from(3)
                    })?,
                (None, None) => String::new(),
                (None, Some(_)) if acted_ax => tab.observe().map_err(broken)?,
                (None, Some(_)) => pageon::worded(
                    tab.view(kind, f.viewport, f.budget).map_err(broken)?,
                    pageon::Surface::Cli,
                ),
            };
            if let (Some(path), Some(format)) = (&f.paint.screenshot, format) {
                let img = match &f.paint.element {
                    Some(r) => tab.crop(r, 8.0, format, f.paint.scale),
                    None => tab.screenshot(&screenshot_options(f.paint, format)),
                };
                text.push_str(&painted(img, path)?);
            }
            tab.leave();
            (text, code, refusal)
        };
        if f.session.save_state.is_some() {
            save_state(f.session, &sb.storage_state().map_err(broken)?)?;
        }
        return Ok((text, status, refusal));
    }
    let session = Session::new(env);
    if let Some(s) = &f.prepared.state {
        session.set_storage_state(s);
    }
    // As in the cage: `--timeout` bounds the page's requests, not each one.
    #[allow(clippy::disallowed_methods)] // a wall-clock budget for the operator
    let end = std::time::Instant::now() + f.session.timeout;
    let mut tab =
        pageon_env::with_deadline(end, || session.open(f.target, options)).map_err(|e| {
            output.error("navigation", &e.to_string(), &load_guidance(&e));
            fail(&e)
        })?;
    tab.set_view(f.budget, Mode::Full);
    if !f.actions.is_empty() {
        tab.observe();
    }
    let mut last = None;
    for a in f.actions {
        last = Some(acted(tab.act(a), output)?);
    }
    expected(output, &f.expect, last, &mut LocalFacts(&mut tab))?;
    if f.whole_page {
        scan(|a| pageon_env::with_deadline(end, || tab.act(a)), end);
    }
    eprintln!(
        "{}",
        terminal_safe(&pageon_env::redact_params(&tab.status_line()))
    );
    let mut text = match (&f.extract, dump) {
        (Some(schema), _) => tab
            .read(&pageon::Read::Extract {
                schema: schema.clone(),
            })
            .map_err(|e| {
                eprintln!("error: {e}");
                ExitCode::from(3)
            })?,
        (None, None) => String::new(),
        (None, Some(_)) if acted_ax => tab.observe(),
        (None, Some(_)) => {
            pageon::worded(tab.view(kind, f.viewport, f.budget), pageon::Surface::Cli)
        }
    };
    if let (Some(path), Some(format)) = (&f.paint.screenshot, format) {
        let img = match &f.paint.element {
            Some(r) => tab.crop(r, 8.0, format, f.paint.scale),
            None => tab.screenshot(&screenshot_options(f.paint, format)),
        };
        text.push_str(&painted(img, path)?);
    }
    let status = tab.status();
    let refusal = tab.document().refusal().cloned();
    tab.leave();
    save_state(f.session, &session.storage_state())?;
    Ok((text, status, refusal))
}

/// `pageon audit`: loads the page and the site's files, prints the report, exits 9 under
/// `--fail-under`.
fn audit(target: &str, json: bool, fail_under: Option<u8>, session: &SessionArgs) -> ExitCode {
    let prepared = match prepare(session) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let facts = with_env(&prepared.config, false, false, |env| {
        audit_facts(env, target, session, &prepared)
    });
    let (page, site) = match facts {
        Ok(f) => f,
        Err(code) => return code,
    };
    let report = pageon::audit::Report::new(&page, &site);
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("error: cannot write the report: {e}");
                return ExitCode::from(3);
            }
        }
    } else {
        let color = std::io::IsTerminal::is_terminal(&std::io::stdout())
            && std::env::var_os("NO_COLOR").is_none();
        print!("{}", report.render(pageon::audit::Style { color }));
    }
    match fail_under {
        Some(min) if report.score < min => {
            eprintln!("audit: {} is under --fail-under {min}", report.score);
            ExitCode::from(9)
        }
        _ => ExitCode::SUCCESS,
    }
}

/// The audit's page facts (caged by default) and site facts: robots.txt, llms.txt and a
/// Markdown request, loaded without scripts under the same options.
fn audit_facts(
    env: &dyn Env,
    target: &str,
    session: &SessionArgs,
    prepared: &Prepared,
) -> Result<(pageon::audit::PageFacts, pageon::audit::SiteFacts), ExitCode> {
    let options = prepared.options.clone().for_target(target);
    let plain = LoadOptions {
        scripts: false,
        ..options.clone()
    };
    let markdown = LoadOptions {
        prefer_markdown: true,
        ..plain.clone()
    };
    if !session.no_sandbox {
        let mut sb = Sandbox::new(env, SandboxOptions::default()).map_err(broken)?;
        if let Some(s) = &prepared.state {
            sb.set_storage_state(s).map_err(broken)?;
        }
        let page = sb
            .open(target, options)
            .map_err(|e| fail(&e))?
            .audit()
            .map_err(broken)?;
        let site = site_facts(&page.url, &plain, &markdown, &mut |url, o| {
            sb.open(url, o.clone()).ok()?.audit().ok()
        });
        return Ok((page, site));
    }
    let s = Session::new(env);
    if let Some(state) = &prepared.state {
        s.set_storage_state(state);
    }
    let page = s.open(target, options).map_err(|e| fail(&e))?.audit();
    let site = site_facts(&page.url, &plain, &markdown, &mut |url, o| {
        Some(s.open(url, o.clone()).ok()?.audit())
    });
    Ok((page, site))
}

fn site_facts(
    url: &str,
    plain: &LoadOptions,
    markdown: &LoadOptions,
    open: &mut dyn FnMut(&str, &LoadOptions) -> Option<pageon::audit::PageFacts>,
) -> pageon::audit::SiteFacts {
    let Ok(u) = url::Url::parse(url) else {
        return pageon::audit::SiteFacts::default();
    };
    if !matches!(u.scheme(), "http" | "https") {
        return pageon::audit::SiteFacts::default();
    }
    let origin = u.origin().ascii_serialization();
    let path = match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    };
    let robots = open(&format!("{origin}/robots.txt"), plain);
    let llms = open(&format!("{origin}/llms.txt"), plain);
    let md = open(url, markdown);
    pageon::audit::SiteFacts::from_loads(&path, robots.as_ref(), llms.as_ref(), md.as_ref())
}

fn screenshot_options(p: &PaintArgs, format: pageon::Format) -> pageon::ScreenshotOptions {
    pageon::ScreenshotOptions {
        area: if p.full_page {
            pageon::Area::FullPage
        } else {
            pageon::Area::Viewport
        },
        scale: p.scale,
        format,
        marks: p.marks,
        budget: None,
        mask: p.mask,
    }
}

/// Writes a painted image; its summary and notes go to stderr, its legend or provenance is
/// returned for stdout.
fn painted(
    img: Result<pageon::Image, pageon::PaintError>,
    path: &std::path::Path,
) -> Result<String, ExitCode> {
    let img = img.map_err(|e| {
        eprintln!("error: {e}\n  {}", e.guidance());
        ExitCode::from(3)
    })?;
    std::fs::write(path, &img.bytes).map_err(|e| {
        eprintln!(
            "error: cannot write {}: {e}\n  check the directory exists and is writable",
            path.display()
        );
        ExitCode::from(2)
    })?;
    eprintln!("wrote {} ({})", path.display(), img.summary());
    for n in &img.notes {
        eprintln!("  {n}");
    }
    Ok(match (img.legend, img.provenance) {
        (Some(l), _) => l,
        (None, Some(p)) => p.to_string(),
        (None, None) => String::new(),
    })
}

fn content(probe: bool) -> ExitCode {
    if probe {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
        println!("{}", pageon::content::probe(&home));
        return ExitCode::SUCCESS;
    }
    match pageon::content::serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("content process: {e}");
            ExitCode::from(70)
        }
    }
}

/// The step costs of a recording, a total and p50/p95/p99 per step.
fn replay_report(file: &std::path::Path) -> ExitCode {
    let log = match pageon_env::Log::load(file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot read the recording {}: {e}", file.display());
            return ExitCode::from(2);
        }
    };
    let mut out = String::from("step  tokens  wall ms  page ms  action\n");
    let (mut tokens, mut wall, mut page) = (Vec::new(), Vec::new(), Vec::new());
    for (i, st) in log.steps.iter().enumerate() {
        let action = pageon_agent::quote::clip(&st.action, 70);
        match st.cost {
            Some(c) => {
                out.push_str(&format!(
                    "{i:>4}  {:>6}  {:>7}  {:>7}  {action}\n",
                    c.tokens, c.wall_ms, c.virtual_ms
                ));
                tokens.push(u64::from(c.tokens));
                wall.push(c.wall_ms);
                page.push(c.virtual_ms);
            }
            None => out.push_str(&format!(
                "{i:>4}  {:>6}  {:>7}  {:>7}  {action}\n",
                "-", "-", "-"
            )),
        }
    }
    let pct = |v: &mut Vec<u64>, p: f64| -> u64 {
        v.sort_unstable();
        // Nearest rank.
        let rank = ((p * v.len() as f64).ceil() as usize).clamp(1, v.len());
        v[rank - 1]
    };
    if tokens.is_empty() {
        out.push_str("\nno costs in this recording: only actions of an agent session (pageon open, mcp) have them\n");
    } else {
        let n = tokens.len();
        out.push_str(&format!(
            "\n{} steps: {} tokens, {} ms wall, {} ms on the page's clock\n",
            n,
            tokens.iter().sum::<u64>(),
            wall.iter().sum::<u64>(),
            page.iter().sum::<u64>()
        ));
        for (name, v) in [
            ("tokens", &mut tokens),
            ("wall ms", &mut wall),
            ("page ms", &mut page),
        ] {
            out.push_str(&format!(
                "{name:<8} p50 {}  p95 {}  p99 {}  max {}\n",
                pct(v, 0.5),
                pct(v, 0.95),
                pct(v, 0.99),
                v.last().copied().unwrap_or(0)
            ));
        }
    }
    print!("{}", terminal_safe(&out));
    ExitCode::SUCCESS
}

fn replay(
    file: &std::path::Path,
    to: Option<usize>,
    live: bool,
    approve: bool,
    dump: Option<DumpArg>,
    trace: Option<&std::path::Path>,
    s: &SessionArgs,
) -> ExitCode {
    let log = match pageon_env::Log::load(file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "error: cannot read the recording {}: {e}\n  record one with `pageon fetch URL --act … --record FILE`",
                file.display()
            );
            return ExitCode::from(2);
        }
    };
    if log.steps.is_empty() {
        eprintln!(
            "error: {} has no steps (it was recorded without actions, or before pageon 0.2)\n  record one with `pageon fetch URL --act … --record FILE` or `pageon mcp --record FILE`",
            file.display()
        );
        return ExitCode::from(2);
    }
    let last = log.steps.len() - 1;
    let upto = to.unwrap_or(last);
    if upto > last {
        eprintln!("error: step {upto} does not exist\n  the recording has steps 0 to {last}");
        return ExitCode::from(2);
    }
    if log.user_agent != log.profile.user_agent() {
        eprintln!("warning: the recorded user agent differs from this build");
    }
    let prepared = match prepare(s) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let base: Box<dyn Env> = if live {
        // The live web, as this command's session would reach it: its profile, identity and
        // proxy, not the recording's.
        match prepared.config.network() {
            Ok(l) => Box::new(l),
            Err(e) => return config_failed(&e),
        }
    } else {
        Box::new(Replay::new(log.clone()))
    };
    let steps = log.steps.clone();
    let traced = trace.map(|_| log.clone());
    let rec = match Recording::resume(log, upto, base, !live) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let kind = dump.map(dump_kind).unwrap_or(Dump::Ax);
    let quiet = to.is_some();
    let say = move |line: String| {
        if quiet {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    };
    let job = |env: &dyn Env| -> Result<u8, ExitCode> {
        let mut progress = |i: usize, st: &pageon_env::Step| say(format!("✓ {i} {}", st.action));
        let mut run = |d: &mut dyn pageon::replay::Driver| -> Result<u8, ExitCode> {
            let ran = match (trace, &traced) {
                (Some(path), Some(log)) => {
                    match pageon::trace::write(d, log, upto, path, &mut progress) {
                        Ok(None) => Ok(()),
                        Ok(Some(div)) => Err(div),
                        Err(e) => {
                            eprintln!("error: cannot write the trace {}: {e}", path.display());
                            return Err(ExitCode::from(2));
                        }
                    }
                }
                _ => pageon::replay::rerun(d, &steps, upto, &mut progress),
            };
            if let Some(path) = trace {
                eprintln!(
                    "trace: {} (open it with `npx playwright show-trace {}`)",
                    path.display(),
                    path.display()
                );
            }
            match ran {
                Err(div) => {
                    say(pageon::replay::report(&div));
                    say(format!("diverged at step {} of {}", div.step, steps.len()));
                    Ok(5)
                }
                Ok(()) => {
                    if to.is_some() {
                        let v = d.view(kind).map_err(|e| {
                            eprintln!("error: {e}");
                            ExitCode::from(3)
                        })?;
                        println!("{v}");
                    } else {
                        say(format!("identical: {} steps", upto + 1));
                    }
                    Ok(0)
                }
            }
        };
        // Live, the operator's safety options replace the recorded ones.
        let operator = prepared.options;
        let run_as = |d: &mut dyn pageon::replay::Driver| {
            if live {
                run(&mut pageon::replay::Operator::new(d, operator))
            } else {
                run(d)
            }
        };
        if s.no_sandbox {
            let session = Session::new(env);
            if let Some(st) = &prepared.state {
                session.set_storage_state(st);
            }
            run_as(&mut pageon::replay::InProcess::new(&session))
        } else {
            let mut sb = Sandbox::new(env, SandboxOptions::default()).map_err(broken)?;
            if let Some(st) = &prepared.state {
                sb.set_storage_state(st).map_err(broken)?;
            }
            run_as(&mut pageon::replay::Caged::new(&mut sb))
        }
    };
    let mut config = prepared.config.clone().hold_writes(live);
    if approve {
        config = config.approver(ask);
    }
    match config.run_on(&rec, job) {
        Ok(Ok(code)) => ExitCode::from(code),
        Ok(Err(code)) => code,
        Err(e) => config_failed(&e),
    }
}

fn workflow(command: WorkflowCommand) -> ExitCode {
    match command {
        WorkflowCommand::Compile { recording, out } => {
            let steps = match pageon_env::Log::load_workflow_steps(&recording) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!(
                        "error: cannot read the recording {}: {e}\n  record one with `pageon fetch URL --act … --record FILE`",
                        recording.display()
                    );
                    return ExitCode::from(2);
                }
            };
            let wf = match pageon::workflow::compile(&steps) {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            };
            let refs = wf
                .steps
                .iter()
                .filter(|s| s.to_string().contains("(recorded ref)"))
                .count();
            if refs > 0 {
                eprintln!(
                    "warning: {refs} step(s) name a recorded ref (an older recording): they may drift"
                );
            }
            let json = serde_json::to_string_pretty(&wf).unwrap_or_default() + "\n";
            match &out {
                Some(path) => {
                    if let Err(e) = pageon_env::write_private(path, json.as_bytes()) {
                        eprintln!("error: cannot write {}: {e}", path.display());
                        return ExitCode::from(3);
                    }
                }
                None => print!("{json}"),
            }
            let params: Vec<&str> = wf.params.iter().map(|p| p.name.as_str()).collect();
            eprintln!(
                "compiled {} steps from {}{}",
                wf.steps.len(),
                wf.start,
                if params.is_empty() {
                    String::new()
                } else {
                    format!("; parameters: {}", params.join(", "))
                }
            );
            ExitCode::SUCCESS
        }
        WorkflowCommand::Export { file, out } => {
            let wf = match read_workflow(&file) {
                Ok(w) => w,
                Err(code) => return code,
            };
            let test = match pageon::workflow::playwright(&wf) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: cannot export {}: {e}", file.display());
                    return ExitCode::from(2);
                }
            };
            match &out {
                Some(path) => {
                    if let Err(e) = std::fs::write(path, &test) {
                        eprintln!("error: cannot write {}: {e}", path.display());
                        return ExitCode::from(1);
                    }
                }
                None => print!("{test}"),
            }
            let mut vars: Vec<&str> = test
                .split('"')
                .filter(|v| v.starts_with("PAGEON_PARAM_") || v.starts_with("PAGEON_SECRET_"))
                .collect();
            vars.sort_unstable();
            vars.dedup();
            eprintln!(
                "exported {} steps as a Playwright test{}",
                wf.steps.len(),
                if vars.is_empty() {
                    String::new()
                } else {
                    format!("; it reads {}", vars.join(", "))
                }
            );
            ExitCode::SUCCESS
        }
        WorkflowCommand::Run {
            approve,
            file,
            params,
            session: s,
        } => {
            let wf = match read_workflow(&file) {
                Ok(w) => w,
                Err(code) => return code,
            };
            let mut values = std::collections::HashMap::new();
            for p in &params {
                let Some((k, v)) = p.split_once('=') else {
                    eprintln!("error: {p:?}: expected NAME=VALUE");
                    return ExitCode::from(2);
                };
                values.insert(k.to_string(), v.to_string());
            }
            let prepared = match prepare(&s) {
                Ok(p) => p,
                Err(code) => return code,
            };
            let options = prepared.options;
            let r = with_env(&prepared.config, approve, false, |env| {
                let go = |d: &mut dyn pageon::replay::Driver| -> Result<u8, ExitCode> {
                    let report = pageon::workflow::run(d, &wf, &values, options, &mut |l| {
                        eprintln!("{l}");
                    })
                    .map_err(|e| {
                        eprintln!("error: {e}");
                        ExitCode::from(2)
                    })?;
                    eprintln!("{report}");
                    match &report.stop {
                        Some(stop) => {
                            println!("{}", stop.view);
                            Ok(7)
                        }
                        None => Ok(0),
                    }
                };
                if s.no_sandbox {
                    let session = Session::new(env);
                    if let Some(st) = &prepared.state {
                        session.set_storage_state(st);
                    }
                    go(&mut pageon::replay::InProcess::new(&session))
                } else {
                    let mut sb = Sandbox::new(env, SandboxOptions::default()).map_err(broken)?;
                    if let Some(st) = &prepared.state {
                        sb.set_storage_state(st).map_err(broken)?;
                    }
                    go(&mut pageon::replay::Caged::new(&mut sb))
                }
            });
            match r {
                Ok(code) => ExitCode::from(code),
                Err(code) => code,
            }
        }
    }
}

/// A workflow file, or exit 2 saying how to make one.
fn read_workflow(file: &std::path::Path) -> Result<pageon::workflow::Workflow, ExitCode> {
    let text = if file.as_os_str() == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(file)
    };
    text.map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .map_err(|e| {
            eprintln!(
                "error: cannot read the workflow {}: {e}\n  compile one with `pageon workflow compile RECORDING`",
                file.display()
            );
            ExitCode::from(2)
        })
}

fn mcp(
    http: Option<pageon::mcp::HttpOptions>,
    allow_javascript_exec: bool,
    otlp: Option<String>,
    // What the agent sees: how much views show, and which tools are listed.
    (detail, tools): (pageon_agent::Detail, pageon::mcp::Tools),
    (crawl_dir, crawl_identity): (Option<PathBuf>, Option<PathBuf>),
    watch: &Watch,
    s: &SessionArgs,
) -> ExitCode {
    if http.is_some() && s.save_state.is_some() {
        eprintln!(
            "error: --save-state needs pageon mcp over stdio (the HTTP server runs until it is stopped)\n  drop --http, or drop --save-state"
        );
        return ExitCode::from(2);
    }
    if http
        .as_ref()
        .is_some_and(|h| h.allow_origins.iter().any(|o| o == "*"))
    {
        eprintln!(
            "warning: --allow-origin '*' lets any web page you open in a browser drive pageon"
        );
    }
    let mut prepared = match prepare(s) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let sign_ins = match watch.sign_ins() {
        Ok(s) => s,
        Err(code) => return code,
    };
    let viewer = match watch.start(&mut prepared.config) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let approvals = watch.client(&mut prepared.config);
    let options = pageon::mcp::McpOptions {
        on_stdin: true,
        sandbox: !s.no_sandbox,
        max_requests: watch.max_requests,
        max_payload_bytes: watch.max_payload_bytes,
        load: prepared.options,
        budget: Budget::o200k(s.budget),
        state: prepared.state.clone(),
        http,
        allow_javascript_exec,
        otlp,
        detail,
        viewer,
        sign_ins,
        crawl_dir,
        crawl_identity,
        crawl_robots: s.robots != Some(RobotsArg::Ignore),
        approvals,
        tools,
        ..pageon::mcp::McpOptions::default()
    };
    // The same assembly an embedder gets.
    let stdin = std::io::stdin();
    match pageon::mcp::serve_with(&prepared.config, options, stdin.lock(), std::io::stdout()) {
        Ok(state) => match save_state(s, &state) {
            Ok(()) => ExitCode::SUCCESS,
            Err(code) => code,
        },
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(3)
        }
    }
}

fn cdp(port: u16, allow_origins: Vec<String>, discovery: bool, s: &SessionArgs) -> ExitCode {
    if allow_origins.iter().any(|o| o == "*") {
        eprintln!(
            "warning: --allow-origin '*' lets any web page you open in a browser drive pageon"
        );
    }
    let prepared = match prepare(s) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let r = with_env(&prepared.config, false, false, |env| {
        let server = pageon::cdp::server::Server::bind(pageon::cdp::server::ServerOptions {
            port,
            allow_origins,
            discovery,
        })
        .map_err(|e| {
            eprintln!(
                "error: cannot listen on 127.0.0.1:{port}: {e}\n  pick another --port, or --port 0 for a free one"
            );
            ExitCode::from(2)
        })?;
        let options = prepared.options;
        let failed = |e: String| {
            eprintln!("error: {e}");
            ExitCode::from(3)
        };
        let state = if s.no_sandbox {
            let session = Session::new(env);
            if let Some(st) = &prepared.state {
                session.set_storage_state(st);
            }
            use pageon::cdp::server::{Input, Proto};
            let mut cdp = Some(pageon::cdp::Session::new(&session, options.clone()));
            let mut bidi: Option<pageon::bidi::Session<'_, _>> = None;
            eprintln!("DevTools listening on {}", server.ws_url());
            eprintln!("WebDriver BiDi listening on {}", server.bidi_url());
            server
                .serve(&mut |proto, input| {
                    if proto == Proto::Bidi && bidi.is_none() {
                        let c = cdp.take().unwrap_or_else(|| {
                            pageon::cdp::Session::new(&session, options.clone())
                        });
                        bidi = Some(pageon::bidi::Session::over(c));
                    }
                    Ok(match (bidi.as_mut(), cdp.as_mut(), input) {
                        (Some(b), _, Input::Message(m)) => b.handle(m),
                        (Some(b), _, Input::Idle(ms)) => b.idle(ms),
                        (None, Some(c), Input::Message(m)) => c.handle(m),
                        (None, Some(c), Input::Idle(ms)) => c.idle(ms),
                        (None, None, _) => Vec::new(),
                    })
                })
                .map_err(failed)?;
            drop(bidi);
            drop(cdp);
            session.storage_state()
        } else {
            let mut sb = Sandbox::new(env, SandboxOptions::default()).map_err(broken)?;
            if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                eprintln!("{}", sb.receipt());
            }
            if let Some(st) = &prepared.state {
                sb.set_storage_state(st).map_err(broken)?;
            }
            eprintln!("DevTools listening on {}", server.ws_url());
            eprintln!("WebDriver BiDi listening on {}", server.bidi_url());
            server
                .serve(&mut |proto, input| {
                    use pageon::cdp::server::{Input, Proto};
                    match (proto, input) {
                        (Proto::Cdp, Input::Message(m)) => sb.cdp(m, options.clone()),
                        (Proto::Cdp, Input::Idle(ms)) => sb.cdp_idle(ms),
                        (Proto::Bidi, Input::Message(m)) => sb.bidi(m, options.clone()),
                        (Proto::Bidi, Input::Idle(ms)) => sb.bidi_idle(ms),
                    }
                    .map_err(|e| e.to_string())
                })
                .map_err(failed)?;
            sb.storage_state().map_err(broken)?
        };
        save_state(s, &state)
    });
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

/// Pages see UTC, in-process as in the content process: one zone on every machine, so replays
/// agree, and no hint of where the operator is.
#[allow(unsafe_code)]
fn pages_in_utc() {
    // SAFETY: called first in `main`, before any thread exists; nothing reads the environment
    // concurrently.
    unsafe { std::env::set_var("TZ", "UTC") };
}

// Keep presentation local to the client. A command may produce several lines of
// text, but a JSON caller always receives exactly one document after parsing.
#[derive(Default)]
struct Output {
    json: bool,
    body: Value,
}

// Redact values before serialization. Editing encoded JSON could corrupt escapes
// or remove delimiters. Structured evidence can contain caller-supplied URLs.
fn redact_fields(value: &mut Value) {
    match value {
        Value::String(s) => {
            if let std::borrow::Cow::Owned(redacted) = pageon_env::redact_params(s) {
                *s = redacted;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(redact_fields),
        Value::Object(o) => o.values_mut().for_each(redact_fields),
        _ => {}
    }
}

impl Output {
    fn error(&mut self, kind: &str, message: &str, guidance: &str) {
        if self.json {
            self.body["error"] = json!({"kind": kind, "message": message, "guidance": guidance});
        }
    }

    fn line(&mut self, line: &str) {
        if self.json {
            let text = self.body["text"].take();
            let mut s = match text {
                Value::String(mut s) => {
                    s.push('\n');
                    s
                }
                _ => String::new(),
            };
            s.push_str(line);
            self.body["text"] = Value::String(s);
        } else {
            println!("{line}");
        }
    }

    fn finish(mut self, code: ExitCode) -> ExitCode {
        if self.json {
            let ok = code == ExitCode::SUCCESS;
            if !ok && self.body["error"].is_null() {
                if code == ExitCode::from(2) {
                    self.error(
                        "usage",
                        "Invalid options or session configuration",
                        "Check stderr and the command's --help",
                    );
                } else {
                    self.error(
                        "command",
                        "Command failed",
                        "Check the diagnostic on stderr",
                    );
                }
            }
            self.body["ok"] = json!(ok);
            if ok && self.body["text"].is_null() {
                self.body["text"] = json!("");
            }
            redact_fields(&mut self.body);
            let mut stdout = std::io::stdout().lock();
            if serde_json::to_writer(&mut stdout, &self.body).is_err() || writeln!(stdout).is_err()
            {
                return ExitCode::from(3);
            }
        }
        code
    }
}

fn session_command(name: &str) -> bool {
    cli::SessionCommand::has_subcommand(name) && !matches!(name, "skill" | "session")
}

/// Derive the index from the same descriptions as each command's help.
fn grouped_help(command: &clap::Command) -> String {
    use std::fmt::Write as _;
    let mut groups = [const { String::new() }; 5];
    for cmd in command.get_subcommands().filter(|cmd| !cmd.is_hide_set()) {
        let group = match cmd.get_name() {
            "fetch" | "crawl" | "audit" | "bench" => 1,
            "mcp" | "cdp" => 2,
            "replay" | "workflow" => 3,
            "identity" | "skill" => 4,
            _ => 0,
        };
        let about = cmd.get_about().map(ToString::to_string).unwrap_or_default();
        let about = about
            .split("\n\n")
            .next()
            .unwrap_or_default()
            .replace('\n', " ");
        let _ = write!(groups[group], "\n  {:<11} {about}", cmd.get_name());
        for alias in cmd.get_visible_aliases() {
            let _ = write!(groups[group], " (alias: {alias})");
        }
    }
    let mut help = String::from("{about}\n\n{usage-heading} {usage}");
    for (heading, lines) in ["Session", "One-shot", "Servers", "Recordings", "Setup"]
        .into_iter()
        .zip(groups)
    {
        if !lines.is_empty() {
            let _ = write!(help, "\n\n{heading}:{lines}");
        }
    }
    help.push_str("\n  help        Show help for a command\n\nOptions:\n{options}");
    help
}

fn command_line() -> clap::Command {
    Cli::command().mut_subcommands(|mut cmd| {
        let session = session_command(cmd.get_name());
        if session {
            cmd = cmd.arg(
                clap::Arg::new("local_session")
                    .short('s')
                    .long("session")
                    .value_name("NAME")
                    .help("Use this named session"),
            );
        }
        if session || cmd.get_name() == "fetch" {
            cmd = cmd.arg(
                clap::Arg::new("json_reply")
                    .long("json")
                    .action(clap::ArgAction::SetTrue)
                    .help("Print one JSON result on stdout, including on failure"),
            );
        }
        cmd
    })
}

fn main() -> ExitCode {
    pages_in_utc();
    let args: Vec<_> = std::env::args_os().collect();
    // The broker starts a renderer with exactly one argument. Options such as
    // --probe and --help still go through normal CLI validation.
    if matches!(args.as_slice(), [_, cmd] if cmd == "content") {
        return content(false);
    }
    let mut command = command_line();
    if args.len() == 1
        || args
            .iter()
            .any(|a| a == "help" || a == "--help" || a == "-h")
    {
        let template = grouped_help(&command);
        command = command.help_template(template);
    }
    let mut matches = command
        .try_get_matches_from_mut(args)
        .unwrap_or_else(|e| e.exit());
    let global_session =
        matches.value_source("session_name") == Some(clap::parser::ValueSource::CommandLine);
    let local_session = matches.subcommand().and_then(|(_, sub)| {
        sub.try_get_one::<String>("local_session")
            .ok()
            .flatten()
            .cloned()
    });
    if global_session
        && (local_session.is_some() || !matches.subcommand_name().is_some_and(session_command))
    {
        command
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "use --session once with a session command",
            )
            .exit();
    }
    let json = matches.subcommand().is_some_and(|(_, sub)| {
        sub.try_get_one::<bool>("json_reply").ok().flatten() == Some(&true)
    });
    let startup = matches
        .subcommand_matches("open")
        .map(cli::startup_options)
        .unwrap_or_default();
    let mut cli = Cli::from_arg_matches_mut(&mut matches).unwrap_or_else(|e| e.exit());
    if let Some(name) = local_session {
        cli.session_name = name;
    }
    let mut output = Output {
        json,
        ..Output::default()
    };
    let code = run(cli, &mut output, startup);
    output.finish(code)
}

/// Bind the explicit local shortcut to one parsed HTTP origin before starting a session.
fn local_origin(target: &str, output: &mut Output) -> Result<String, ExitCode> {
    if let Ok(url) = url::Url::parse(target)
        && matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && pageon::Loopback::Any.allows(&url)
    {
        return Ok(url.origin().ascii_serialization());
    }
    let message = "--local requires a loopback HTTP or HTTPS URL without credentials";
    let guidance = "use localhost:PORT, 127.0.0.1:PORT or [::1]:PORT";
    output.error("local_origin", message, guidance);
    eprintln!("error: {message}\n  {guidance}");
    Err(ExitCode::from(2))
}

fn local_options(origin: &str) -> [String; 2] {
    [
        "--private-network=loopback".into(),
        format!("--origin={origin}"),
    ]
}

fn run(mut cli: Cli, output: &mut Output, startup: Vec<std::ffi::OsString>) -> ExitCode {
    if let Command::Audit {
        target,
        local,
        session,
        ..
    }
    | Command::Fetch {
        target,
        local,
        session,
        ..
    }
    | Command::Crawl {
        target,
        local,
        session,
        ..
    } = &mut cli.command
    {
        *target = pageon::resolve_target(target);
        if *local {
            let origin = match local_origin(target, output) {
                Ok(origin) => origin,
                Err(code) => return code,
            };
            session.private_network = PrivateNetwork::Loopback;
            session.origin.push(origin);
        }
    }
    if let Command::Mcp {
        local: Some(address),
        session,
        ..
    }
    | Command::Cdp {
        local: Some(address),
        session,
        ..
    } = &mut cli.command
    {
        match local_origin(&pageon::resolve_target(address), output) {
            Ok(origin) => session.origin.push(origin),
            Err(code) => return code,
        }
        session.private_network = PrivateNetwork::Loopback;
    }
    let (
        target,
        dump,
        extract,
        viewport,
        acts,
        approve,
        expect,
        prefer_markdown,
        from,
        whole_page,
        hidden,
        paint,
        session,
    ) = match cli.command {
        #[cfg(unix)]
        Command::Session(c) => return cli::run(&cli.session_name, c, output, startup),
        Command::Content { probe } => return content(probe),
        Command::Identity { command } => return identity(command),
        Command::Workflow { command } => return workflow(command),
        Command::Mcp {
            local: _,
            http,
            allow_origin,
            allow_javascript_exec,
            otlp,
            detail,
            crawl_dir,
            crawl_identity,
            tools,
            watch,
            session,
        } => {
            let detail = pageon_agent::Detail::parse(&detail).unwrap_or_default();
            let http = http.map(|port| pageon::mcp::HttpOptions {
                port,
                allow_origins: allow_origin,
            });
            return mcp(
                http,
                allow_javascript_exec,
                otlp,
                (detail, tools),
                (crawl_dir, crawl_identity),
                &watch,
                &session,
            );
        }
        Command::Replay {
            file,
            to,
            live,
            approve,
            dump,
            trace,
            report,
            session,
        } => {
            if report {
                return replay_report(&file);
            }
            return replay(&file, to, live, approve, dump, trace.as_deref(), &session);
        }
        Command::Cdp {
            local: _,
            port,
            allow_origin,
            discovery,
            session,
        } => return cdp(port, allow_origin, discovery, &session),
        Command::Audit {
            local: _,
            target,
            json,
            fail_under,
            session,
        } => return audit(&target, json, fail_under, &session),
        Command::Crawl {
            local: _,
            target,
            out,
            replace,
            limit,
            depth,
            time,
            prefix,
            exclude,
            scripts,
            map,
            query,
            external,
            warc,
            extract,
            hidden,
            json,
            session,
        } => {
            let extract = match extract.as_deref().map(cli::read_schema).transpose() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: schema refused: {e}");
                    return ExitCode::from(2);
                }
            };
            return crawl(
                crawl_cmd::Ask {
                    target,
                    out,
                    replace,
                    limit,
                    depth,
                    time,
                    prefix,
                    exclude,
                    scripts: match scripts {
                        ScriptsArg::Auto if session.no_js => pageon::crawl::Scripts::Off,
                        ScriptsArg::Auto => pageon::crawl::Scripts::Auto,
                        ScriptsArg::On => pageon::crawl::Scripts::On,
                        ScriptsArg::Off => pageon::crawl::Scripts::Off,
                    },
                    map,
                    query,
                    external,
                    warc,
                    extract,
                    hidden,
                    json,
                    sandbox: !session.no_sandbox,
                    robots: true,
                },
                &session,
            );
        }
        Command::Bench {
            local,
            pages,
            runs,
            refresh,
            json,
            samples,
            against,
            options,
        } => {
            let mut local_pages = Vec::new();
            if local {
                for page in &pages {
                    let target = pageon::resolve_target(page);
                    match local_origin(&target, output) {
                        Ok(origin) => local_pages.push((target, local_options(&origin))),
                        Err(code) => return code,
                    }
                }
            }
            return bench::run(&bench::Ask {
                local_pages: &local_pages,
                pages: &pages,
                runs,
                refresh,
                json,
                samples,
                against: against.as_deref(),
                options: &options,
            });
        }
        Command::Fetch {
            local: _,
            target,
            dump,
            extract,
            viewport,
            acts,
            approve,
            expect,
            prefer_markdown,
            from,
            whole_page,
            hidden,
            paint,
            session,
        } => (
            target,
            dump,
            extract,
            viewport,
            acts,
            approve,
            expect,
            prefer_markdown,
            from,
            whole_page,
            hidden,
            paint,
            session,
        ),
    };
    let expect = match pageon::verify::parse_all(&expect) {
        Ok(checks) => checks.into_iter().zip(expect).collect(),
        Err(e) => {
            output.error("usage", &e, "Check --expect syntax");
            eprintln!("error: {}", diagnostic(&e));
            return ExitCode::from(2);
        }
    };
    let extract = match extract.as_deref().map(cli::read_schema).transpose() {
        Ok(v) => v,
        Err(e) => {
            output.error("schema", &e, "Fix the schema");
            eprintln!("error: {}", diagnostic(&e));
            return ExitCode::from(2);
        }
    };
    let mut actions = Vec::new();
    for a in &acts {
        match a.parse::<Action>() {
            Ok(x) => actions.push(x),
            Err(e) => {
                output.error("usage", &e, "Check --act syntax");
                eprintln!("error: {}", diagnostic(&e));
                return ExitCode::from(2);
            }
        }
    }
    let mut prepared = match prepare_with_output(&session, Some(output)) {
        Ok(p) => p,
        Err(code) => return code,
    };
    prepared.options.prefer_markdown = prefer_markdown;
    let result = with_env(&prepared.config, approve, false, |env| {
        fetch(
            env,
            Fetch {
                target: &target,
                dump,
                extract,
                paint: &paint,
                viewport,
                actions,
                expect,
                from,
                whole_page,
                hidden,
                budget: Budget::o200k(session.budget),
                session: &session,
                prepared: &prepared,
            },
            output,
        )
    });
    let (text, status, refusal) = match result {
        Ok(d) => d,
        Err(code) => return code,
    };
    let text = terminal_safe(&pageon_env::redact_params(&text)).into_owned();
    if output.json {
        output.body["text"] = Value::String(text);
        output.body["http_status"] = json!(status);
        if let Some(r) = refusal {
            output.body["refusal"] = json!(r);
            output.error("refusal", &r.to_string(), &fetch_guidance(&r));
            return ExitCode::from(6);
        }
        if status >= 400 {
            output.error(
                "http",
                &format!("The server answered {status}"),
                "Inspect the returned error page",
            );
            return ExitCode::from(4);
        }
        return ExitCode::SUCCESS;
    }
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    if !text.is_empty() && !text.ends_with('\n') {
        let _ = out.write_all(b"\n");
    }
    if let Some(r) = refusal {
        eprintln!("refused: {r}\n  {}", fetch_guidance(&r));
        return ExitCode::from(6);
    }
    if status >= 400 {
        eprintln!(
            "error: the server answered {status}\n  the page above is the server's error page"
        );
        return ExitCode::from(4);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn help_covers_each_public_command_and_flag() {
        let cmd = command_line();
        let help = grouped_help(&cmd);
        for sub in cmd.get_subcommands().filter(|c| !c.is_hide_set()) {
            let name = sub.get_name();
            assert!(sub.get_about().is_some(), "{name}");
            assert_eq!(
                help.lines()
                    .filter(|l| l.split_whitespace().next() == Some(name))
                    .count(),
                1,
                "{name}"
            );
            for arg in sub
                .get_arguments()
                .filter(|a| !a.is_hide_set() && a.get_long().is_some())
            {
                assert!(arg.get_help().is_some(), "{name} {}", arg.get_id());
            }
        }
    }
}
