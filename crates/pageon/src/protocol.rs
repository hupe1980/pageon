//! The broker ↔ content protocol (version 1): one JSON object per line over the content
//! process's standard input and output. The broker sends commands; while one runs, the content
//! process asks the broker for its `Env` (network, clock, randomness, secrets), then reports
//! the command's result.

use std::io::{BufRead, Write};

use pageon_env::{NetError, Request, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{Action, Dump, LoadOptions};

/// Protocol version.
pub(crate) const VERSION: u32 = 1;

/// Longest line accepted (a response body is base64 in one line).
const MAX_LINE: usize = 256 << 20;

/// A command for the content process.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Op {
    Open {
        url: String,
        options: LoadOptions,
    },
    Act {
        tab: u32,
        action: Action,
        /// A person's input (takeover): not the agent's step.
        #[serde(default)]
        person: bool,
    },
    /// Load the window the tab's last action opened: `Option<Result<PopupLoaded, LoadError>>`.
    Popup {
        tab: u32,
        /// The number the new tab gets in its session.
        handle: u32,
    },
    Observe {
        tab: u32,
        full: bool,
        /// How much the view shows from now on (unchanged when absent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<pageon_agent::Detail>,
        /// The view's budget from now on (unchanged when absent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget: Option<crate::Budget>,
    },
    Read {
        tab: u32,
        read: crate::Read,
    },
    View {
        tab: u32,
        kind: Dump,
        budget: crate::Budget,
    },
    Status {
        tab: u32,
    },
    /// The facts of the agent-readiness audit.
    Audit {
        tab: u32,
    },
    /// What a crawl reads from the page.
    CrawlFacts {
        tab: u32,
        /// Its schema is checked by the broker.
        read: crate::crawl::CrawlRead,
    },
    /// Paint the tab.
    Screenshot {
        tab: u32,
        options: crate::ScreenshotOptions,
    },
    /// Paint one element of the tab, with provenance.
    Crop {
        tab: u32,
        reference: String,
        margin: f32,
        options: crate::ScreenshotOptions,
    },
    /// A download of the tab, with its bytes.
    Download {
        tab: u32,
        handle: String,
    },
    /// The tab's URL and title.
    Url {
        tab: u32,
    },
    Close {
        tab: u32,
        /// The process ends next: the page's memory is left to that.
        #[serde(default)]
        exit: bool,
    },
    /// The state, as text, and its mark; no state when it still has the mark `seen`.
    GetState {
        seen: Option<u64>,
    },
    /// A state, as text: members keep their order.
    SetState {
        state: String,
    },
    Probe {
        home: String,
    },
    /// One CDP client message; the answer is the messages to send back.
    Cdp {
        message: String,
        options: LoadOptions,
    },
    /// The CDP client has been idle this long (real ms); the answer is the messages to send.
    CdpIdle {
        elapsed_ms: u64,
        options: LoadOptions,
    },
    /// One WebDriver BiDi client message; the answer is the messages to send back.
    Bidi {
        message: String,
        options: LoadOptions,
    },
    /// The BiDi client has been idle this long (real ms); the answer is the messages to send.
    BidiIdle {
        elapsed_ms: u64,
        options: LoadOptions,
    },
    /// Fork, run `actions` on the copy of `tab`, observe, and end the copy.
    Lookahead {
        tab: u32,
        actions: Vec<Action>,
    },
}

/// Broker → content.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ToContent {
    Cmd {
        id: u64,
        op: Op,
        /// How long the page may work on it (absent: until it is done).
        work_ms: Option<u64>,
        /// A step that is run again: where it was cut.
        stops: Option<pageon_env::turns::Stops>,
    },
    /// Before a reply: a person was asked this long (ms), which is not the page's time.
    Held(u64),
    Reply(EnvReply),
    /// Instead of a reply: a lookahead branch reached a request that is held. The
    /// branch ends at once.
    Stop,
}

/// What a popup turned out to be: a tab and what opening it did, or a file.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PopupLoaded {
    Tab(u32, Box<crate::Outcome>),
    File(crate::Download),
}

