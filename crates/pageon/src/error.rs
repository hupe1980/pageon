//! Load errors: what happened, what to do next, and the CLI exit code.

use std::fmt;

use pageon_env::NetError;

/// Why a page could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadError {
    /// The input is not a URL or path pageon understands.
    InvalidUrl {
        /// What was given.
        input: String,
        /// Why it is invalid.
        reason: String,
    },
    /// The URL scheme is not supported.
    UnsupportedScheme(String),
    /// The server could not be reached.
    Network(String),
    /// TLS failed.
    Tls(String),
    /// The load took longer than the timeout.
    Timeout(u64),
    /// The response exceeded the size limit.
    TooLarge(u64),
    /// The response is not a web page.
    UnsupportedContentType(String),
    /// A local document has an unsupported type (file URL and MIME type).
    UnsupportedFile(String, String),
    /// More than the allowed number of redirects.
    TooManyRedirects(Vec<String>),
    /// Replay: the recording has no entry for a request.
    ReplayMiss(String),
    /// An operator's converter did not turn the file into text.
    Converter(String),
    /// A local file could not be read.
    Io(String),
    /// A requested local document does not exist.
    NoSuchFile(String),
    /// The sandbox failed (the content process could not start, or broke).
    Sandbox(String),
    /// A local file was asked for by an agent-facing session started without `--allow-files`.
    LocalFilesOff(String),
    /// Refused by the egress policy: a private-network address, or mixed content.
    Blocked {
        /// The refused URL.
        url: String,
        /// Why.
        reason: String,
    },
}

/// Vocabulary for recovery hints. This never grants access to a resource.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    /// An operator's local session.
    Cli,
    /// An MCP client.
    #[default]
    Mcp,
    /// The Python binding.
    Python,
    /// The TypeScript binding.
    TypeScript,
    /// Direct library calls.
    Rust,
}

#[derive(Clone, Copy)]
pub(crate) enum Fix {
    Files,
    Convert,
    Private,
    Loopback,
    Robots,
    Origin,
    Write,
    Approve,
    Timeout,
    MaxBytes,
    Record,
    Secret,
    Upload,
    Password,
    Open,
    Observe,
    NewTab,
    /// The tab a popup was opened in.
    SelectTab(u32),
    /// The download with this number, as text.
    Read(usize),
    CloseTab,
    Wait(u64),
    Takeover,
}

