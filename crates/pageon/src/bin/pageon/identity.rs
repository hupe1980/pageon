//! `pageon identity`: keys for signed requests (Web Bot Auth).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use pageon::Identity;

#[derive(Subcommand)]
pub enum IdentityCommand {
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
    /// Check that sites can verify this identity: the hosted directory, its key and a signature.
    Check {
        /// The key file.
        #[arg(
            long,
            value_name = "FILE",
            env = "PAGEON_IDENTITY",
            default_value = "pageon-identity.json"
        )]
        identity: PathBuf,
    },
}

/// Seconds since the epoch.
#[allow(clippy::disallowed_methods)] // the validity of signatures is real time
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn run(command: IdentityCommand) -> ExitCode {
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
                "  3. check it: pageon identity check --identity {}",
                out.display()
            );
            println!(
                "  4. register {base} with the verifiers you need (Cloudflare: Bot Submission Form)"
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
            let now = now();
            let (body, headers) = id.directory(&id.authority(), now, now + days * 86_400);
            println!("{body}");
            for (k, v) in headers {
                eprintln!("{k}: {v}");
            }
            ExitCode::SUCCESS
        }
        IdentityCommand::Check { identity } => {
            let id = match Identity::load(&identity) {
                Ok(id) => id,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            };
            let all = id.check(&pageon::Live::new(pageon::Limits::default()), now());
            for c in &all {
                println!("{} {}", if c.ok { "ok    " } else { "failed" }, c.found);
                if !c.fix.is_empty() {
                    println!("       {}", c.fix);
                }
            }
            if all.iter().all(|c| c.ok) {
                println!(
                    "Sites can verify requests of {}. Whether they let it in is up to them.",
                    id.agent()
                );
                return ExitCode::SUCCESS;
            }
            ExitCode::FAILURE
        }
    }
}
