//! `pageon workflow`: compile a recording, export it as a test, run it.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;

use pageon::replay::Driver;

use crate::options::SessionArgs;

#[derive(Subcommand)]
// Parsed once per run: the size difference between the subcommands does not matter.
#[allow(clippy::large_enum_variant)]
pub enum WorkflowCommand {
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
        /// Save each download in this folder (made when missing).
        #[arg(long, value_name = "DIR")]
        downloads: Option<PathBuf>,
        #[command(flatten)]
        session: SessionArgs,
    },
}

pub fn run(command: WorkflowCommand) -> ExitCode {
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
            downloads,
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
            let downloads = match crate::mcp::downloads_to(downloads.as_deref()) {
                Ok(d) => d,
                Err(code) => return code,
            };
            let prepared = match s.prepare(None) {
                Ok(p) => p,
                Err(code) => return code,
            };
            let r = prepared.run(approve, |env| {
                prepared.drive(env, s.network.no_sandbox, |d| {
                    let options = prepared.options.clone();
                    let d = &mut Saving(d, downloads.as_ref());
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
                })
            });
            match r {
                Ok(code) => ExitCode::from(code),
                Err(code) => code,
            }
        }
    }
}

/// A driver that saves what the steps download.
struct Saving<'a>(&'a mut dyn Driver, Option<&'a pageon::Downloads>);

impl Driver for Saving<'_> {
    fn begin(&mut self, n: usize, step: &pageon_env::Step) -> Result<(), String> {
        self.0.begin(n, step)
    }

    fn close(&mut self, tabs: &[usize]) {
        self.0.close(tabs);
    }

    fn open(&mut self, url: &str, options: pageon::LoadOptions) -> Result<(), String> {
        self.0.open(url, options)
    }

    fn act(&mut self, action: pageon::Action) -> Result<pageon::Outcome, pageon::ActionError> {
        let mut outcome = self.0.act(action)?;
        for line in self.1.into_iter().flat_map(|d| d.keep(&mut outcome)) {
            eprintln!("{}", crate::output::terminal_safe(&line));
        }
        Ok(outcome)
    }

    fn observe(&mut self) -> Result<String, String> {
        self.0.observe()
    }

    fn view(&mut self, kind: pageon::Dump) -> Result<String, String> {
        self.0.view(kind)
    }

    fn divergence(&self) -> Option<pageon_env::Divergence> {
        self.0.divergence()
    }

    fn screenshot(&mut self) -> Result<(Vec<u8>, u32, u32), String> {
        self.0.screenshot()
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
