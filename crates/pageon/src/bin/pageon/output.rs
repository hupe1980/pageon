//! What commands print: one JSON document or lines, diagnostics on stderr, exit codes.

use std::io::Write as _;
use std::process::ExitCode;

use pageon::LoadError;
use serde_json::{Value, json};

/// Keeps presentation local to the client. A command may produce several lines of
/// text, but a JSON caller always receives exactly one document after parsing.
#[derive(Default)]
pub struct Output {
    pub json: bool,
    pub body: Value,
}

impl Output {
    pub fn error(&mut self, kind: &str, message: &str, guidance: &str) {
        if self.json {
            self.body["error"] = json!({"kind": kind, "message": message, "guidance": guidance});
        }
    }

    pub fn line(&mut self, line: &str) {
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

    pub fn finish(mut self, code: ExitCode) -> ExitCode {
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

/// Page text with control characters other than newline and tab escaped (`\u001b`), so a page
/// cannot drive the terminal it is printed to (titles, cursor moves, clearing, hyperlinks).
pub fn terminal_safe(s: &str) -> std::borrow::Cow<'_, str> {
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

pub fn diagnostic(text: &str) -> String {
    terminal_safe(&pageon_env::redact_params(text)).into_owned()
}

pub fn load_guidance(e: &LoadError) -> String {
    e.guidance_for(pageon::Surface::Cli)
}

pub fn fail(e: &LoadError) -> ExitCode {
    eprintln!(
        "{}",
        diagnostic(&format!("error: {e}\n  {}", load_guidance(e)))
    );
    ExitCode::from(e.exit_code())
}

/// Prints a configuration error with its fix; the exit code (3 for files, else 2).
pub fn config_failed(e: &pageon::ConfigError) -> ExitCode {
    eprintln!("error: {e}\n  {}", e.guidance());
    ExitCode::from(if e.is_io() { 3 } else { 2 })
}

pub fn broken(e: pageon::SandboxError) -> ExitCode {
    eprintln!("error: {e}\n  {}", e.guidance());
    ExitCode::from(3)
}