impl Fix {
    pub(crate) fn render(self, surface: Surface) -> String {
        use Surface::*;
        let option = |flag: &str, python: &str, ts: &str, rust: &str| match surface {
            Cli => format!(
                "give {flag} to pageon fetch, or to pageon open when it starts a session: one that runs keeps its options"
            ),
            Mcp => format!("ask the user to start the server with {flag}"),
            Python => python.to_owned(),
            TypeScript => ts.to_owned(),
            Rust => rust.to_owned(),
        };
        match self {
            Self::Convert => option("--convert 'TYPE=COMMAND'", "use Browser(convert={\"TYPE\": \"COMMAND\"})", "use new Browser({ convert: { \"TYPE\": \"COMMAND\" } })", "name a program with Config::convert"),
            Self::Files => option("--allow-files", "use Browser(allow_files=True) for trusted files", "use new Browser({ allowFiles: true }) for trusted files", "set LoadOptions::allow_files for trusted files"),
            Self::Loopback if surface == Cli => "use --local for one trusted development server or --private-network loopback for multiple local ports".into(),
            Self::Loopback => option("--local localhost:PORT for a trusted local app (--private-network loopback for several)", "use Browser(local=\"localhost:PORT\") for a trusted local app, private_network=\"loopback\" for several", "use new Browser({ local: \"localhost:PORT\" }) for a trusted local app, privateNetwork: \"loopback\" for several", "set LoadOptions::loopback to Loopback::Origin for a trusted local app, Loopback::Any for several"),
            Self::Private => option("--origin ORIGIN --private-network allow for a trusted app only", "for a trusted app, use Browser(origins=[\"ORIGIN\"], private_network=True)", "for a trusted app, use new Browser({ origins: [\"ORIGIN\"], privateNetwork: true })", "restrict access with Config::origin before enabling LoadOptions::allow_private_network"),
            Self::Robots => option("--robots ignore (the default) if a person directs the visit", "drop robots=\"respect\" if a person directs the visit", "drop robots: \"respect\" if a person directs the visit", "leave LoadOptions::robots off if a person directs the visit"),
            Self::Write => option("--origin ORIGIN --approve to be asked about each write, or --allow-writes ORIGIN for an own test server", "to be asked about each write, use Browser(origins=[\"ORIGIN\"], approve=True); for an own test server, allow_writes=[\"ORIGIN\"]", "to be asked about each write, use new Browser({ origins: [\"ORIGIN\"], approve: true }); for an own test server, allowWrites: [\"ORIGIN\"]", "pair Config::origin with Config::approver or Config::guard, or use Config::allow_writes for an own test server"),
            Self::Approve => option("--approve to be asked, --guard COMMAND to decide by program, or --allow-writes ORIGIN for an own test server", "use Browser(approve=True), a guard, or allow_writes=[\"ORIGIN\"] for an own test server", "use new Browser({ approve: true }), a guard, or allowWrites: [\"ORIGIN\"] for an own test server", "set Config::approver or Config::guard, or use Config::allow_writes for an own test server"),
            Self::Origin => option("--read-origin ORIGIN if the task needs read access", "for authorized reads, use Browser(read_origins=[\"ORIGIN\"])", "for authorized reads, use new Browser({ readOrigins: [\"ORIGIN\"] })", "use Config::read_origin for authorized reads"),
            Self::Timeout => option("a longer --timeout, such as 60s", "use Browser(timeout_s=60) for a slow server", "use new Browser({ timeout: \"60s\" }) for a slow server", "adjust Config::timeout"),
            Self::MaxBytes => option("--max-bytes N", "use Browser(max_bytes=N) for a larger response", "use new Browser({ maxBytes: N }) for a larger response", "adjust Config::max_bytes"),
            Self::Record => option("--record FILE to make a recording of an approved visit", "use a recording that includes this request or record an approved visit with Browser(record=path)", "use a recording that includes this request or record an approved visit with new Browser({ record: path })", "use a recording that includes this request or Config::record for an approved visit"),
            Self::Secret => option("--secret NAME@ORIGIN and PAGEON_SECRET_NAME set in its environment", "use Browser(secrets=[Secret(\"NAME\", \"ORIGIN\")]) and PAGEON_SECRET_NAME", "use new Browser({ secrets: [{ name: \"NAME\", origin: \"ORIGIN\" }] }) and PAGEON_SECRET_NAME", "bind the secret to the page origin with Config::secret"),
            Self::Upload => option("--file NAME@ORIGIN=PATH for the intended page", "stage the file with Browser(files=[File(\"NAME\", \"PATH\", \"ORIGIN\")])", "stage the file with new Browser({ files: [{ name: \"NAME\", path: \"PATH\", origins: \"ORIGIN\" }] })", "stage a file for the page origin with Config::file"),
            Self::Password => match surface {
                Cli => "use pageon type REF secret://NAME with a configured secret",
                Mcp => "call browser_type with the field ref and text secret://NAME for a configured secret",
                Python | TypeScript => "use tab.type(ref, \"secret://NAME\") with a configured secret",
                Rust => "use Action::Type with a configured secret://NAME handle",
            }.into(),
            Self::Open => match surface {
                Cli => "open a page with pageon open URL",
                Mcp => "call browser_open with a URL",
                Python | TypeScript => "open a page with browser.open(url)",
                Rust => "open a page with Session::open",
            }.into(),
            Self::Observe => match surface {
                Cli => "use a current ref from pageon observe --full",
                Mcp => "use a current ref from browser_observe with full set to true",
                Python => "use a current ref from tab.observe(full=True)",
                TypeScript => "use a current ref from tab.observe({ full: true })",
                Rust => "use a current ref from Tab::observe_full",
            }.into(),
            Self::NewTab => match surface {
                Cli => "open a popup with pageon tabs new URL",
                Mcp => "open a popup with browser_tabs using action new and the popup URL",
                Python => "open a popup with browser.new_tab(url)",
                TypeScript => "open a popup with browser.newTab(url)",
                Rust => "open the popup URL with Session::open",
            }.into(),
            Self::Read(n) => match surface {
                Cli => format!("read the file with pageon open download:{n}"),
                Mcp => format!("read the file with browser_open {{\"url\": \"download:{n}\"}}"),
                Python | TypeScript => format!("read the file with browser.open(\"download:{n}\")"),
                Rust => format!("read the file with Action::Goto(\"download:{n}\")"),
            },
            Self::SelectTab(h) => match surface {
                Cli => format!("go to it with pageon tabs select t{h}"),
                Mcp => format!("go to it with browser_tabs {{\"action\": \"select\", \"tab\": \"t{h}\"}}"),
                Python | TypeScript => format!("it is in browser.tabs, with the id t{h}"),
                Rust => "load it with Tab::popup".into(),
            },
            Self::CloseTab => match surface {
                Cli => "close one with pageon tabs close tN",
                Mcp => "close one with browser_tabs {\"action\": \"close\", \"tab\": \"tN\"}",
                Python | TypeScript => "close a tab with tab.close()",
                Rust => "drop an unused Tab",
            }.into(),
            Self::Takeover => match surface {
                Cli => "ask the person to clear it: pageon takeover \"Clear the challenge\"",
                Mcp => "call browser_takeover with a reason, so the person clears it",
                Python | TypeScript => "ask the person to clear it with tab.takeover(\"Clear the challenge\")",
                Rust => "hand the tab to a person (pageon::takeover)",
            }.into(),
            Self::Wait(ms) => match surface {
                Cli => format!("pageon wait {ms}"),
                Mcp => format!("browser_wait {{\"ms\": {ms}}}"),
                Python | TypeScript => format!("tab.wait({ms})"),
                Rust => format!("Action::Wait({ms})"),
            },
        }
    }
}

