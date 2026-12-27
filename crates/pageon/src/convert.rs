//! Converters: how an operator lets agents read files that pageon does not, such as sound,
//! film or scans (`--convert 'audio/*=transcribe'`). A converter is a program on this side of
//! the sandbox. It gets the file on its standard input and prints Markdown. It runs for a
//! document that is opened, never for what a page loads, and a recording keeps what it printed.

use std::io::{Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::Duration;

use pageon_env::{Env, NetError, Request, Response};

/// The longest a converter may take.
pub const CONVERT_TIMEOUT: Duration = Duration::from_secs(300);
/// The most a converter may print.
const MAX_OUTPUT: u64 = 4 << 20;
/// Marks a converted answer; one from the network is taken off.
pub(crate) const CONVERTED: &str = "x-pageon-converted";

/// A program for files of one type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converter {
    /// `audio/mpeg`, or `audio/*` for all of a kind.
    media_type: String,
    command: String,
}

impl Converter {
    /// A converter as the CLI writes it: `TYPE=COMMAND`, run with `sh -c`. `None` when the type
    /// is none.
    pub fn parse(spec: &str) -> Option<Self> {
        let (media_type, command) = spec.split_once('=')?;
        let media_type = media_type.trim().to_ascii_lowercase();
        let (kind, sub) = media_type.split_once('/')?;
        let word = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-+.".contains(&b))
        };
        let valid = word(kind) && (sub == "*" || word(sub)) && !command.trim().is_empty();
        valid.then(|| Self {
            media_type,
            command: command.trim().to_owned(),
        })
    }

    fn takes(&self, essence: &str) -> bool {
        match self.media_type.strip_suffix('*') {
            Some(kind) => essence.starts_with(kind),
            None => essence == self.media_type,
        }
    }

    /// What the program prints for `body`.
    #[allow(clippy::disallowed_methods)] // A program runs in wall time.
    fn run(&self, essence: &str, body: &[u8]) -> Result<Vec<u8>, String> {
        // Nothing of the page is in the command. The type is a checked word.
        let mut child = Command::new("sh")
            .process_group(0)
            .arg("-c")
            .arg(&self.command)
            .env("CONTENT_TYPE", essence)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("could not start: {e}"))?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            crate::guard::stop(&mut child);
            return Err("no stdin or stdout".into());
        };
        let limit = pageon_env::command_remaining()
            .map_or(CONVERT_TIMEOUT, |left| left.min(CONVERT_TIMEOUT));
        let start = std::time::Instant::now();
        let (done, output) = sync_channel(1);
        let body = body.to_vec();
        // A program may print before it has read all, or stop reading.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&body);
        });
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let read = stdout.take(MAX_OUTPUT + 1).read_to_end(&mut out);
            let _ = done.send(read.map(|_| out));
        });
        let answer = loop {
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                break Err(format!("no answer within {} s", limit.as_secs()));
            }
            if let Some(reason) = pageon_env::PayloadBudget::current_stop_reason() {
                break Err(reason.into());
            }
            match output.recv_timeout(crate::policy::decision_wait(left)) {
                Ok(Ok(out)) if out.len() as u64 > MAX_OUTPUT => {
                    break Err(format!("more than {} MiB of output", MAX_OUTPUT >> 20));
                }
                Ok(out) => break out.map_err(|e| e.to_string()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Err("no output".into()),
            }
        };
        let out = match answer {
            Ok(out) => out,
            Err(why) => {
                crate::guard::stop(&mut child);
                return Err(why);
            }
        };
        // Its output is closed: it ends now, or is ended.
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(out),
                Ok(Some(status)) => return Err(status.to_string()),
                Ok(None) if start.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    crate::guard::stop(&mut child);
                    return Err("it did not end".into());
                }
            }
        }
    }
}

/// An environment with converters around another.
///
/// ```no_run
/// use pageon::{Converter, Converters, Live};
///
/// let transcribe = Converter::parse("audio/*=transcribe --markdown");
/// let env = Converters::new(Live::default(), transcribe);
/// ```
#[derive(Debug)]
pub struct Converters<E: Env> {
    inner: E,
    converters: Vec<Converter>,
}

impl<E: Env> Converters<E> {
    /// The first converter that takes a type is used.
    pub fn new(inner: E, converters: impl IntoIterator<Item = Converter>) -> Self {
        Self {
            inner,
            converters: converters.into_iter().collect(),
        }
    }

