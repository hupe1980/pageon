//! The `pageon` command line.

/// As the standard one, but a reader that has gone (`| head -1`) is no error.
macro_rules! println {
    ($($part:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($part)*);
    }};
}

mod audit;
mod bench;
mod cdp;
mod crawl;
mod duration;
mod fetch;
mod identity;
mod mcp;
mod options;
mod output;
mod page;
mod plugin;
mod remember;
mod replay;
mod session;
mod workflow;

// mimalloc: 13 % faster parse, layout, capture and view than the macOS system allocator on
// a 1,000-item page (alternating runs), and the content process is this binary too.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

use output::Output;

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
    #[command(flatten)]
    Session(session::SessionCommand),
    Fetch(fetch::FetchArgs),
    Crawl(crawl::CrawlArgs),
    Audit(audit::AuditArgs),
    Bench(bench::BenchArgs),
    Replay(replay::ReplayArgs),
    Mcp(mcp::McpArgs),
    Cdp(cdp::CdpArgs),
    /// Create and publish a signed agent identity (Web Bot Auth).
    ///
    /// Examples:
    ///   pageon identity new --agent https://bot.example
    ///   pageon identity directory > http-message-signatures-directory
    ///   pageon identity check
    ///   pageon fetch https://example.com --identity pageon-identity.json
    ///
    /// With --identity (or PAGEON_IDENTITY), every request pageon sends carries a Web Bot Auth
    /// signature (RFC 9421, Ed25519) that sites and CDNs can verify against your directory.
    #[command(verbatim_doc_comment)]
    Identity {
        #[command(subcommand)]
        command: identity::IdentityCommand,
    },
    /// Delete what `--remember NAME` kept; without a name, list what is kept.
    Forget {
        /// The name.
        #[arg(value_parser = remember::name)]
        name: Option<String>,
    },
    /// Begin a plugin, or check one: a folder of your own that takes part in what pageon does.
    ///
    /// Examples:
    ///   pageon plugin new mine
    ///   pageon plugin new vault --from vault
    ///   pageon plugin check mine
    #[command(verbatim_doc_comment)]
    Plugin {
        #[command(subcommand)]
        command: plugin::PluginCommand,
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
        command: workflow::WorkflowCommand,
    },
    /// The caged content process (started by pageon itself).
    #[command(hide = true)]
    Content {
        /// Run the cage self-test.
        #[arg(long)]
        probe: bool,
    },
}

fn session_command(name: &str) -> bool {
    session::SessionCommand::has_subcommand(name) && !matches!(name, "skill" | "session")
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
            "identity" | "forget" | "skill" => 4,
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
        if cmd.get_name() == "replay" {
            // Both come from the recording, and are refused.
            for option in ["viewport", "dialogs"] {
                cmd = cmd.mut_arg(option, |a| a.hide(true));
            }
        }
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

/// Pages see UTC, in-process as in the content process: one zone on every machine, so replays
/// agree, and no hint of where the operator is.
#[allow(unsafe_code)]
fn pages_in_utc() {
    // SAFETY: called first in `main`, before any thread exists; nothing reads the environment
    // concurrently.
    unsafe { std::env::set_var("TZ", "UTC") };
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
        .unwrap_or_else(|e| match address(&e) {
            Some(url) => {
                eprintln!(
                    "error: {url:?} is an address, not a command\n\n  pageon fetch {url}   prints the page\n  pageon open {url}    opens it in a session to act on"
                );
                std::process::exit(2)
            }
            None => e.exit(),
        });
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
        .map(session::startup_options)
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

/// The address that stands where a command belongs (`pageon https://example.com`).
fn address(e: &clap::Error) -> Option<&str> {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    match e.get(ContextKind::InvalidSubcommand) {
        Some(ContextValue::String(s))
            if e.kind() == ErrorKind::InvalidSubcommand && s.contains(['.', '/', ':']) =>
        {
            Some(s)
        }
        _ => None,
    }
}

fn run(cli: Cli, output: &mut Output, startup: Vec<std::ffi::OsString>) -> ExitCode {
    match cli.command {
        Command::Session(c) => session::run(&cli.session_name, c, output, startup),
        Command::Fetch(a) => a.run(output),
        Command::Crawl(a) => a.run(output),
        Command::Audit(a) => a.run(output),
        Command::Bench(a) => a.run(output),
        Command::Replay(a) => a.run(),
        Command::Mcp(a) => a.run(output),
        Command::Cdp(a) => a.run(output),
        Command::Identity { command } => identity::run(command),
        Command::Forget { name } => remember::forget(name.as_deref()),
        Command::Plugin { command } => plugin::run(command),
        Command::Workflow { command } => workflow::run(command),
        Command::Content { probe } => content(probe),
    }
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

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn replay_lists_no_option_it_refuses() {
        let mut command = command_line();
        let help = command
            .find_subcommand_mut("replay")
            .map(|c| c.render_long_help().to_string())
            .unwrap_or_default();
        assert!(help.contains("--trace"), "{help}");
        for option in ["--viewport", "--dialogs"] {
            assert!(!help.contains(option), "{help}");
        }
    }

    #[test]
    fn an_address_in_place_of_a_command_is_seen() {
        let e = |arg: &str| match command_line().try_get_matches_from(["pageon", arg]) {
            Ok(_) => panic!("{arg} is no command"),
            Err(e) => e,
        };
        for url in ["https://example.com", "example.com", "./page.html"] {
            assert_eq!(address(&e(url)), Some(url));
        }
        assert_eq!(address(&e("fetsh")), None);
    }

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