impl LoadError {
    /// What to do next.
    pub fn guidance(&self) -> String {
        self.guidance_for(Surface::Rust)
    }

    /// Show recovery steps in the caller's vocabulary.
    pub fn guidance_for(&self, surface: Surface) -> String {
        match self {
            Self::InvalidUrl { .. } => {
                "pass an absolute http(s) URL, a file:// URL or a path to a local file".into()
            }
            Self::UnsupportedScheme(s) if s == "secret" => {
                "a handle is no address: type it into the field that needs it, and pageon puts the value in".into()
            }
            Self::UnsupportedScheme(_) => "pageon loads http:, https:, file: and data: URLs".into(),
            Self::LocalFilesOff(u) if u.starts_with("file:") => Fix::Files.render(surface),
            Self::LocalFilesOff(_) => format!(
                "{}; write a site as https://HOST",
                Fix::Files.render(surface)
            ),
            Self::Network(_) => "check the address and your connection, then retry".into(),
            Self::Tls(_) => {
                "the server's certificate could not be verified; check the address (https vs http)"
                    .into()
            }
            Self::Timeout(_) => Fix::Timeout.render(surface),
            Self::TooLarge(_) => Fix::MaxBytes.render(surface),
            Self::UnsupportedContentType(_) | Self::UnsupportedFile(_, _) => {
                format!(
                    "pageon reads {}; for other files, {}",
                    crate::documents::READS,
                    Fix::Convert.render(surface)
                )
            }
            Self::TooManyRedirects(_) => {
                "open the last URL of the chain directly, or report the loop to the site".into()
            }
            Self::ReplayMiss(_) => Fix::Record.render(surface),
            Self::NoSuchFile(_) => "check the path or supply an absolute file URL".into(),
            Self::Converter(_) => {
                "run the command of --convert by hand with the file as its input".into()
            }
            Self::Io(_) => "check that the file exists and is readable".into(),
            Self::Blocked { url, reason }
                if reason.contains("private network")
                    && crate::Loopback::Any.allows_request(url) =>
            {
                Fix::Loopback.render(surface)
            }
            Self::Blocked { reason, .. } if reason.contains("private network") => {
                Fix::Private.render(surface)
            }
            Self::Blocked { reason, .. } if reason.starts_with("robots.txt") => {
                Fix::Robots.render(surface)
            }
            Self::Blocked { reason, .. } if reason == crate::policy::NO_APPROVER => {
                Fix::Approve.render(surface)
            }
            Self::Blocked { reason, .. } if reason.starts_with("policy: writes are held") => {
                Fix::Write.render(surface)
            }
            Self::Blocked { reason, .. } if reason.starts_with("policy") => {
                Fix::Origin.render(surface)
            }
            Self::Blocked { reason, .. } if reason.starts_with("loopback access requires") => {
                "use a direct connection for a trusted local app".into()
            }
            Self::Blocked { .. } => {
                "inspect the blocked destination and the page's access policy".into()
            }
            Self::Sandbox(_) => {
                "check the host sandbox setup and retry with isolation enabled".into()
            }
        }
    }

    /// CLI exit code: 3 for load failures, 5 for replay misses.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::ReplayMiss(_) => 5,
            _ => 3,
        }
    }
}

