//! `pageon mcp`: a browser for agents over MCP, and what supervises a session.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;

use crate::cdp::warn_of_any_origin;
use crate::options::{LocalAddress, SessionArgs, ViewBudget};
use crate::output::Output;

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
#[derive(Args)]
#[command(verbatim_doc_comment)]
pub struct McpArgs {
    #[command(flatten)]
    local: LocalAddress,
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
    view: ViewBudget,
    #[command(flatten)]
    session: SessionArgs,
}

impl McpArgs {
    pub fn run(mut self, output: &mut Output) -> ExitCode {
        if let Err(code) = self.local.grant(&mut self.session.network, output) {
            return code;
        }
        let http = self.http.map(|port| pageon::mcp::HttpOptions {
            port,
            allow_origins: self.allow_origin,
        });
        let s = &self.session;
        if http.is_some() && s.save_state.is_some() {
            eprintln!(
                "error: --save-state needs pageon mcp over stdio (the HTTP server runs until it is stopped)\n  drop --http, or drop --save-state"
            );
            return ExitCode::from(2);
        }
        if let Some(h) = &http {
            warn_of_any_origin(&h.allow_origins);
        }
        let mut prepared = match s.prepare(None) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let sign_ins = match self.watch.sign_ins() {
            Ok(s) => s,
            Err(code) => return code,
        };
        let viewer = match self.watch.start(&mut prepared.config) {
            Ok(v) => v,
            Err(code) => return code,
        };
        let approvals = self.watch.client(&mut prepared.config);
        let options = pageon::mcp::McpOptions {
            on_stdin: true,
            sandbox: !s.network.no_sandbox,
            max_requests: self.watch.max_requests,
            max_payload_bytes: self.watch.max_payload_bytes,
            load: prepared.options,
            budget: self.view.tokens(),
            state: prepared.state.clone(),
            http,
            allow_javascript_exec: self.allow_javascript_exec,
            otlp: self.otlp,
            detail: pageon_agent::Detail::parse(&self.detail).unwrap_or_default(),
            viewer,
            sign_ins,
            crawl_dir: self.crawl_dir,
            crawl_identity: self.crawl_identity,
            crawl_robots: s.network.crawl_robots(),
            approvals,
            tools: self.tools,
            ..pageon::mcp::McpOptions::default()
        };
        // The same assembly an embedder gets.
        let stdin = std::io::stdin();
        match pageon::mcp::serve_with(&prepared.config, options, stdin.lock(), std::io::stdout()) {
            Ok(state) => match s.save_state(&state) {
                Ok(()) => ExitCode::SUCCESS,
                Err(code) => code,
            },
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(3)
            }
        }
    }
}

/// What an agent's session adds to the page options: supervision and sign-ins.
#[derive(Args)]
pub struct Watch {
    /// Lower the sandbox request ceiling (0–10000), shared by tabs, redirects and previews.
    #[arg(long, value_name = "N", conflicts_with = "no_sandbox")]
    pub max_requests: Option<usize>,
    /// Lower the shared decoded payload ceiling in bytes (0–268435456), across both directions.
    #[arg(long, value_name = "N", conflicts_with = "no_sandbox")]
    pub max_payload_bytes: Option<usize>,
    /// A sign-in workflow (`pageon workflow compile` of a recorded login) whose start page is
    /// the site's sign-in page: when an action finds the session signed out of that site,
    /// pageon runs it and opens the page again (repeatable, one per site).
    #[arg(long = "sign-in", value_name = "FILE")]
    pub sign_in: Vec<PathBuf>,
    /// Serve a page that shows each step and pauses the session (its URL on stderr).
    #[arg(long)]
    pub ui: bool,
    /// Ask before each write the policy holds (writes to an --origin, after reading another
    /// site with --cross-site-writes refuse, a guard's ask): in the viewer page (`ui`, the
    /// default; implies --ui), or in the MCP client's own dialog (`client`: form elicitation).
    #[arg(long, value_name = "WHERE", num_args = 0..=1, require_equals = true, default_missing_value = "ui")]
    pub approve: Option<Approve>,
}

/// Where `pageon mcp --approve` asks.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Approve {
    /// The viewer page.
    Ui,
    /// The MCP client's user, through form elicitation.
    Client,
}

impl Watch {
    /// Whether writes are approved in the MCP client.
    pub fn asks_client(&self) -> bool {
        self.approve == Some(Approve::Client)
    }

    /// The sign-ins, loaded and checked.
    pub fn sign_ins(&self) -> Result<Vec<pageon::sign_in::SignIn>, ExitCode> {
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
    pub fn client(&self, config: &mut pageon::Config) -> Option<pageon::mcp::ClientApprovals> {
        if !self.asks_client() {
            return None;
        }
        let approvals = pageon::mcp::ClientApprovals::new();
        *config = config.clone().approver(approvals.approver());
        Some(approvals)
    }

    /// Starts the viewer when asked and makes it the approver with --approve.
    pub fn start(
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
