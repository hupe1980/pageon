//! `pageon fetch`: one page, acted on and printed.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, ValueEnum};
use pageon::takeover::Ended;
use pageon::{Action, Dump, Env};
use serde_json::{Value, json};

use crate::options::{Local, Prepared, SessionArgs, ViewBudget, read_schema};
use crate::output::{Output, broken, diagnostic, fail, load_guidance, terminal_safe};
use crate::page::{Checked, InProcess, Page, within};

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
#[derive(Args)]
#[command(verbatim_doc_comment)]
pub struct FetchArgs {
    #[command(flatten)]
    local: Local,
    /// URL (http, https, file) or path to a local file.
    target: String,
    /// What to print [default: text, or nothing with --screenshot].
    #[arg(long, value_enum)]
    dump: Option<DumpArg>,
    /// Print records extracted with a schema (JSON or @FILE) instead of a dump.
    #[arg(long, value_name = "SCHEMA", conflicts_with = "dump")]
    extract: Option<String>,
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
    /// With `--dump markdown`: the whole page, scrolled through to its end and then read in
    /// a window 16384 px high, so content that loads or shows only in view is there, with
    /// navigation, header, footer and asides, not only the main content.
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
    view: ViewBudget,
    /// Save each file an --act downloads in this folder (made when missing).
    #[arg(long, value_name = "DIR", requires = "acts")]
    downloads: Option<PathBuf>,
    #[command(flatten)]
    session: SessionArgs,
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
    #[arg(long = "ref", value_name = "REF", requires = "screenshot", conflicts_with_all = ["full_page", "region"])]
    element: Option<String>,
    /// Only this box, in viewport pixels; it may reach below the viewport.
    #[arg(long, value_name = "X0,Y0,X1,Y1", requires = "screenshot", conflicts_with = "full_page", value_parser = region)]
    region: Option<pageon::Rect>,
    /// Device pixels per CSS pixel, 0.25 to 2.
    #[arg(long, default_value_t = 1.0, requires = "screenshot")]
    scale: f32,
    /// Paint over third-party frames and text a person cannot read (for vision models reading
    /// untrusted pages); the notes say what was masked.
    #[arg(long, requires = "screenshot")]
    mask: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum DumpArg {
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
    /// What the page says about itself: metadata, feeds and structured data, as JSON.
    Data,
}

pub fn dump_kind(d: DumpArg) -> Dump {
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

/// What is done with the page, parsed from the arguments.
struct Task {
    extract: Option<Value>,
    actions: Vec<Action>,
    expect: Vec<(pageon::verify::Expect, String)>,
    /// What to print; `None`: only the screenshot.
    dump: Option<Dump>,
    /// The screenshot's file and format.
    image: Option<(PathBuf, pageon::Format)>,
}

/// What a fetch prints: the dump, the page's HTTP status and the site's refusal.
type Printed = (String, u16, Option<pageon::Refusal>);

impl FetchArgs {
    pub fn run(mut self, output: &mut Output) -> ExitCode {
        match self.printed(output) {
            Ok((text, status, refusal)) => print(&text, status, refusal, output),
            Err(code) => code,
        }
    }

    fn printed(&mut self, output: &mut Output) -> Result<Printed, ExitCode> {
        self.target = pageon::resolve_target(&self.target);
        self.local
            .grant(&self.target, &mut self.session.network, output)?;
        let task = self.task(output)?;
        let mut prepared = self.session.prepare(Some(output))?;
        prepared.options.prefer_markdown = self.prefer_markdown;
        prepared.options.service_workers = pageon::ServiceWorkers::Off;
        prepared.run(self.approve, |env| self.load(env, &prepared, task, output))
    }

    /// Checks what was asked before anything loads.
    fn task(&self, output: &mut Output) -> Result<Task, ExitCode> {
        let mut usage = |kind: &str, e: &str, guidance: &str| {
            output.error(kind, e, guidance);
            eprintln!("error: {}", diagnostic(e));
            ExitCode::from(2)
        };
        let checks = pageon::verify::parse_all(&self.expect)
            .map_err(|e| usage("usage", &e, "Check --expect syntax"))?;
        let extract = self
            .extract
            .as_deref()
            .map(read_schema)
            .transpose()
            .map_err(|e| usage("schema", &e, "Fix the schema"))?;
        let actions = self
            .acts
            .iter()
            .map(|a| a.parse::<Action>())
            .collect::<Result<_, _>>()
            .map_err(|e| usage("usage", &e, "Check --act syntax"))?;
        let image = self.image()?;
        Ok(Task {
            extract,
            actions,
            expect: checks.into_iter().zip(self.expect.clone()).collect(),
            dump: self.dump(image.is_some())?,
            image,
        })
    }

    fn image(&self) -> Result<Option<(PathBuf, pageon::Format)>, ExitCode> {
        let Some(path) = &self.paint.screenshot else {
            return Ok(None);
        };
        let Some(format) = pageon::Format::from_path(&path.to_string_lossy()) else {
            eprintln!(
                "error: cannot tell the image format of {}\n  name the file .png, .jpg or .jpeg",
                path.display()
            );
            return Err(ExitCode::from(2));
        };
        Ok(Some((path.clone(), format)))
    }

    /// What to print: text unless told otherwise, nothing beside a screenshot.
    fn dump(&self, painted: bool) -> Result<Option<Dump>, ExitCode> {
        // No tab outlives a fetch, so its Markdown links carry destinations, not refs.
        let kind = match dump_kind(self.dump.unwrap_or(DumpArg::Text)) {
            Dump::Markdown(_) => Dump::Markdown(pageon::MarkdownOptions {
                links: pageon::MarkdownLinks::Inline,
                whole_page: self.whole_page,
                hidden: self.hidden,
                from: self.from.unwrap_or(0),
            }),
            _ if self.whole_page || self.hidden => {
                let flag = if self.whole_page {
                    "--whole-page"
                } else {
                    "--hidden"
                };
                eprintln!("error: {flag} applies to --dump markdown");
                return Err(ExitCode::from(2));
            }
            Dump::Text => self.from.map_or(Dump::Text, Dump::TextPart),
            _ if self.from.is_some() => {
                eprintln!("error: --from applies to --dump markdown and text");
                return Err(ExitCode::from(2));
            }
            other => other,
        };
        Ok((self.dump.is_some() || !painted).then_some(kind))
    }

    /// Loads the page (caged by default) and does the task on it.
    fn load(
        &self,
        env: &dyn Env,
        prepared: &Prepared,
        task: Task,
        output: &mut Output,
    ) -> Result<Printed, ExitCode> {
        let options = prepared.options.clone().for_target(&self.target);
        // `--timeout` bounds the page, not each request: requests still open then fail and
        // the page answers with what loaded, a few seconds later at most.
        let timeout = self.session.network.timeout;
        #[allow(clippy::disallowed_methods)] // a wall-clock budget for the operator
        let end = std::time::Instant::now() + timeout;
        let failed = |e: &pageon::LoadError, output: &mut Output| {
            output.error("navigation", &e.to_string(), &load_guidance(e));
            fail(e)
        };
        if self.session.network.no_sandbox {
            let session = prepared.session(env);
            let mut tab = within(timeout, || session.open(&self.target, options))
                .map_err(|e| failed(&e, output))?;
            let mut page = InProcess::new(&mut tab, timeout, self.view.tokens());
            let printed = self.on(
                &mut page,
                task,
                &prepared.config,
                end,
                env.recorded_steps(),
                output,
            );
            tab.leave();
            // Also when a step failed: the ones before it may have signed in.
            self.session.save_state(|| Ok(session.storage_state()))?;
            return printed;
        }
        let mut sb = prepared.sandbox(env)?;
        sb.set_work_budget(timeout);
        sb.set_command_timeout((timeout + Duration::from_secs(10)).max(Duration::from_secs(60)));
        if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
            eprintln!("{}", sb.receipt());
        }
        let mut tab = sb
            .open(&self.target, options)
            .map_err(|e| failed(&e, output))?;
        noted(tab.opened());
        let printed = self.on(
            &mut tab,
            task,
            &prepared.config,
            end,
            env.recorded_steps(),
            output,
        );
        tab.leave();
        self.session
            .save_state(|| sb.storage_state().map_err(broken))?;
        printed
    }

    /// Hands a page that answers with a challenge to a person, when one is at hand: a handler
    /// of a plugin, or who reads this terminal. How long that took.
    #[allow(clippy::disallowed_methods)] // a person works in wall-clock time
    fn help(&self, page: &mut dyn Page, config: &pageon::Config) -> Result<Duration, ExitCode> {
        let start = std::time::Instant::now();
        let asks = |r: &pageon::Refusal| r.kind == pageon::RefusalKind::Challenge;
        let handler = config.takes_handoffs();
        let terminal = std::io::IsTerminal::is_terminal(&std::io::stderr());
        if self.session.replay.is_some()
            || !(handler || terminal)
            || !page.status()?.2.as_ref().is_some_and(asks)
        {
            return Ok(Duration::ZERO);
        }
        let at = page.url().unwrap_or_default();
        let mut ready = |link: &str| {
            eprintln!(
                "{} asks for a person.\n  Open {link}\n  Help on the page there, then press Done. This command waits {} min.",
                diagnostic(&at),
                HELP.as_secs() / 60
            );
        };
        let reason = "the site asks for a person";
        match config.hand_over(page.for_person(), reason, &at, HELP, &mut ready) {
            Ok(h) => match (h.challenge, h.ended) {
                (Some(left), _) => eprintln!("{}", diagnostic(&left.to_string())),
                (None, Ended::Refused { why }) => {
                    eprintln!("nobody helps: {}", diagnostic(&why));
                }
                (None, Ended::TimedOut) => eprintln!("nobody helped in time"),
                (None, _) => {}
            },
            Err(e) => eprintln!("warning: {}", diagnostic(&e)),
        }
        Ok(start.elapsed())
    }

    /// Runs the actions (outcome lines to stderr), checks the expectations and returns what
    /// to print. `steps`: those of the recording served, if it is one.
    fn on(
        &self,
        page: &mut dyn Page,
        task: Task,
        config: &pageon::Config,
        mut end: std::time::Instant,
        steps: Option<&[pageon_env::Step]>,
        output: &mut Output,
    ) -> Result<Printed, ExitCode> {
        end += self.help(page, config)?;
        let acts = !task.actions.is_empty();
        if acts {
            page.observe()?;
        }
        let mut last = None;
        let taken = 1 + task.actions.len();
        let resized = task.actions.iter().rev().find_map(|a| match a {
            Action::Resize(v) => Some(*v),
            _ => None,
        });
        let window = resized.or(self.session.viewport).unwrap_or_default();
        let downloads = crate::mcp::downloads_to(self.downloads.as_deref())?;
        for a in task.actions {
            last = Some(acted(page.act(a), downloads.as_ref(), output)?);
            end += self.help(page, config)?;
        }
        expected(output, &task.expect, last, &mut Checked(page))?;
        if self.whole_page {
            let recorded = steps.map(|s| {
                let scrolls = |s: &&pageon_env::Step| s.action.starts_with("scroll down");
                s.iter().skip(taken).filter(scrolls).count()
            });
            scan(page, end, window, recorded);
        }
        let (line, status, refusal) = page.status()?;
        eprintln!("{}", diagnostic(&line));
        let mut text = match (task.extract, task.dump) {
            (Some(schema), _) => page.read(pageon::Read::Extract { schema }).map_err(|e| {
                eprintln!("error: {e}");
                ExitCode::from(3)
            })?,
            (None, None) => String::new(),
            // What changed is shown with the page, as an agent sees it after acting.
            (None, Some(Dump::Ax)) if acts => page.observe()?,
            (None, Some(dump)) => {
                pageon::worded(page.view(dump, self.view.tokens())?, pageon::Surface::Cli)
            }
        };
        if let Some((path, format)) = task.image {
            if self.whole_page {
                acted(page.act(Action::Resize(window)), None, output)?;
            }
            let img = match &self.paint.element {
                Some(r) => page.crop(r, &screenshot_options(&self.paint, format)),
                None => page.screenshot(&screenshot_options(&self.paint, format)),
            };
            text.push_str(&painted(img, &path)?);
        }
        Ok((text, status, refusal))
    }
}

/// Prints the page, or what the site answered instead, and tells which by the exit code.
fn print(
    text: &str,
    status: u16,
    refusal: Option<pageon::Refusal>,
    output: &mut Output,
) -> ExitCode {
    let text = diagnostic(text);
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

fn fetch_guidance(r: &pageon::Refusal) -> String {
    if r.kind == pageon::RefusalKind::Challenge {
        "A person can help: run it in a terminal, or with a --plugin that takes handoffs. In a \
         session, `pageon open` and then `pageon takeover`"
            .into()
    } else {
        r.guidance()
    }
}

/// How long a person has for a page.
const HELP: Duration = Duration::from_secs(600);

/// Most pages `--whole-page` scrolls through to load lazy content.
const SCAN_PAGES: usize = 50;

/// Scrolls a page down, a page at a time as a reader does, until its end, `SCAN_PAGES` or
/// the deadline: content that loads when it comes into view (lazy sections, tables, images)
/// is then in the document. Then back to the top, the last two pages in steps as a reader does: a
/// header that leaves on the way down is there again (a jump does not bring it back), and a long
/// virtual list begins with its first entry. Last, the window
/// grows to the largest height, so what a page takes away again out of view (virtual lists,
/// sections hidden off screen) is there at once.
///
/// A replay goes as far as the recording did (`recorded` scrolls): it is faster, and further
/// down the page asks for what was not recorded.
fn scan(
    page: &mut dyn Page,
    end: std::time::Instant,
    window: pageon::Viewport,
    recorded: Option<usize>,
) {
    let scroll = |by| Action::Scroll {
        target: None,
        by,
        point: None,
    };
    #[allow(clippy::disallowed_methods)] // a wall-clock budget for the operator
    let late = || std::time::Instant::now() >= end;
    let mut at = 0.0;
    for _ in 0..recorded.filter(|&n| n > 0).unwrap_or(SCAN_PAGES) {
        if late() {
            break;
        }
        let down = page.act(scroll(pageon::ScrollBy::Page(pageon::Direction::Down)));
        // `scrolled to 0,630`
        let to = down.iter().flat_map(|o| &o.scrolled).find_map(|s| {
            let y = s.strip_prefix("scrolled to ")?.split(',').nth(1)?;
            y.parse::<f64>().ok()
        });
        let Some(to) = to else { break };
        at = to;
    }
    // A page that refuses it (gone, out of time) is read as it is.
    let height = f64::from(window.height);
    for by in std::iter::once(at - 2.0 * height).chain([height / 2.0; 4]) {
        if by > 0.0 && at > 0.0 {
            let _ = page.act(scroll(pageon::ScrollBy::Pixels(0.0, -by)));
            at -= by;
        }
    }
    if !late() {
        let _ = page.act(Action::Resize(pageon::Viewport {
            height: pageon::Viewport::MAX_SIDE,
            ..window
        }));
    }
}

/// What plugins say about the document that was opened.
fn noted(o: &pageon::Outcome) {
    for note in &o.notes {
        eprintln!("{}", diagnostic(note));
    }
}

fn acted(
    r: Result<pageon::Outcome, pageon::ActionError>,
    downloads: Option<&pageon::Downloads>,
    output: &mut Output,
) -> Result<pageon::Outcome, ExitCode> {
    match r {
        Ok(mut o) => {
            eprintln!("{}", diagnostic(&o.to_string()));
            for line in downloads.into_iter().flat_map(|d| d.keep(&mut o)) {
                eprintln!("{}", terminal_safe(&line));
            }
            noted(&o);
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

/// `X0,Y0,X1,Y1` in viewport pixels.
pub fn region(s: &str) -> Result<pageon::Rect, String> {
    let r: Vec<f32> = s.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    match r[..] {
        [x0, y0, x1, y1] if x1 > x0 && y1 > y0 && r.iter().all(|n| n.is_finite()) => {
            Ok(pageon::Rect {
                x: x0.floor(),
                y: y0.floor(),
                width: x1.ceil() - x0.floor(),
                height: y1.ceil() - y0.floor(),
            })
        }
        _ => Err("pass the corners as X0,Y0,X1,Y1, e.g. 0,120,640,480".into()),
    }
}

fn screenshot_options(p: &PaintArgs, format: pageon::Format) -> pageon::ScreenshotOptions {
    pageon::ScreenshotOptions {
        area: match p.region {
            Some(r) => pageon::Area::ViewportClip(r),
            None if p.full_page => pageon::Area::FullPage,
            None => pageon::Area::Viewport,
        },
        scale: p.scale,
        format,
        marks: p.marks,
        mask: p.mask,
        ..pageon::ScreenshotOptions::default()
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
    pageon_env::write_private(path, &img.bytes).map_err(|e| {
        eprintln!(
            "error: cannot write {}: {e}\n  check the directory exists and is writable",
            path.display()
        );
        ExitCode::from(2)
    })?;
    eprintln!("wrote {} ({})", path.display(), img.summary());
    if let Some(p) = img.place() {
        eprintln!("  {p}");
    }
    for n in &img.notes {
        eprintln!("  {n}");
    }
    Ok(match (img.legend, img.provenance) {
        (Some(l), _) => l,
        (None, Some(p)) => p.to_string(),
        (None, None) => String::new(),
    })
}
