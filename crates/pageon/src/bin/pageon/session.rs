//! Named sessions from the shell: `pageon open` starts a background pageon serving MCP on a
//! private Unix socket; every other command sends one tool call and prints the reply.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::time::Duration;

use base64::Engine as _;
use clap::{Args, Subcommand, ValueEnum};
use serde::Deserialize as _;
use serde_json::{Value, json};

use crate::mcp::Watch;
use crate::options::{SessionArgs, ViewBudget, local_options, local_origin, read_schema};
use crate::output::{Output, config_failed, diagnostic, terminal_safe};

/// The steps of `pageon do`.
const STEPS: &str = "\
Steps:
  click e5 | click 120,40      a ref, or a point of the viewport
  type e3 \"ada\"               replaces the text; secret://NAME types a secret
  select e7 Germany            an option by its text or value
  press Enter | press ctrl+a   keys, also in a row: press Down Down
  hover e2 | drag e3 e7        the pointer
  scroll down | scroll e12     a page on, or an element into view
  upload e4 cv                 a file given with --file when the session started
  paste e3 \"text\"              from the clipboard
  wait 500 · wait 3s           let time pass
  goto URL | back | forward    another page";

/// The agent skill `pageon skill` prints.
const SKILL: &str = include_str!("skill.md");

/// Options of the session itself (given to `open`, used when it starts).
#[derive(Args)]
pub struct OpenArgs {
    /// Close the session after this long without a command (`90s`, `2h`); 0 keeps it until
    /// `pageon close`.
    #[arg(long, value_name = "DURATION", default_value = "30m", value_parser = crate::duration::parse)]
    idle: Duration,
    /// How much views show at the start: full, or compact (no text runs).
    #[arg(long, value_name = "LEVEL", default_value = "full", value_parser = ["full", "compact"])]
    detail: String,
    #[command(flatten)]
    watch: Watch,
    #[command(flatten)]
    view: ViewBudget,
    #[command(flatten)]
    session: SessionArgs,
}