/// What the content process asks of the broker's `Env`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EnvCall {
    Fetch(Box<Request>),
    /// `GET`s to send side by side (a page's subresources); the broker may decline.
    FetchAll(Vec<Request>),
    Now,
    Random,
    Secret {
        name: String,
        origin: String,
    },
    /// A staged file for an upload.
    File {
        name: String,
        origin: String,
    },
    /// Whether the broker's environment keeps steps.
    Records,
    /// A step that just ended.
    Step(Box<pageon_env::Step>),
    /// The identity profile of the broker's environment.
    Profile,
    /// A realtime connection call (WebSocket, event stream).
    Stream(Box<pageon_env::StreamCall>),
    /// A passkey operation (answered only during the agent's actions).
    Passkey(Box<pageon_env::PasskeyCall>),
    /// A hint that this `GET` follows soon ([`pageon_env::Env::preconnect`]).
    Preconnect(Box<Request>),
    /// Begun reads the page can be read without ([`pageon_env::Env::hurry`]).
    Hurry(Vec<u64>),
    /// A read to send without waiting ([`pageon_env::Env::begin`]).
    Begin {
        req: Box<Request>,
        now: u64,
    },
    /// The answers to begun reads that are in ([`pageon_env::Env::arrivals`]).
    Arrivals {
        now: u64,
        wait_ms: u64,
    },
}

/// The broker's answer.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EnvReply {
    Fetch(Result<Response, NetError>),
    /// The answers in order, or `None`: declined (ask one by one).
    FetchAll(Option<Vec<Result<Response, NetError>>>),
    Num(Result<u64, NetError>),
    Secret(Result<String, NetError>),
    File(Result<pageon_env::StagedFile, NetError>),
    Flag(bool),
    Profile(pageon_env::Profile),
    Stream(Result<pageon_env::StreamReply, NetError>),
    Passkey(Result<pageon_env::PasskeyReply, NetError>),
    /// `None`: declined (fetch instead).
    Begun(Option<pageon_env::Begun>),
    Arrivals(pageon_env::Arrivals),
}

/// Content → broker.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FromContent {
    Hello {
        pageon: u32,
    },
    Env(EnvCall),
    Done {
        id: u64,
        value: serde_json::Value,
    },
    Failed {
        id: u64,
        message: String,
    },
    /// One way: an action of a lookahead branch finished (kept if the branch is stopped).
    Ran(Box<crate::Outcome>),
}

/// A broken exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProtocolError {
    /// The other side closed its end.
    Closed,
    /// I/O failed.
    Io(String),
    /// A line that is not a message of this protocol.
    Malformed(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => f.write_str("the other side closed the channel"),
            Self::Io(e) => write!(f, "channel I/O failed: {e}"),
            Self::Malformed(e) => write!(f, "malformed message: {e}"),
        }
    }
}

// Parser descriptions can contain arbitrary input, including private field values.
fn json_error(error: serde_json::Error) -> ProtocolError {
    let category = match error.classify() {
        serde_json::error::Category::Io => "I/O error",
        serde_json::error::Category::Syntax => "syntax error",
        serde_json::error::Category::Data => "invalid data",
        serde_json::error::Category::Eof => "unexpected end",
    };
    let mut message = format!("JSON {category}");
    if error.line() != 0 {
        use std::fmt::Write as _;
        let _ = write!(
            message,
            " at line {}, column {}",
            error.line(),
            error.column()
        );
    }
    ProtocolError::Malformed(message)
}

pub(crate) fn send<T: Serialize>(w: &mut impl Write, msg: &T) -> Result<(), ProtocolError> {
    let mut line = serde_json::to_vec(msg).map_err(json_error)?;
    line.push(b'\n');
    w.write_all(&line)
        .and_then(|()| w.flush())
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::BrokenPipe => ProtocolError::Closed,
            _ => ProtocolError::Io(e.to_string()),
        })
}

