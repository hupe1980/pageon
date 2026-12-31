//! `pageon replay`: a recorded session, run again and compared.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;
use pageon::{Dump, Env, Recording, Replay};

use crate::fetch::{DumpArg, dump_kind};
use crate::options::{SessionArgs, ask};
use crate::output::{config_failed, terminal_safe};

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
#[derive(Args)]
#[command(verbatim_doc_comment)]
pub struct ReplayArgs {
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
}

impl ReplayArgs {
    pub fn run(self) -> ExitCode {
        if self.report {
            costs(&self.file)
        } else {
            replay(
                &self.file,
                self.to,
                self.live,
                self.approve,
                self.dump,
                self.trace.as_deref(),
                &self.session,
            )
        }
    }
}

/// The step costs of a recording, a total and p50/p95/p99 per step.
fn costs(file: &std::path::Path) -> ExitCode {
    let log = match pageon_env::Log::load(file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot read the recording {}: {e}", file.display());
            return ExitCode::from(2);
        }
    };
    let mut out = String::from("step  tokens  wall ms  page ms  action\n");
    let (mut tokens, mut wall, mut page) = (Vec::new(), Vec::new(), Vec::new());
    let tabs = pageon::replay::tabs_of(&log.steps);
    let several = tabs.iter().any(|t| *t != tabs[0]);
    for (i, st) in log.steps.iter().enumerate() {
        let mut action = pageon_agent::quote::clip(&st.action, 70);
        if several {
            action.push_str(&format!("  (tab of step {})", tabs[i]));
        }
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
    for (given, option) in [
        (s.viewport.is_some(), "--viewport"),
        (s.dialogs.is_some(), "--dialogs"),
    ] {
        if given {
            eprintln!("error: a replay takes {option} from the recording\n  drop {option}");
            return ExitCode::from(2);
        }
    }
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
    let prepared = match s.prepare(None) {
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
        let operator = prepared.options.clone();
        let run_as = |d: &mut dyn pageon::replay::Driver| {
            if live {
                run(&mut pageon::replay::Operator::new(d, operator))
            } else {
                run(d)
            }
        };
        prepared.drive(env, s.network.no_sandbox, run_as)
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