/// What the action should do, checked after it (exit 8 when one fails).
#[derive(Args, Default)]
pub struct Checks {
    /// An expectation (repeatable): `url /orders`, `see "Thanks"`, `see button "Pay"`,
    /// `no "Error"`, `request POST /orders 2xx`, `download *.pdf`.
    #[arg(long = "expect", value_name = "CHECK")]
    expect: Vec<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Direction {
    Down,
    Up,
    Left,
    Right,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ViewKind {
    /// The agent view (elements with refs).
    Ax,
    /// The main content as Markdown, links with refs.
    Markdown,
    /// Readable text.
    Text,
    /// Every request, blocked ones with the reason.
    Requests,
    /// Script errors.
    Errors,
    /// Recent console messages and script errors from a live tab.
    Console,
    /// What the page says about itself: metadata, feeds and structured data, as JSON.
    Data,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum TabAction {
    List,
    New,
    Select,
    Close,
}

/// The session commands (flattened into `pageon`'s own).
#[derive(Subcommand)]
pub enum SessionCommand {
    /// Open a page in a named session (-s), starting the session on first use.
    ///
    /// Examples:
    ///   pageon open https://example.com
    ///   pageon open https://shop.example --origin https://shop.example --secret shop@https://shop.example --approve
    ///   pageon open localhost:3000 --local
    ///   pageon open localhost:3000 --local --read-origin https://cdn.example
    ///   pageon -s b open https://other.example      # a second, separate session
    ///
    /// Session options apply when the session starts; `pageon close` ends it (writing
    /// --save-state and --record). Then: click, type, press, view, find, screenshot, …
    #[command(verbatim_doc_comment, visible_alias = "goto")]
    Open {
        /// Allow the target's loopback origin, including its port (plus any --origin and
        /// --read-origin).
        #[arg(long, conflicts_with_all = ["private_network", "deny_network"])]
        local: bool,
        /// An http(s) URL, a local file (with --allow-files), or download:N.
        url: String,
        #[command(flatten)]
        open: OpenArgs,
        #[command(flatten)]
        checks: Checks,
    },
    /// The session process (started by `pageon open`).
    #[command(hide = true)]
    Session {
        /// Ignored (the URL `open` was given).
        url: Option<String>,
        #[command(flatten)]
        open: OpenArgs,
    },
    /// Click an element (a ref from the view, e.g. e5) or a point of the screenshot (120,40).
    Click {
        /// A ref from the view, e.g. e5, or the exact name of an element.
        #[arg(value_name = "REF")]
        r#ref: String,
        /// Another click: right, double, triple, middle, or keys to hold (ctrl+shift).
        #[arg(value_name = "HOW")]
        how: Vec<String>,
        /// Answer dialogs for this action only (accept, dismiss, or plain prompt text).
        #[arg(long)]
        dialog: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Replace an element's text (`secret://NAME` types a session secret).
    Type {
        /// A ref from the view, e.g. e5, or the exact name of an element.
        #[arg(value_name = "REF")]
        r#ref: String,
        /// The text, or secret://NAME.
        text: String,
        /// Press Enter afterwards.
        #[arg(long)]
        submit: bool,
        /// Answer dialogs for this action only (accept, dismiss, or plain prompt text).
        #[arg(long)]
        dialog: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Press keys on the focused element: Enter, ArrowDown, one character, or a chord like ctrl+a.
    Press {
        /// A key, a chord (`Shift+Tab`), or several with spaces between.
        key: String,
        /// Answer dialogs for this action only (accept, dismiss, or plain prompt text).
        #[arg(long)]
        dialog: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Select options of a <select> by label or value (or that text in another element).
    Select {
        /// A ref from the view, e.g. e5, or the exact name of an element.
        #[arg(value_name = "REF")]
        r#ref: String,
        /// Option values or labels.
        #[arg(required = true)]
        values: Vec<String>,
        /// Answer dialogs for this action only (accept, dismiss, or plain prompt text).
        #[arg(long)]
        dialog: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Paste text into an element, or the focused one.
    Paste {
        /// The text to paste.
        text: String,
        /// The element (default: the focused one).
        #[arg(long, value_name = "REF")]
        r#ref: Option<String>,
        /// Answer dialogs for this action only (accept, dismiss, or plain prompt text).
        #[arg(long)]
        dialog: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Move the pointer onto an element.
    Hover {
        /// A ref from the view, e.g. e5, or the exact name of an element.
        #[arg(value_name = "REF")]
        r#ref: String,
        #[command(flatten)]
        checks: Checks,
    },
    /// Drag an element onto another.
    Drag {
        /// A ref from the view, e.g. e5, or the exact name of an element.
        #[arg(value_name = "REF")]
        r#ref: String,
        /// Where to drop it: a ref, or the name of a region, list, group or heading.
        #[arg(value_name = "TO")]
        to: String,
        #[command(flatten)]
        checks: Checks,
    },
    /// Scroll the page (or --ref's container) by a page or --pixels; with only --ref, bring
    /// it into view.
    Scroll {
        /// Direction to scroll. Omit to reveal the element given by --ref.
        #[arg(value_enum)]
        direction: Option<Direction>,
        /// How far (default: a page).
        #[arg(long)]
        pixels: Option<f64>,
        /// The container to scroll, or the element to bring into view.
        #[arg(long, value_name = "REF")]
        r#ref: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Let up to MS milliseconds pass on the page; with --expect, until that holds.
    Wait {
        /// Milliseconds (at most 60000).
        ms: u64,
        #[command(flatten)]
        checks: Checks,
    },
    /// Go back in the tab's history.
    Back {
        #[command(flatten)]
        checks: Checks,
    },
    /// Go forward in the tab's history.
    Forward {
        #[command(flatten)]
        checks: Checks,
    },
    /// Put staged files (`--file NAME@ORIGIN=PATH` at open) into a file input.
    Upload {
        /// A ref from the view, e.g. e5, or the exact name of an element.
        #[arg(value_name = "REF")]
        r#ref: String,
        /// Staged file names.
        #[arg(required = true, value_name = "NAME")]
        files: Vec<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// What changed since the last view (--full: the whole view; REF: that part of the page).
    Observe {
        /// A ref from the view or a name, e.g. e5: only what is in it.
        #[arg(value_name = "REF")]
        r#ref: Option<String>,
        /// Return the entire view, including unchanged elements.
        #[arg(long)]
        full: bool,
        /// How much views show from now on.
        #[arg(long, value_name = "LEVEL", value_parser = ["full", "compact"])]
        detail: Option<String>,
    },
    /// The whole page: the agent view (default), markdown, text, data, requests, errors or
    /// console.
    View {
        /// View to return.
        #[arg(value_enum, default_value = "ax")]
        kind: ViewKind,
        /// Read on: the number in the last line of the part before (markdown, text).
        #[arg(long, value_name = "N")]
        from: Option<usize>,
        /// Append destination definitions to the markdown view.
        #[arg(long)]
        links: bool,
        /// The whole page in the markdown view: navigation, header, footer and asides too.
        #[arg(long)]
        whole_page: bool,
        /// After the visible text of the markdown view, also what the page does not show (closed
        /// menus, dialogs), after the mark `@hidden`. Injected instructions hide there.
        #[arg(long)]
        hidden: bool,
    },
    /// Extract records with a schema of CSS selectors, as JSON (refs for controls).
    ///
    /// Examples:
    ///   pageon extract '{"items": ".product", "fields": {"name": "h2", "price": {"css": ".price", "type": "number"}, "add": {"css": "button", "type": "ref"}}}'
    ///   pageon extract @schema.json --json
    Extract {
        /// The schema as JSON, or @FILE.
        schema: String,
    },
    /// Find elements by words in their role, name, value or nearby text.
    Find {
        /// Words to look for, e.g. delete ada.
        #[arg(required = true)]
        query: Vec<String>,
        /// Search under one exact, unique heading in the top document.
        #[arg(long)]
        under: Option<String>,
        /// At most this many (default 20, maximum 20 with --under).
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Write a screenshot to FILE (.png or .jpg); notes (legend, provenance) on stdout.
    Screenshot {
        /// The image file (.png, .jpg).
        file: PathBuf,
        /// Label every visible control with its ref.
        #[arg(long)]
        marks: bool,
        /// Paint over third-party frames and text a person cannot read.
        #[arg(long)]
        mask: bool,
        /// The whole page instead of the viewport.
        #[arg(long)]
        full_page: bool,
        /// Only this element.
        #[arg(long, value_name = "REF", conflicts_with_all = ["full_page", "region"])]
        r#ref: Option<String>,
        /// Only this box, in viewport pixels; it may reach below the viewport.
        #[arg(long, value_name = "X0,Y0,X1,Y1", conflicts_with = "full_page", value_parser = crate::fetch::region)]
        region: Option<pageon::Rect>,
        /// Device pixels per CSS pixel, 0.25 to 2.
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
    },
    /// Save a download of this session (`download:1` in an outcome) as a file.
    Save {
        /// The download's handle.
        #[arg(value_name = "DOWNLOAD")]
        handle: String,
        /// A folder, or the name of a new file [default: here, under its own name].
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Inspect a recent write receipt without acting again.
    Receipt { id: String },
    /// Show session usage and limits without a page action.
    Usage,
    /// Tabs: list (default), new URL, select tN, close [tN].
    Tabs {
        /// List, open, select or close a tab.
        #[arg(value_enum, default_value = "list")]
        action: TabAction,
        /// The URL (new) or the tab (select, close).
        target: Option<String>,
    },
    /// Rebuild the page exactly as at an earlier step (default: undo the last), sending
    /// nothing again.
    Reset {
        /// The step (each reply ends with `step N`); 0 is the open.
        step: Option<u64>,
    },
    /// Do several steps in one call. Ends early at a failed step, a refused request, an
    /// invalid form or a new page, and says what did not run.
    #[command(after_help = STEPS)]
    Do {
        /// Steps as text: 'type e3 "ada"' 'select e7 Germany' 'click e5' (at most 16).
        #[arg(required = true, value_name = "STEP")]
        steps: Vec<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Preview actions offline. Writes are held and missing resources stop the preview.
    Lookahead {
        /// Actions as text: "click e5", "type e3 ada", "press Enter".
        #[arg(required = true)]
        actions: Vec<String>,
    },
    /// Call a tool the page declares (WebMCP), with a JSON object of arguments.
    Call {
        /// The tool's name, as listed in the view.
        name: String,
        /// Its arguments, e.g. '{"query": "shoes"}'.
        #[arg(value_name = "JSON")]
        arguments: Option<String>,
        /// The tool's origin, when two frames declare the same name.
        #[arg(long)]
        origin: Option<String>,
        /// Answer dialogs for this action only (accept, dismiss, or plain prompt text).
        #[arg(long)]
        dialog: Option<String>,
        #[command(flatten)]
        checks: Checks,
    },
    /// Ask a person to take over (a CAPTCHA, a second factor): prints a link, waits for Done.
    Takeover {
        /// Why a person is needed, shown to them.
        reason: String,
        /// How long to wait (`10m`, at most `1h`).
        #[arg(long, value_name = "DURATION", value_parser = crate::duration::parse)]
        timeout: Option<Duration>,
    },
    /// End the session (or --all), writing --save-state and --record.
    Close {
        /// Close every named session.
        #[arg(long)]
        all: bool,
    },
    /// List the running sessions and their tabs.
    Sessions,
    /// Print the session's viewer URL (opened with --ui or --approve).
    Ui,
    /// Print the agent skill (SKILL.md), or install it with --install [DIR].
    ///
    /// Examples:
    ///   pageon skill --install                 # .claude/skills/pageon/SKILL.md
    ///   pageon skill --install ~/.codex/skills
    #[command(verbatim_doc_comment)]
    Skill {
        /// Write DIR/pageon/SKILL.md [default DIR: .claude/skills].
        #[arg(long, value_name = "DIR", num_args = 0..=1, default_missing_value = ".claude/skills")]
        install: Option<PathBuf>,
    },
}

impl SessionCommand {
    /// The command's `--expect` values.
    fn expectations(&self) -> Vec<String> {
        match self {
            Self::Open { checks, .. }
            | Self::Click { checks, .. }
            | Self::Do { checks, .. }
            | Self::Type { checks, .. }
            | Self::Press { checks, .. }
            | Self::Select { checks, .. }
            | Self::Paste { checks, .. }
            | Self::Hover { checks, .. }
            | Self::Drag { checks, .. }
            | Self::Scroll { checks, .. }
            | Self::Wait { checks, .. }
            | Self::Back { checks }
            | Self::Forward { checks }
            | Self::Upload { checks, .. }
            | Self::Call { checks, .. } => checks.expect.clone(),
            _ => Vec::new(),
        }
    }
}

/// Runs a session command for session `name`.
pub fn run(
    name: &str,
    command: SessionCommand,
    output: &mut Output,
    mut startup: Vec<OsString>,
) -> ExitCode {
    if let Err(e) = check_name(name) {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    match command {
        SessionCommand::Skill { install } => return skill(install),
        SessionCommand::Sessions => return sessions(output),
        SessionCommand::Ui => return ui(name, output),
        SessionCommand::Close { all } => return close(name, all, output),
        SessionCommand::Session { open, .. } => return session(name, &open),
        _ => {}
    }
    let dir = match dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    if let SessionCommand::Open { open, .. } = &command
        && open.watch.asks_client()
    {
        let (message, fix) = (
            "--approve=client asks in the dialog of an MCP client, and a named session has none",
            "use --approve, which asks in the viewer page",
        );
        output.error("usage", message, fix);
        eprintln!("error: {message}\n  {fix}");
        return ExitCode::from(2);
    }
    // Refuse malformed grants before writing startup options or replacing an empty session.
    if let SessionCommand::Open { open, .. } = &command
        && let Err(error) = open.session.network.scoped_config().permissions()
    {
        output.error("invalid_origin", &error.to_string(), &error.guidance());
        return config_failed(&error);
    }
    let local = matches!(command, SessionCommand::Open { local: true, .. });
    let save = match &command {
        SessionCommand::Save { path, .. } => Some(path.clone()),
        _ => None,
    };
    let (tool, args, image) = match tool_call(command) {
        Ok(Some(call)) => call,
        Ok(None) => return ExitCode::SUCCESS,
        Err(code) => return code,
    };
    let sock = dir.join(format!("{name}.sock"));
    // Unix socket paths are short (104 bytes on macOS, 108 on Linux).
    if sock.as_os_str().len() > 103 {
        eprintln!(
            "error: {} is too long for a socket ({} bytes, at most 103)\n  set PAGEON_SESSIONS to a shorter private directory",
            sock.display(),
            sock.as_os_str().len()
        );
        return ExitCode::from(2);
    }
    let started = if tool == "browser_open" {
        if local {
            match local_origin(args["url"].as_str().unwrap_or_default(), output) {
                Ok(origin) => startup.extend(local_options(&origin).map(OsString::from)),
                Err(code) => return code,
            }
        }
        match ensure(name, &dir, &sock, &startup, output) {
            Ok(child) => child,
            Err(code) => return code,
        }
    } else {
        None
    };
    let stream = match connect(&sock) {
        Some(s) => s,
        None => {
            let s = if name == "default" {
                String::new()
            } else {
                format!("-s {name} ")
            };
            output.error(
                "no_session",
                &format!("No session {name:?}"),
                &format!("Start one with pageon {s}open URL"),
            );
            eprintln!("error: no session {name:?}\n  start one with: pageon {s}open URL");
            return ExitCode::from(2);
        }
    };
    if let Some(path) = save {
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": tool, "params": args});
        return saved(exchange(stream, &msg), &path, output);
    }
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
    "name": tool, "arguments": args,
    "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "progressToken": 1,
    "pageon/startedPid": started.as_ref().map(|(child, _)| child.id()),
    }}});
    match exchange(stream, &msg) {
        Some(reply) => {
            if reply["closing"] == true
                && let Some((mut child, _guard)) = started
            {
                // Wait for this session to release its socket and options before retry.
                let _ = child.wait();
            }
            print_reply(reply, image.as_deref(), tool == "browser_open", output)
        }
        None => {
            eprintln!(
                "error: session {name:?} ended without answering\n  see {}",
                dir.join(format!("{name}.log")).display()
            );
            ExitCode::from(3)
        }
    }
}

/// The tool and arguments a command calls (`None`: nothing to call), and for screenshots the
/// file the image goes to.
#[allow(clippy::type_complexity)]
fn tool_call(
    c: SessionCommand,
) -> Result<Option<(&'static str, Value, Option<PathBuf>)>, ExitCode> {
    let mut image = None;
    let expect = c.expectations();
    let answer = match &c {
        SessionCommand::Click { dialog, .. }
        | SessionCommand::Type { dialog, .. }
        | SessionCommand::Press { dialog, .. }
        | SessionCommand::Select { dialog, .. }
        | SessionCommand::Paste { dialog, .. }
        | SessionCommand::Call { dialog, .. } => dialog.clone(),
        _ => None,
    };
    let (tool, args) = match c {
        SessionCommand::Open { url, .. } => {
            ("browser_open", json!({"url": pageon::resolve_target(&url)}))
        }
        SessionCommand::Click { r#ref, how, .. } => {
            let mut args = json!({"ref": r#ref});
            if !how.is_empty() {
                args["how"] = json!(how.join(" "));
            }
            ("browser_click", args)
        }
        SessionCommand::Type {
            r#ref,
            text,
            submit,
            ..
        } => (
            "browser_type",
            json!({"ref": r#ref, "text": text, "submit": submit}),
        ),
        SessionCommand::Press { key, .. } => ("browser_press", json!({"key": key})),
        SessionCommand::Select { r#ref, values, .. } => {
            ("browser_select", json!({"ref": r#ref, "values": values}))
        }
        SessionCommand::Paste { text, r#ref, .. } => {
            let mut a = json!({"text": text});
            if let Some(r) = r#ref {
                a["ref"] = json!(r);
            }
            ("browser_paste", a)
        }
        SessionCommand::Hover { r#ref, .. } => ("browser_hover", json!({"ref": r#ref})),
        SessionCommand::Drag { r#ref, to, .. } => ("browser_drag", json!({"ref": r#ref, "to": to})),
        SessionCommand::Scroll {
            direction,
            pixels,
            r#ref,
            ..
        } => {
            let mut a = json!({});
            if let Some(d) = direction {
                a["direction"] = json!(match d {
                    Direction::Down => "down",
                    Direction::Up => "up",
                    Direction::Left => "left",
                    Direction::Right => "right",
                });
            }
            if let Some(p) = pixels {
                a["pixels"] = json!(p);
            }
            if let Some(r) = r#ref {
                a["ref"] = json!(r);
            }
            ("browser_scroll", a)
        }
        SessionCommand::Wait { ms, .. } => ("browser_wait", json!({"ms": ms})),
        SessionCommand::Back { .. } => ("browser_back", json!({})),
        SessionCommand::Forward { .. } => ("browser_forward", json!({})),
        SessionCommand::Upload { r#ref, files, .. } => {
            ("browser_upload", json!({"ref": r#ref, "files": files}))
        }
        SessionCommand::Observe {
            r#ref,
            full,
            detail,
        } => {
            let mut a = json!({"full": full});
            if let Some(r) = r#ref {
                a["ref"] = json!(r);
            }
            if let Some(d) = detail {
                a["detail"] = json!(d);
            }
            ("browser_observe", a)
        }
        SessionCommand::View {
            kind,
            from,
            links,
            whole_page,
            hidden,
        } => match kind {
            _ if from.is_some() && !matches!(kind, ViewKind::Markdown | ViewKind::Text) => {
                eprintln!("error: --from applies to view markdown and view text");
                return Err(ExitCode::from(2));
            }
            // The text is the whole page anyway.
            _ if (links || hidden || (whole_page && !matches!(kind, ViewKind::Text)))
                && !matches!(kind, ViewKind::Markdown) =>
            {
                let flag = match (links, whole_page) {
                    (true, _) => "--links",
                    (_, true) => "--whole-page",
                    _ => "--hidden",
                };
                eprintln!("error: {flag} requires view markdown");
                return Err(ExitCode::from(2));
            }
            ViewKind::Ax => ("browser_observe", json!({"full": true})),
            ViewKind::Markdown => (
                "browser_view",
                json!({"kind": "markdown", "from": from.unwrap_or(0), "links": links, "whole_page": whole_page, "hidden": hidden}),
            ),
            ViewKind::Text => (
                "browser_view",
                json!({"kind": "text", "from": from.unwrap_or(0)}),
            ),
            ViewKind::Requests => ("browser_view", json!({"kind": "requests"})),
            ViewKind::Console => ("browser_view", json!({"kind": "console"})),
            ViewKind::Errors => ("browser_view", json!({"kind": "errors"})),
            ViewKind::Data => ("browser_view", json!({"kind": "data"})),
        },
        SessionCommand::Extract { schema } => {
            let schema = read_schema(&schema).map_err(|e| {
                eprintln!("error: {e}");
                ExitCode::from(2)
            })?;
            ("browser_view", json!({"kind": "data", "schema": schema}))
        }
        SessionCommand::Find {
            query,
            limit,
            under,
        } => {
            let mut a = json!({"query": query.join(" ")});
            if let Some(h) = under {
                a["under"] = json!(h);
            }
            if let Some(l) = limit {
                a["limit"] = json!(l);
            }
            ("browser_find", a)
        }
        SessionCommand::Screenshot {
            file,
            marks,
            mask,
            full_page,
            r#ref,
            region,
            scale,
            ..
        } => {
            let ext = file
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            let format = match ext.as_deref() {
                Some("png") => "png",
                Some("jpg" | "jpeg") => "jpeg",
                _ => {
                    eprintln!("error: {}: name a .png or .jpg file", file.display());
                    return Err(ExitCode::from(2));
                }
            };
            let mut a = json!({"marks": marks, "mask": mask, "full_page": full_page, "format": format, "scale": scale});
            if let Some(r) = r#ref {
                a["ref"] = json!(r);
            }
            if let Some(r) = region {
                a["region"] = json!([r.x, r.y, r.x + r.width, r.y + r.height]);
            }
            image = Some(file);
            ("browser_screenshot", a)
        }
        SessionCommand::Usage => ("browser_tabs", json!({"action":"usage"})),
        SessionCommand::Receipt { id } => ("browser_receipt", json!({"id":id})),
        SessionCommand::Tabs { action, target, .. } => {
            let a = match (action, target) {
                (TabAction::List, _) => json!({"action": "list"}),
                (TabAction::New, Some(url)) => {
                    json!({"action": "new", "url": pageon::resolve_target(&url)})
                }
                (TabAction::New, None) => {
                    eprintln!("error: tabs new needs a URL\n  pageon tabs new https://example.com");
                    return Err(ExitCode::from(2));
                }
                (TabAction::Select, Some(t)) => json!({"action": "select", "tab": t}),
                (TabAction::Select, None) => {
                    eprintln!(
                        "error: tabs select needs a tab\n  pageon tabs select t2 (see pageon tabs)"
                    );
                    return Err(ExitCode::from(2));
                }
                (TabAction::Close, t) => {
                    let mut a = json!({"action": "close"});
                    if let Some(t) = t {
                        a["tab"] = json!(t);
                    }
                    a
                }
            };
            ("browser_tabs", a)
        }
        SessionCommand::Reset { step, .. } => {
            let mut a = json!({});
            if let Some(s) = step {
                a["step"] = json!(s);
            }
            ("browser_reset", a)
        }
        SessionCommand::Save { handle, .. } => ("pageon/download", json!({"handle": handle})),
        SessionCommand::Do { steps, .. } => ("browser_act", json!({"steps": steps})),
        SessionCommand::Lookahead { actions, .. } => {
            ("browser_lookahead", json!({"actions": actions}))
        }
        SessionCommand::Call {
            name,
            arguments,
            origin,
            ..
        } => {
            let mut a = json!({"name": name});
            if let Some(text) = arguments {
                match serde_json::from_str::<Value>(&text) {
                    Ok(v @ Value::Object(_)) => a["arguments"] = v,
                    _ => {
                        eprintln!(
                            "error: the arguments are not a JSON object\n  pageon call {name} '{{\"query\": \"shoes\"}}'"
                        );
                        return Err(ExitCode::from(2));
                    }
                }
            }
            if let Some(o) = origin {
                a["origin"] = json!(o);
            }
            ("browser_call_tool", a)
        }
        SessionCommand::Takeover {
            reason, timeout, ..
        } => {
            let mut a = json!({"reason": reason});
            if let Some(t) = timeout {
                a["timeout_s"] = json!(t.as_secs());
            }
            ("browser_takeover", a)
        }
        SessionCommand::Session { .. }
        | SessionCommand::Close { .. }
        | SessionCommand::Sessions
        | SessionCommand::Ui
        | SessionCommand::Skill { .. } => return Ok(None),
    };
    let mut args = args;
    if let Some(answer) = answer {
        args["dialog"] = json!(answer);
    }
    if !expect.is_empty() {
        args["expect"] = json!(expect);
    }
    Ok(Some((tool, args, image)))
}

/// Writes the download in `reply` to `to`.
fn saved(reply: Option<Value>, to: &Path, output: &mut Output) -> ExitCode {
    let fail = |output: &mut Output, code: &str, message: &str, fix: &str| {
        output.error(code, message, fix);
        eprintln!("{}", diagnostic(&format!("error: {message}\n  {fix}")));
        ExitCode::from(3)
    };
    let Some(reply) = reply else {
        return fail(
            output,
            "engine",
            "the session ended without answering",
            "open the page again",
        );
    };
    if let Some(why) = reply["error"]["message"].as_str() {
        let fix = "outcomes name downloads; select the tab that made it with: pageon tab select ID";
        return fail(output, "no_download", why, fix);
    }
    let file = &reply["result"];
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(file["data"].as_str().unwrap_or_default())
        .unwrap_or_default();
    match pageon::save_to(to, file["name"].as_str().unwrap_or_default(), &bytes) {
        Ok(path) => {
            if output.json {
                output.body = json!({"path": path, "size": bytes.len()});
            } else {
                println!(
                    "saved {} ({} B)",
                    terminal_safe(&path.to_string_lossy()),
                    bytes.len()
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            let message = format!("{}: {e}", to.display());
            fail(
                output,
                "not_saved",
                &message,
                "give a folder, or the name of a new file",
            )
        }
    }
}

/// Prints a reply: text to stdout (or stderr for errors), an image to its file.
fn print_reply(
    mut reply: Value,
    image: Option<&Path>,
    opening: bool,
    output: &mut Output,
) -> ExitCode {
    if let Some(e) = reply.get("error") {
        output.error(
            "usage",
            e["message"].as_str().unwrap_or("Invalid request"),
            "Check the command arguments",
        );
        eprintln!(
            "error: {}",
            e["message"].as_str().unwrap_or("invalid request")
        );
        return ExitCode::from(2);
    }
    let result = &mut reply["result"];
    let failed = result["isError"].as_bool().unwrap_or(false);
    let mut text = String::new();
    for c in result["content"].as_array().into_iter().flatten() {
        match c["type"].as_str() {
            Some("text") => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(c["text"].as_str().unwrap_or_default());
            }
            Some("image") => {
                let Some(path) = image else { continue };
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(c["data"].as_str().unwrap_or_default())
                    .unwrap_or_default();
                if let Err(e) = pageon_env::write_private(path, &bytes) {
                    eprintln!("error: {}: {e}", path.display());
                    return ExitCode::from(3);
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("wrote {}", path.display()));
            }
            _ => {}
        }
    }
    let mut fields = result["structuredContent"].take();
    let unmet = fields["expectations"]
        .as_array()
        .is_some_and(|c| c.iter().any(|c| c["ok"] == false));
    if output.json && (failed || unmet) {
        for key in ["receipt", "sandbox_stop"] {
            if fields[key].is_object() {
                output.body[key] = fields[key].take();
            }
        }
    }
    if output.json && !failed && !unmet {
        output.body = fields.take();
        output.body["text"] = Value::String(std::mem::take(&mut text));
    }
    if unmet {
        if output.json {
            output.body["expectations"] = fields["expectations"].take();
        }
        output.error(
            "expectation",
            "An expectation failed",
            "Inspect the evidence and destination. Do not repeat an uncertain write.",
        );
        eprintln!("{}", diagnostic(&text).trim_end());
        return ExitCode::from(8);
    }
    if failed {
        // The CLI's own shape: the error, then what to do, indented.
        let e = &fields["error"];
        if let (Some(m), Some(g)) = (e["message"].as_str(), e["guidance"].as_str()) {
            output.error(e["kind"].as_str().unwrap_or("action"), m, g);
            eprintln!("error: {}\n  {}", diagnostic(m), diagnostic(g));
        } else {
            eprintln!("{}", diagnostic(&text).trim_end());
        }
        return ExitCode::from(3);
    }
    if !output.json && !text.trim_end().is_empty() {
        println!("{}", terminal_safe(&text).trim_end());
    }
    if opening {
        let data = if output.json { &output.body } else { &fields };
        if !data["refusal"].is_null() {
            let advice = match pageon::Refusal::deserialize(&data["refusal"]) {
                Ok(r) if r.kind == pageon::RefusalKind::Challenge =>
                    "Pause for a person. With approval, run pageon takeover 'Review challenge' in this session, then verify the page".to_owned(),
                Ok(r) => r.guidance(),
                Err(_) => "Stop and inspect the refusal".to_owned(),
            };
            output.error("refusal", "The site refused access", &advice);
            if !output.json {
                eprintln!("{}", diagnostic(&advice));
            }
            return ExitCode::from(6);
        }
        if let Some(status @ 400..) = data["outcome"]["http_status"].as_u64() {
            output.error(
                "http",
                &format!("The server answered {status}"),
                "Inspect the returned error page",
            );
            return ExitCode::from(4);
        }
    }
    ExitCode::SUCCESS
}

/// Sends one request line and returns the reply, printing progress on stderr.
fn exchange(mut stream: UnixStream, msg: &Value) -> Option<Value> {
    let mut line = serde_json::to_vec(msg).ok()?;
    line.push(b'\n');
    stream.write_all(&line).ok()?;
    // Both ends stay open while the session works: it sees when this process is gone.
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return None };
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if v.get("method").is_some() {
            if let Some(m) = v.pointer("/params/message").and_then(Value::as_str) {
                eprintln!("{}", terminal_safe(m));
            }
            continue;
        }
        return Some(v);
    }
    None
}

fn connect(sock: &Path) -> Option<UnixStream> {
    UnixStream::connect(sock).ok()
}

/// Session names: letters, digits, `_` and `-`, 1 to 32 of them (never a path).
fn check_name(name: &str) -> Result<(), String> {
    if (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(())
    } else {
        Err(format!(
            "{name:?} is not a session name\n  use 1 to 32 letters, digits, _ or -, e.g. -s shop"
        ))
    }
}

/// The sessions directory, created 0700; refused when another user owns it or can open it.
fn dir() -> Result<PathBuf, String> {
    let dir = match std::env::var_os("PAGEON_SESSIONS") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d).join("pageon"),
            _ => {
                let home = std::env::var_os("HOME")
                    .ok_or("HOME is not set\n  set PAGEON_SESSIONS to a private directory")?;
                PathBuf::from(home).join(".pageon").join("sessions")
            }
        },
    };
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let meta = std::fs::symlink_metadata(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "{} is not a directory\n  set PAGEON_SESSIONS to a private directory",
            dir.display()
        ));
    }
    if meta.uid() != uid() || meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{} is open to other users (mode {:o}, owner {})\n  chmod 700 it, or set PAGEON_SESSIONS to a directory only you can open",
            dir.display(),
            meta.mode() & 0o777,
            meta.uid()
        ));
    }
    Ok(dir)
}

fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Forward only the explicit startup arguments, in declaration order. The URL,
/// session name, checks and output format belong to the client. Preserve repeated
/// values and non-UTF-8 paths, including a value identical to the requested URL.
pub fn startup_options(matches: &clap::ArgMatches) -> Vec<OsString> {
    let mut args = Vec::new();
    for arg in OpenArgs::augment_args(clap::Command::new("session")).get_arguments() {
        let id = arg.get_id().as_str();
        if matches.value_source(id) != Some(clap::parser::ValueSource::CommandLine) {
            continue;
        }
        let Some(long) = arg.get_long() else { continue };
        let flag = format!("--{long}");
        if arg.get_action().takes_values() {
            for value in matches.get_raw(id).into_iter().flatten() {
                let mut option = OsString::from(&flag);
                option.push("=");
                option.push(value);
                args.push(option);
            }
        } else {
            args.push(flag.into());
        }
    }
    args
}

/// Start a new session or check explicit options against the active one.
fn ensure(
    name: &str,
    dir: &Path,
    sock: &Path,
    options: &[OsString],
    output: &mut Output,
) -> Result<Option<(std::process::Child, std::fs::File)>, ExitCode> {
    // Lock a separate handle to the private log, never the descriptor inherited
    // by the server. Keep it until the first open commits or its child exits.
    let log = dir.join(format!("{name}.log"));
    let guard = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&log)
        .and_then(|file| {
            file.lock()?;
            Ok(file)
        })
        .map_err(|e| {
            eprintln!("error: cannot lock session {name:?}: {e}");
            ExitCode::from(3)
        })?;
    let args_file = dir.join(format!("{name}.args"));
    if let Some(stream) = connect(sock) {
        if options.is_empty() {
            return Ok(None);
        }
        let before: Vec<OsString> = std::fs::read_to_string(&args_file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if options == before {
            return Ok(None);
        }
        let reply = exchange(
            stream,
            &json!({"jsonrpc":"2.0","id":1,"method":"pageon/closeIfEmpty"}),
        );
        if !reply.is_some_and(|r| r["result"]["closed"] == true) {
            let message = format!("session {name:?} is already running with different options");
            let guidance = format!("Run pageon -s {name} close, then retry your open command");
            output.error("session_options", &message, &guidance);
            eprintln!("error: {message}\n  {guidance}");
            return Err(ExitCode::from(2));
        }
        wait_closed(sock, &args_file)?;
        eprintln!("note: empty session {name:?} restarted with the new options");
    }
    // A socket nobody answers: the session died.
    let _ = std::fs::remove_file(sock);
    let started = (|| -> std::io::Result<std::process::Child> {
        pageon_env::write_private(
            &args_file,
            serde_json::to_string(&options)
                .unwrap_or_default()
                .as_bytes(),
        )?;
        let err = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&log)?;
        let mut cmd = std::process::Command::new(std::env::current_exe()?);
        cmd.arg("session")
            .args(options)
            .env("PAGEON_SESSION", name)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(err)
            .process_group(0);
        cmd.spawn()
    })();
    let mut child = match started {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: cannot start session {name:?}: {e}");
            return Err(ExitCode::from(3));
        }
    };
    // Reading the private readiness pipe avoids probing the socket with an empty client.
    let Some(mut pipe) = child.stdout.take() else {
        return Err(ExitCode::from(3));
    };
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = [0; 6];
        let _ = send
            .send(std::io::Read::read_exact(&mut pipe, &mut line).is_ok() && &line == b"ready\n");
    });
    match recv.recv_timeout(Duration::from_secs(15)) {
        Ok(true) => {
            if let Ok(url) = std::fs::read_to_string(dir.join(format!("{name}.ui"))) {
                eprintln!("viewer: {url}");
            }
            Ok(Some((child, guard)))
        }
        result => {
            let _ = child.kill();
            let status = child.wait().ok().and_then(|s| s.code()).unwrap_or(3);
            let _ = std::fs::remove_file(args_file);
            if result.is_err() {
                eprintln!("error: session {name:?} did not answer within 15 s");
            }
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let tail: Vec<&str> = text.lines().rev().take(8).collect();
            eprintln!(
                "{}\nerror: session {name:?} did not start",
                terminal_safe(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
            );
            Err(ExitCode::from(u8::try_from(status).unwrap_or(3).max(1)))
        }
    }
}

/// Closes files inherited from whoever started the session. A session outlives them, and a
/// program that waits for the end of its own pipe would wait for the session. Files the options
/// name (`--state <(…)`) stay; those this process opened are marked close-on-exec.
#[allow(unsafe_code)]
fn close_inherited() {
    let named: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Ok(fds) = std::fs::read_dir("/dev/fd") else {
        return;
    };
    let fds: Vec<i32> = fds
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter(|&fd| fd > 2)
        .collect();
    for fd in fds {
        let is_named = named.iter().any(|a| {
            let a = a.to_string_lossy();
            a.ends_with(&format!("/fd/{fd}"))
        });
        // SAFETY: only reads the flags of a number; one that is not open answers -1.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if !is_named && flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            // SAFETY: Rust opens every file close-on-exec, so nothing here owns this one.
            unsafe { libc::close(fd) };
        }
    }
}

/// The session process: MCP on the socket until closed or idle, then state and recording.
fn session(name: &str, open: &OpenArgs) -> ExitCode {
    close_inherited();
    let dir = match dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let s = &open.session;
    let mut prepared = match s.prepare(None) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let sign_ins = match open.watch.sign_ins() {
        Ok(s) => s,
        Err(code) => return code,
    };
    let downloads = match crate::mcp::downloads_to(open.watch.downloads.as_deref()) {
        Ok(d) => d,
        Err(code) => return code,
    };
    let viewer = match open.watch.start(&mut prepared.config) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ui_file = dir.join(format!("{name}.ui"));
    if let Some(v) = &viewer
        && let Err(e) = pageon_env::write_private(&ui_file, v.url().as_bytes())
    {
        eprintln!("error: {}: {e}", ui_file.display());
        return ExitCode::from(3);
    }
    let options = pageon::mcp::McpOptions {
        surface: pageon::Surface::Cli,
        sandbox: !s.network.no_sandbox,
        max_requests: open.watch.max_requests,
        max_payload_bytes: open.watch.max_payload_bytes,
        load: prepared.options,
        budget: open.view.tokens(),
        state: prepared.state.clone(),
        state_file: s.state_file(),
        socket: Some(pageon::mcp::SocketOptions {
            ready: true,
            path: dir.join(format!("{name}.sock")),
            idle: (!open.idle.is_zero()).then_some(open.idle),
        }),
        detail: pageon_agent::Detail::parse(&open.detail).unwrap_or_default(),
        viewer,
        downloads,
        sign_ins,
        ..pageon::mcp::McpOptions::default()
    };
    eprintln!("session {name:?} started (pid {})", std::process::id());
    let r = pageon::mcp::serve_with(&prepared.config, options, std::io::empty(), std::io::sink());
    let code = match r {
        Ok(_) => {
            eprintln!("session {name:?} closed");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(3)
        }
    };
    let _ = std::fs::remove_file(&ui_file);
    // Last: `close` waits for this file to go, so state and recording are on disk by then.
    let _ = std::fs::remove_file(dir.join(format!("{name}.args")));
    code
}

/// The options file is removed after state and recording have been written.
fn wait_closed(sock: &Path, args: &Path) -> Result<(), ExitCode> {
    for _ in 0..1500 {
        if !sock.exists() && !args.exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("error: session did not finish closing within 30 seconds");
    Err(ExitCode::from(3))
}

/// Closes one session (or all), waiting until each has written its state and recording.
fn close(name: &str, all: bool, output: &mut Output) -> ExitCode {
    let dir = match dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let names = if all {
        running(&dir)
    } else {
        vec![name.to_string()]
    };
    let mut missing = false;
    for n in &names {
        let sock = dir.join(format!("{n}.sock"));
        let Some(stream) = connect(&sock) else {
            if !all {
                output.error(
                    "no_session",
                    &format!("No session {n:?}"),
                    "List running sessions with pageon sessions",
                );
                eprintln!("error: no session {n:?}");
                missing = true;
            }
            let _ = std::fs::remove_file(&sock);
            let _ = std::fs::remove_file(dir.join(format!("{n}.args")));
            continue;
        };
        let _ = exchange(
            stream,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "pageon/close"}),
        );
        if let Err(code) = wait_closed(&sock, &dir.join(format!("{n}.args"))) {
            return code;
        }
        output.line(&format!("closed {n}"));
    }
    if missing {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

/// Names of the sessions with a socket in `dir`.
fn running(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".sock")
                .map(str::to_string)
        })
        .filter(|n| check_name(n).is_ok())
        .collect();
    names.sort();
    names
}

/// Lists running sessions with their tabs; removes the sockets of dead ones.
fn sessions(output: &mut Output) -> ExitCode {
    let dir = match dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut any = false;
    for n in running(&dir) {
        let sock = dir.join(format!("{n}.sock"));
        let Some(stream) = connect(&sock) else {
            let _ = std::fs::remove_file(&sock);
            continue;
        };
        any = true;
        let reply = exchange(
            stream,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "pageon/status"}),
        );
        let tabs = reply
            .as_ref()
            .and_then(|r| r.pointer("/result/content/0/text"))
            .and_then(Value::as_str)
            .unwrap_or("(busy)");
        output.line(&n);
        for line in tabs.lines() {
            output.line(&format!("  {}", terminal_safe(line)));
        }
    }
    if !any {
        output.line("no sessions; start one with: pageon open URL");
    }
    ExitCode::SUCCESS
}

fn skill(install: Option<PathBuf>) -> ExitCode {
    let version = env!("CARGO_PKG_VERSION");
    let skill = SKILL.replace("@VERSION@", version);
    let Some(dir) = install else {
        print!("{skill}");
        return ExitCode::SUCCESS;
    };
    let dir = dir.join("pageon");
    let path = dir.join("SKILL.md");
    let previous = std::fs::read_to_string(&path).ok();
    if previous.as_deref() == Some(&skill) {
        println!("already installed {version} at {}", path.display());
        return ExitCode::SUCCESS;
    }
    match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, skill)) {
        Ok(()) => {
            if let Some(old) = previous {
                let was = old
                    .lines()
                    .take(8)
                    .find_map(|s| s.strip_prefix("version: "))
                    .unwrap_or("unversioned");
                println!(
                    "updated {} to {version} (was {})",
                    path.display(),
                    terminal_safe(was)
                );
            } else {
                println!("installed {version} at {}", path.display());
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {}: {e}", path.display());
            ExitCode::from(3)
        }
    }
}

/// Prints the session's viewer URL.
fn ui(name: &str, output: &mut Output) -> ExitCode {
    let dir = match dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match std::fs::read_to_string(dir.join(format!("{name}.ui"))) {
        Ok(url) if connect(&dir.join(format!("{name}.sock"))).is_some() => {
            output.line(&url);
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!(
                "error: session {name:?} has no viewer\n  pageon close, then pageon open URL --ui"
            );
            ExitCode::from(2)
        }
    }
}
