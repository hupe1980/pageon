//! `pageon plugin`: a folder to begin a plugin with, and a check of one.

use std::path::PathBuf;
use std::process::ExitCode;

macro_rules! files {
    ($name:literal: $($file:literal),+) => {
        ($name, &[$(($file, include_str!(concat!("../../../plugins/", $name, "/", $file)))),+])
    };
}

/// Each plugin that comes with pageon, by file.
const SHIPPED: [(&str, &[(&str, &str)]); 3] = [
    files!("blank": "plugin.json", "main.js"),
    files!("vault": "plugin.json", "main.js"),
    files!("adblock": "plugin.json", "list.txt"),
];
/// What an editor knows of `pageon`.
const TYPES: &str = include_str!("../../../plugins/pageon.d.ts");

#[derive(clap::Subcommand)]
pub enum PluginCommand {
    /// Make a folder with a plugin: an empty one, or a copy of one that comes with pageon.
    New {
        /// The folder to make.
        dir: PathBuf,
        /// Which one: `vault` gives logins from an export of Bitwarden, `adblock` blocks
        /// requests to ad networks.
        #[arg(long, default_value = "blank", value_parser = ["blank", "vault", "adblock"])]
        from: String,
    },
    /// Load a plugin, and say what it does or what is wrong with it.
    Check {
        /// The folder of the plugin.
        dir: PathBuf,
    },
}

pub fn run(command: PluginCommand) -> ExitCode {
    let done = match command {
        PluginCommand::New { dir, from } => new(&dir, &from),
        PluginCommand::Check { dir } => pageon::check_plugin(&dir),
    };
    match done {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("error: {why}");
            ExitCode::FAILURE
        }
    }
}

fn new(dir: &std::path::Path, from: &str) -> Result<String, String> {
    let files = SHIPPED.iter().find(|(n, _)| *n == from);
    let files = files.map(|(_, files)| *files).unwrap_or_default();
    std::fs::create_dir(dir)
        .and_then(|()| {
            let scripted = files.iter().any(|(file, _)| file.ends_with(".js"));
            let types = scripted.then_some(&("pageon.d.ts", TYPES));
            let mut files = files.iter().chain(types);
            files.try_for_each(|(file, text)| std::fs::write(dir.join(file), text))
        })
        .map_err(|e| {
            format!(
                "{}: {e}\n  name a folder that does not exist yet",
                dir.display()
            )
        })?;
    let mut said = format!("made {0}\n  use it: pageon mcp --plugin {0}", dir.display());
    if from == "vault" {
        said.push_str(
            "\n  save a password-protected export of Bitwarden there as vault.json, and set VAULT_PASSWORD to its password",
        );
    }
    Ok(said)
}