    fn converted(&self, req: &Request, mut r: Response) -> Result<Response, NetError> {
        r.headers.retain(|(k, _)| k != CONVERTED);
        if self.converters.is_empty()
            || req.source.destination != "document"
            || r.status != 200
            || r.body.is_empty()
        {
            return Ok(r);
        }
        let essence = r.header("content-type").unwrap_or_default();
        let essence = essence.split(';').next().unwrap_or_default().trim();
        let mut essence = essence.to_ascii_lowercase();
        if matches!(
            essence.as_str(),
            "" | "application/octet-stream" | "binary/octet-stream"
        ) {
            let path = req.url.split(['?', '#']).next().unwrap_or_default();
            essence = pageon_env::media_type(path).to_owned();
        }
        let Some(converter) = self.converters.iter().find(|c| c.takes(&essence)) else {
            return Ok(r);
        };
        let body = converter
            .run(&essence, &r.body)
            .map_err(|why| NetError::Converter(format!("for {essence}: {why}")))?;
        // Its headers describe the file, not this text.
        let kept = |k: &str| matches!(k, "set-cookie" | "date" | "last-modified");
        r.headers.retain(|(k, _)| kept(k));
        let text = "text/markdown; charset=utf-8".to_owned();
        r.headers.push(("content-type".into(), text));
        r.headers.push((CONVERTED.into(), essence));
        r.body = body;
        Ok(r)
    }
}

impl<E: Env> Env for Converters<E> {
    fn wraps(&self) -> Option<&dyn Env> {
        Some(&self.inner)
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        self.converted(req, self.inner.fetch(req)?)
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        let answers = self.inner.fetch_all(reqs);
        let pairs = reqs.iter().zip(answers);
        pairs.map(|(q, r)| self.converted(q, r?)).collect()
    }

    fn begin(&self, req: &Request, now_ms: u64) -> Option<pageon_env::Begun> {
        // A document that may be converted is fetched, so that its answer passes here.
        if !self.converters.is_empty() && req.source.destination == "document" {
            return None;
        }
        self.inner.begin(req, now_ms)
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> pageon_env::Arrivals {
        self.inner.arrivals(now_ms, wait_ms)
    }

    fn stream(&self, call: &pageon_env::StreamCall) -> Result<pageon_env::StreamReply, NetError> {
        self.inner.stream(call)
    }

    fn preconnect(&self, req: &Request) {
        self.inner.preconnect(req);
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.inner.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.inner.random_u64()
    }

    fn preview(&self) -> Option<pageon_env::Replay> {
        self.inner.preview()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(command: &str, body: &[u8]) -> Result<Vec<u8>, String> {
        let spec = format!("audio/*={command}");
        let c = Converter::parse(&spec).unwrap_or_else(|| panic!("{spec}"));
        c.run("audio/mpeg", body)
    }

    #[test]
    fn a_spec_names_a_type_and_a_command() {
        for bad in [
            "",
            "audio",
            "audio/=x",
            "*/*=x",
            "a b/c=x",
            "audio/*=",
            "audio/*= ",
        ] {
            assert_eq!(Converter::parse(bad), None, "{bad}");
        }
        let c = Converter::parse("Audio/*=a --b=c").unwrap_or_else(|| panic!("a converter"));
        assert_eq!(c.command, "a --b=c");
        assert!(c.takes("audio/mpeg") && !c.takes("video/mp4") && !c.takes("audiox/y"));
    }

    /// SR-004: a converter that fails or floods is an error, not a page.
    #[test]
    #[allow(clippy::disallowed_methods)] // A deadline is wall time.
    fn a_program_is_bounded() {
        assert_eq!(run("tr a-z A-Z", b"hello").as_deref(), Ok(&b"HELLO"[..]));
        assert_eq!(
            run("echo $CONTENT_TYPE", b"x").as_deref(),
            Ok(&b"audio/mpeg\n"[..])
        );
        assert!(run("exit 3", b"x").is_err_and(|e| e.contains('3')));
        assert!(run("yes", b"x").is_err_and(|e| e.contains("4 MiB")));
        // It need not read its input.
        assert_eq!(
            run("echo hi", &vec![0; 1 << 20]).as_deref(),
            Ok(&b"hi\n"[..])
        );
        let soon = std::time::Instant::now() + Duration::from_millis(200);
        let slow = pageon_env::with_deadline(soon, || run("sleep 30", b"x"));
        assert!(slow.is_err_and(|e| e.contains("no answer")));
    }
}