pub(crate) fn recv<T: DeserializeOwned>(r: &mut impl BufRead) -> Result<T, ProtocolError> {
    let mut line = Vec::new();
    let mut limited = std::io::Read::take(&mut *r, MAX_LINE as u64);
    let n = limited
        .read_until(b'\n', &mut line)
        .map_err(|e| ProtocolError::Io(e.to_string()))?;
    if n == 0 {
        return Err(ProtocolError::Closed);
    }
    if line.len() >= MAX_LINE && !line.ends_with(b"\n") {
        return Err(ProtocolError::Malformed("line too long".into()));
    }
    serde_json::from_slice(&line).map_err(json_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// random lines (garbage, truncated and mutated messages) never panic the decoder.
    #[test]
    fn random_lines_never_panic() {
        let samples = [
            r#"{"hello":{"pageon":1}}"#,
            r#"{"env":{"fetch":{"method":"GET","url":"https://a.test/","headers":[],"body":"","allow_private":false}}}"#,
            r#"{"env":"now"}"#,
            r#"{"done":{"id":1,"value":{"Ok":[1,{"action":"x"}]}}}"#,
            r#"{"failed":{"id":2,"message":"x"}}"#,
            r#"{"cmd":{"id":1,"op":{"op":"open","url":"https://a.test/","options":{}}}}"#,
            r#"{"reply":{"fetch":{"Ok":{"status":200,"headers":[],"body":"aGk="}}}}"#,
        ];
        let mut x: u64 = 3;
        let mut next = move || {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (x >> 33) as usize
        };
        for _ in 0..10_000 {
            let base = samples[next() % samples.len()].as_bytes().to_vec();
            let mut line = base.clone();
            for _ in 0..next() % 6 {
                if line.is_empty() {
                    break;
                }
                let i = next() % line.len();
                match next() % 3 {
                    0 => line[i] = (next() % 256) as u8,
                    1 => line.truncate(i),
                    _ => {
                        let noise = b"{}[]\":,0a\\\x00";
                        line.insert(i, noise[next() % noise.len()]);
                    }
                }
            }
            line.retain(|&b| b != b'\n');
            line.push(b'\n');
            let _ = recv::<FromContent>(&mut &line[..]);
            let _ = recv::<ToContent>(&mut &line[..]);
        }
        assert_eq!(
            recv::<FromContent>(&mut &b""[..]).err(),
            Some(ProtocolError::Closed)
        );
    }

    #[test]
    fn json_errors_keep_message_data_private() {
        fn check(error: ProtocolError) {
            assert!(matches!(error, ProtocolError::Malformed(_)));
            let diagnostic = format!("{error} {error:?}");
            assert!(!diagnostic.contains("private-marker"));
            assert!(diagnostic.contains("JSON"));
        }
        for line in [
            r#"{"private-marker":{}}"#,
            r#"{"done":{"id":"private-marker","value":null}}"#,
            r#"{"cmd":{"id":"private-marker","op":null}}"#,
            r#"{"private-marker":"#,
            r#"{"hello":{"pageon":1},"private-marker":}"#,
        ] {
            check(recv::<FromContent>(&mut line.as_bytes()).unwrap_err());
            check(recv::<ToContent>(&mut line.as_bytes()).unwrap_err());
        }
        let truncated = br#"{"done":{"id":1,"value":"private-marker"#;
        let error = recv::<FromContent>(&mut truncated.as_slice()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("JSON unexpected end at line 1, column ")
        );
        check(error);
        struct Invalid;
        impl Serialize for Invalid {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("private-marker"))
            }
        }
        let mut bytes = Vec::new();
        check(send(&mut bytes, &Invalid).unwrap_err());
        assert!(bytes.is_empty());
    }

    /// Measures the actual wire codec without rendering, pipes or process launch.
    #[test]
    #[ignore = "timing; run in release on a quiet host"]
    #[allow(clippy::disallowed_methods)]
    fn profile_view_reply() {
        use std::time::Instant;
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/fixtures/pages");
        for name in ["checkout.html", "long-list.html", "modal-cover.html"] {
            let html = std::fs::read_to_string(dir.join(name)).unwrap();
            let text = crate::parse(&html, "https://a.test/").ax(crate::Budget::o200k(4000));
            let reply = FromContent::Done {
                id: 1,
                value: serde_json::Value::String(text.clone()),
            };
            let mut encode = [0; 31];
            let mut decode = [0; 31];
            let mut size = 0;
            for (write, read) in encode.iter_mut().zip(&mut decode) {
                let mut wire = Vec::new();
                let start = Instant::now();
                send(&mut wire, &reply).unwrap();
                *write = start.elapsed().as_nanos();
                size = wire.len();
                let start = Instant::now();
                let decoded = recv::<FromContent>(&mut wire.as_slice()).unwrap();
                *read = start.elapsed().as_nanos();
                assert!(
                    matches!(decoded, FromContent::Done { id: 1, value } if value.as_str() == Some(&text))
                );
            }
            encode.sort_unstable();
            decode.sort_unstable();
            println!(
                "{name} reply bytes={size} median ns: encode={} decode={}",
                encode[15], decode[15]
            );
        }
    }
}
