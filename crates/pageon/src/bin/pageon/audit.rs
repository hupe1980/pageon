//! `pageon audit`: how ready a page is for agents.

use std::process::ExitCode;

use clap::Args;
use pageon::{Env, LoadOptions};

use crate::options::{Local, Prepared, SessionArgs};
use crate::output::{Output, broken, fail};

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
#[derive(Args)]
#[command(verbatim_doc_comment)]
pub struct AuditArgs {
    #[command(flatten)]
    local: Local,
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
}

impl AuditArgs {
    /// Loads the page, with and without scripts, prints the report, exits 9 under `--fail-under`.
    pub fn run(mut self, output: &mut Output) -> ExitCode {
        let target = pageon::resolve_target(&self.target);
        if let Err(code) = self.local.grant(&target, &mut self.session.network, output) {
            return code;
        }
        let prepared = match self.session.prepare(None) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let facts = prepared.run(false, |env| {
            facts(env, &target, self.session.network.no_sandbox, &prepared)
        });
        let (page, bare) = match facts {
            Ok(f) => f,
            Err(code) => return code,
        };
        let report = pageon::audit::Report::new(&page, bare);
        if self.json {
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
        match self.fail_under {
            Some(min) if report.score < min => {
                eprintln!("audit: {} is under --fail-under {min}", report.score);
                ExitCode::from(9)
            }
            _ => ExitCode::SUCCESS,
        }
    }
}

/// The facts of the page (caged by default), and the tokens of its view without scripts.
fn facts(
    env: &dyn Env,
    target: &str,
    no_sandbox: bool,
    prepared: &Prepared,
) -> Result<(pageon::audit::PageFacts, Option<usize>), ExitCode> {
    let options = prepared.options.clone().for_target(target);
    let plain = LoadOptions {
        scripts: false,
        ..options.clone()
    };
    if !no_sandbox {
        let mut sb = prepared.sandbox(env)?;
        let page = sb
            .open(target, options)
            .map_err(|e| fail(&e))?
            .audit()
            .map_err(broken)?;
        let bare = sb
            .open(&page.url, plain)
            .ok()
            .and_then(|mut t| t.audit().ok());
        return Ok((page, bare.map(|f| f.view_tokens)));
    }
    let s = prepared.session(env);
    let page = s.open(target, options).map_err(|e| fail(&e))?.audit();
    let bare = s.open(&page.url, plain).ok().map(|mut t| t.audit());
    Ok((page, bare.map(|f| f.view_tokens)))
}