/// How the operator allows writes.
pub(crate) fn write_fix(surface: Surface) -> String {
    Fix::Write.render(surface)
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl { input, reason } => {
                write!(f, "{input:?} is not a valid URL or path: {reason}")
            }
            Self::UnsupportedScheme(s) if s == "data" => {
                f.write_str("a page may not send its tab to a data: address")
            }
            Self::UnsupportedScheme(s) => write!(f, "the {s}: scheme is not supported"),
            Self::LocalFilesOff(u) if u.starts_with("file:") => {
                write!(f, "{u} is a local file, and local files are off")
            }
            Self::LocalFilesOff(u) => {
                write!(f, "{u:?} is not a web address, and local files are off")
            }
            Self::Network(m) => write!(f, "could not reach the server: {m}"),
            Self::Tls(m) => write!(f, "TLS failed: {m}"),
            Self::Timeout(s) => write!(f, "the page did not load within {s} s"),
            Self::TooLarge(n) => write!(f, "the response is larger than {n} bytes"),
            Self::UnsupportedFile(url, mime) => {
                write!(f, "{url} has unsupported content type {mime}")
            }
            Self::UnsupportedContentType(m) => write!(f, "content type {m} is not a web page"),
            Self::TooManyRedirects(c) => write!(f, "more than 20 redirects: {}", c.join(" → ")),
            Self::ReplayMiss(what) => write!(f, "no recorded {what}"),
            Self::NoSuchFile(path) => write!(f, "no such file: {path}"),
            Self::Converter(m) => write!(f, "converter {m}"),
            Self::Io(m) => write!(f, "could not read the file: {m}"),
            Self::Blocked { url, reason } => write!(f, "blocked {url}: {reason}"),
            Self::Sandbox(m) => write!(f, "sandbox: {m}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<NetError> for LoadError {
    fn from(e: NetError) -> Self {
        match e {
            NetError::Network(m) => Self::Network(m),
            NetError::Tls(m) => Self::Tls(m),
            NetError::Timeout(d) => Self::Timeout(d.as_secs()),
            NetError::TooLarge(n) => Self::TooLarge(n),
            NetError::Io(m) => Self::Io(m),
            NetError::Converter(m) => Self::Converter(m),
            NetError::NoSuchFile(path) => Self::NoSuchFile(path),
            NetError::ReplayMiss(w) => Self::ReplayMiss(w),
            NetError::NoSecret(m) => Self::Network(format!("no secret: {m}")),
            NetError::Blocked(m) => Self::Blocked {
                url: String::new(),
                reason: m,
            },
        }
    }
}

impl From<pageon_net::FetchError> for LoadError {
    fn from(e: pageon_net::FetchError) -> Self {
        use pageon_net::FetchError as F;
        match e {
            F::Blocked { url, reason } => Self::Blocked {
                url,
                reason: reason.to_string(),
            },
            F::TooManyRedirects(c) => Self::TooManyRedirects(c),
            F::Redirect(m) | F::Cors(m) => Self::Network(m),
            F::Network(n) => n.into(),
        }
    }
}

#[cfg(test)]
mod guidance_tests {
    use super::{Fix, Surface};

    #[test]
    fn session_commands_match_the_calling_interface() {
        for (fix, commands) in [
            (
                Fix::Open,
                [
                    "pageon open URL",
                    "browser_open",
                    "browser.open(url)",
                    "Session::open",
                ],
            ),
            (
                Fix::Observe,
                [
                    "pageon observe --full",
                    "browser_observe",
                    "tab.observe(full=True)",
                    "Tab::observe_full",
                ],
            ),
            (
                Fix::NewTab,
                [
                    "pageon tabs new URL",
                    "browser_tabs",
                    "browser.new_tab(url)",
                    "Session::open",
                ],
            ),
            (
                Fix::CloseTab,
                [
                    "pageon tabs close tN",
                    "browser_tabs",
                    "tab.close()",
                    "drop an unused Tab",
                ],
            ),
            (
                Fix::Read(1),
                [
                    "pageon open download:1",
                    r#"browser_open {"url": "download:1"}"#,
                    "browser.open(\"download:1\")",
                    "Action::Goto",
                ],
            ),
            (
                Fix::SelectTab(2),
                [
                    "pageon tabs select t2",
                    r#"browser_tabs {"action": "select", "tab": "t2"}"#,
                    "browser.tabs",
                    "Tab::popup",
                ],
            ),
            (
                Fix::Wait(123),
                [
                    "pageon wait 123",
                    r#"browser_wait {"ms": 123}"#,
                    "tab.wait(123)",
                    "Action::Wait(123)",
                ],
            ),
        ] {
            for (surface, command) in [Surface::Cli, Surface::Mcp, Surface::Python, Surface::Rust]
                .into_iter()
                .zip(commands)
            {
                let text = fix.render(surface);
                assert!(text.contains(command), "{surface:?}: {text}");
                if matches!(surface, Surface::Cli | Surface::Python) {
                    assert!(
                        !text.contains("browser_") && !text.contains("::") && !text.contains('{'),
                        "{text}"
                    );
                }
            }
        }
    }
}
