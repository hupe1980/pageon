//! Human takeover: a live view of a tab for one person, at a URL with a random token. It shows
//! the page and relays the person's clicks, wheel and keys as trusted input; **Done** hands the
//! tab back. pageon never solves CAPTCHAs: it hands the page to a human.
//!
//! It listens on this computer only. [`LiveOptions`] tell where a proxy of the operator makes it
//! reachable, and who may show it in a frame.
//!
//! The server is synchronous: the call that opens it holds the tab until the person is done or
//! the time is up, so agent actions cannot interleave.

use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use crate::loopback::{Request, plain, respond, token};
use crate::{Action, Outcome};

/// What a takeover drives: a tab's image and its input.
pub trait Driver {
    /// The current viewport as PNG.
    fn frame(&mut self) -> Result<Vec<u8>, String>;
    /// Trusted input: `ClickAt` or `Press`.
    fn input(&mut self, action: Action) -> Result<Outcome, String>;
    /// Opens the page's address again.
    fn reload(&mut self) -> Result<Outcome, String>;
    /// Whether who asked for the takeover is gone, so nobody waits for its end.
    fn gone(&mut self) -> bool {
        false
    }
}

/// How a takeover ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// The person pressed Done.
    Done,
    /// Nobody pressed Done in time.
    TimedOut,
    /// Who asked for the takeover went away.
    ClientGone,
    /// The person, or the code that was asked, said no.
    Refused {
        /// Why, in their words.
        why: String,
    },
}

/// The result of a takeover.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Takeover {
    /// How it ended.
    pub ended: Ended,
    /// Inputs relayed to the page.
    pub inputs: usize,
}

/// Longest takeover.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(3600);

/// Where the live view is reached.
#[derive(Debug, Clone, Default)]
pub struct LiveOptions {
    port: u16,
    url: Option<url::Url>,
    embed: Vec<String>,
}

impl LiveOptions {
    /// Listens on this port of the computer in place of a free one, for a proxy.
    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// The address under which a proxy of yours forwards to the port, such as
    /// `https://live.example/agents`. Links begin with it.
    pub fn url(mut self, url: &str) -> Result<Self, String> {
        let wrong = |why: &str| format!("the address of the live view {url:?}: {why}");
        let parsed = url::Url::parse(url).map_err(|e| wrong(&e.to_string()))?;
        if !secure(&parsed) {
            return Err(wrong("write https: people type passwords there"));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(wrong("leave out what follows ? and #"));
        }
        self.url = Some(parsed);
        Ok(self)
    }

    /// Lets pages of this origin show the view in a frame, and call its addresses.
    pub fn embed(mut self, origin: &str) -> Result<Self, String> {
        let parsed = url::Url::parse(origin).ok().filter(|u| {
            secure(u) && u.origin().ascii_serialization() == origin && !origin.contains('*')
        });
        if parsed.is_none() {
            return Err(format!(
                "{origin:?} may not embed the live view: write an origin with https, such as https://app.example"
            ));
        }
        self.embed.push(origin.to_owned());
        Ok(self)
    }
}

/// Whether nobody on the way can read or change what is sent there.
fn secure(url: &url::Url) -> bool {
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    url.scheme() == "https" || url.scheme() == "http" && local
}

/// Serves the live view until Done or `timeout`. `ready` gets the URL as soon as it listens.
pub fn serve(
    reason: &str,
    timeout: Duration,
    driver: &mut dyn Driver,
    ready: &mut dyn FnMut(&str),
) -> Result<Takeover, String> {
    let live = Live::start(reason, &LiveOptions::default())?;
    ready(live.url());
    live.wait(timeout, driver, &mut || None)
}

/// A live view that listens but is not yet served: a person's browser waits until
/// [`Live::wait`] runs (for a client that first shows the URL to its user).
pub struct Live {
    listener: TcpListener,
    url: String,
    view: View,
}

impl Live {
    /// Listens on this computer with a fresh token.
    pub fn start(reason: &str, options: &LiveOptions) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", options.port))
            .map_err(|e| format!("the live view cannot listen: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = token()?;
        Ok(Self {
            listener,
            url: match &options.url {
                Some(url) => format!("{}/t/{token}", url.as_str().trim_end_matches('/')),
                None => format!("http://127.0.0.1:{port}/t/{token}"),
            },
            view: View {
                port,
                path: format!("/t/{token}"),
                reason: reason.to_string(),
                public: options.url.clone(),
                embed: options.embed.clone(),
                key: None,
                inputs: 0,
                ended: None,
            },
        })
    }

    /// The URL for the person.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Serves the view until Done, `timeout` or an `answer` from elsewhere.
    // A person works in wall-clock time; the page's own clock (virtual, through `Env`) is not
    // involved.
    #[allow(clippy::disallowed_methods)]
    pub fn wait(
        mut self,
        timeout: Duration,
        driver: &mut dyn Driver,
        answer: &mut dyn FnMut() -> Option<Ended>,
    ) -> Result<Takeover, String> {
        let deadline = Instant::now() + timeout.min(MAX_TIMEOUT);
        let mut look = Instant::now();
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // Accepted sockets may inherit the listener's non-blocking mode (BSD, macOS):
                    // a request whose bytes have not arrived yet would fail at once.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_nodelay(true);
                    // A broken request only affects its own connection.
                    let _ = self.view.handle(stream, driver);
                    if let Some(ended) = self.view.ended.take() {
                        return Ok(Takeover {
                            ended,
                            inputs: self.view.inputs,
                        });
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Some(ended) = answer() {
                        return Ok(Takeover {
                            ended,
                            inputs: self.view.inputs,
                        });
                    }
                    if Instant::now() >= deadline {
                        return Ok(Takeover {
                            ended: Ended::TimedOut,
                            inputs: self.view.inputs,
                        });
                    }
                    if Instant::now() >= look {
                        if driver.gone() {
                            return Ok(Takeover {
                                ended: Ended::ClientGone,
                                inputs: self.view.inputs,
                            });
                        }
                        look = Instant::now() + Duration::from_millis(250);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(format!("the live view failed: {e}")),
            }
        }
    }
}

/// What a takeover left of a challenge.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Recheck {
    /// Every widget on the page holds a token, or a refused page now loads.
    Cleared {
        /// Whose widgets, or `interstitial`.
        providers: Vec<String>,
    },
    /// A widget still waits for a person: the page's form would be rejected.
    StillPresent {
        /// Those that wait.
        challenge: Vec<crate::challenge::Challenge>,
    },
    /// The site still refuses the page (after one reload).
    Refused {
        /// What it answered.
        refusal: crate::Refusal,
    },
}

impl std::fmt::Display for Recheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cleared { providers } if providers.is_empty() => {
                f.write_str("challenge cleared: the page loads")
            }
            Self::Cleared { providers } => write!(f, "challenge cleared: {}", providers.join(", ")),
            Self::StillPresent { challenge } => {
                f.write_str("challenge still present: ")?;
                let parts: Vec<String> = challenge.iter().map(ToString::to_string).collect();
                f.write_str(&parts.join(", "))?;
                f.write_str(". Do not submit; ask the person again")
            }
            Self::Refused { refusal } => write!(f, "challenge: the site still refuses: {refusal}"),
        }
    }
}

/// The challenges a person would have to clear on the page now: the vendors of shown widgets,
/// and `interstitial` for a page refused with a challenge.
pub(crate) fn challenged(page: &mut dyn Driver) -> Vec<String> {
    let Ok(o) = page.input(Action::Wait(0)) else {
        return Vec::new();
    };
    let mut v: Vec<String> = o
        .challenge
        .iter()
        .filter(|c| c.person && !c.cleared)
        .map(|c| c.provider.clone())
        .collect();
    if interstitial(&o) {
        v.push("interstitial".into());
    }
    v
}

fn interstitial(o: &Outcome) -> bool {
    o.refusal
        .as_ref()
        .is_some_and(|r| r.kind == crate::RefusalKind::Challenge)
}

/// After a takeover: whether the page still shows a challenge. A page still refused with a
/// challenge is loaded again once (an interstitial that cleared may not reload by itself);
/// nothing else is sent. `had` is what [`challenged`] found before; `None` when there was no
/// challenge before and is none now.
pub(crate) fn recheck(page: &mut dyn Driver, had: Vec<String>) -> Option<Recheck> {
    let now = page.input(Action::Wait(0)).ok()?;
    let (now, reloaded) = if interstitial(&now) {
        match page.reload() {
            Ok(o) => (o, true),
            Err(_) => (now, false),
        }
    } else {
        (now, false)
    };
    if let Some(r) = now.refusal.as_ref().filter(|_| interstitial(&now)) {
        return Some(Recheck::Refused { refusal: r.clone() });
    }
    let waiting: Vec<_> = now
        .challenge
        .iter()
        .filter(|c| c.person && !c.cleared)
        .cloned()
        .collect();
    if !waiting.is_empty() {
        return Some(Recheck::StillPresent { challenge: waiting });
    }
    let providers: Vec<String> = now
        .challenge
        .iter()
        .filter(|c| c.cleared)
        .map(|c| c.provider.clone())
        .collect();
    let providers = if providers.is_empty() {
        had.clone()
    } else {
        providers
    };
    (reloaded || !had.is_empty() || !providers.is_empty()).then_some(Recheck::Cleared { providers })
}

/// Who is asked, and where the view is reached.
#[derive(Clone, Copy)]
pub(crate) struct People<'a> {
    pub(crate) plugins: Option<&'a crate::hooks::Plugins>,
    pub(crate) live: &'a LiveOptions,
}

/// What came of asking.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Helped {
    /// How the takeover ended.
    pub ended: Ended,
    /// Inputs relayed to the page.
    pub inputs: usize,
    /// What is left of a challenge; `None` when there was none, or the person is not done.
    pub challenge: Option<Recheck>,
}

/// Hands `page` to whoever takes handoffs, or to the person `ready` tells, and waits for them.
/// The flag: whether code of the operator was asked.
pub(crate) fn hand_over(
    people: People<'_>,
    reason: &str,
    at: String,
    timeout: Duration,
    page: &mut dyn Driver,
    ready: &mut dyn FnMut(&str),
) -> Result<(Helped, bool), String> {
    let had = challenged(page);
    let live = Live::start(reason, people.live)?;
    let refused = |why| Helped {
        ended: Ended::Refused { why },
        inputs: 0,
        challenge: None,
    };
    let told = people
        .plugins
        .and_then(|p| p.hand_off(reason, &had, at, live.url()));
    let waiting = match told {
        Some(Ok(waiting)) => Some(waiting),
        Some(Err(why)) => return Ok((refused(why), true)),
        None => {
            ready(live.url());
            None
        }
    };
    let t = live.wait(timeout, page, &mut || {
        Some(match waiting.as_ref()?.answer()? {
            Ok(()) => Ended::Done,
            Err(why) => Ended::Refused { why },
        })
    })?;
    Ok((Helped::after(t, page, had), waiting.is_some()))
}

impl Helped {
    /// Looks at the page once the person is done.
    pub(crate) fn after(t: Takeover, page: &mut dyn Driver, had: Vec<String>) -> Self {
        Self {
            challenge: (t.ended == Ended::Done)
                .then(|| recheck(page, had))
                .flatten(),
            ended: t.ended,
            inputs: t.inputs,
        }
    }
}

struct View {
    port: u16,
    path: String,
    reason: String,
    public: Option<url::Url>,
    embed: Vec<String>,
    /// What the one viewer shows with each call. The page asks for it when it runs, so the
    /// preview of a link in a chat does not take the view from the person.
    key: Option<String>,
    inputs: usize,
    ended: Option<Ended>,
}

/// The longest body the view and the viewer read (an input, a decision).
pub(crate) const MAX_BODY: usize = 16 * 1024;
/// How long a request may take to arrive, and a response to be written: a slow client cannot
/// hold the view (it is served one connection at a time).
pub(crate) const IO_DEADLINE: Duration = Duration::from_secs(5);

impl View {
    /// Whether a `Host` is that of the public address.
    fn is_public(&self, host: Option<&str>) -> bool {
        let own = self
            .public
            .as_ref()
            .map(|u| &u[url::Position::BeforeHost..url::Position::AfterPort]);
        own.is_some() && own == host
    }

    /// Whether an `Origin` is that of the public address.
    fn is_own(&self, origin: &str) -> bool {
        self.public
            .as_ref()
            .is_some_and(|u| u.origin().ascii_serialization() == origin)
    }

    fn handle(&mut self, stream: TcpStream, driver: &mut dyn Driver) -> Result<(), String> {
        let _ = stream.set_write_timeout(Some(IO_DEADLINE));
        let Some(req) = Request::read(&stream, IO_DEADLINE, MAX_BODY) else {
            return Ok(());
        };
        // Only this server, by its names: no DNS rebinding.
        if !req.is_for(self.port) && !self.is_public(req.header("host")) {
            plain(&stream, "400 Bad Request", "wrong Host");
            return Ok(());
        }
        // Only the live view's own page and the origins that may embed it call it.
        let origin = req.header("origin").unwrap_or_default();
        let embeds = self.embed.iter().any(|o| o == origin);
        if req.is_foreign(self.port) && !embeds && !self.is_own(origin) {
            plain(&stream, "403 Forbidden", "foreign Origin");
            return Ok(());
        }
        let cors = if embeds {
            format!(
                "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Expose-Headers: ETag\r\n"
            )
        } else {
            String::new()
        };
        let plain = |s: &TcpStream, status: &str, text: &str| {
            respond(
                s,
                status,
                "text/plain; charset=utf-8",
                &cors,
                text.as_bytes(),
            );
        };
        // A proxy may leave its own path in front.
        let path = req.path.split('?').next().unwrap_or_default();
        let Some((_, rest)) = path.split_once(self.path.as_str()) else {
            plain(&stream, "404 Not Found", "no such takeover");
            return Ok(());
        };
        let rest = rest.to_string();
        let key = req
            .header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "));
        let is_viewer = self.key.is_some() && self.key.as_deref() == key;
        match (req.method.as_str(), rest.as_str()) {
            ("GET", "" | "/") => {
                let ancestors = if self.embed.is_empty() {
                    "'none'".to_owned()
                } else {
                    self.embed.join(" ")
                };
                let policy = format!(
                    "Content-Security-Policy: default-src 'none'; img-src blob:; connect-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-ancestors {ancestors}\r\n"
                );
                let page = include_str!("takeover.html");
                respond(
                    &stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    &policy,
                    page.as_bytes(),
                );
            }
            ("OPTIONS", _) if embeds => {
                let allow = format!(
                    "{cors}Access-Control-Allow-Methods: GET, POST\r\nAccess-Control-Allow-Headers: authorization, content-type, if-none-match\r\n"
                );
                respond(&stream, "204 No Content", "", &allow, b"");
            }
            ("POST", "/claim") => {
                if self.key.is_some() && !is_viewer {
                    plain(&stream, "409 Conflict", "Someone else is using this page.");
                    return Ok(());
                }
                let key = match &self.key {
                    Some(k) => k.clone(),
                    None => self.key.insert(token()?).clone(),
                };
                // The agent's words may carry page text: clipped, and shown as theirs.
                let reason = pageon_agent::quote::clip(&self.reason, 200);
                let body = serde_json::json!({"key": key, "reason": reason}).to_string();
                respond(
                    &stream,
                    "200 OK",
                    "application/json",
                    &cors,
                    body.as_bytes(),
                );
            }
            _ if !is_viewer => {
                plain(&stream, "409 Conflict", "claim the view first");
            }
            ("GET", "/frame") => match driver.frame() {
                Ok(png) => {
                    use sha2::Digest as _;
                    let tag = sha2::Sha256::digest(&png);
                    let tag: String = tag[..8].iter().map(|b| format!("{b:02x}")).collect();
                    let tag = format!("\"{tag}\"");
                    let extra = format!("{cors}ETag: {tag}\r\n");
                    if req.header("if-none-match") == Some(tag.as_str()) {
                        respond(&stream, "304 Not Modified", "", &extra, b"");
                    } else {
                        respond(&stream, "200 OK", "image/png", &extra, &png);
                    }
                }
                Err(e) => plain(&stream, "500 Internal Server Error", &e),
            },
            ("POST", "/input") => {
                let v: serde_json::Value =
                    serde_json::from_slice(req.body.as_deref().unwrap_or_default())
                        .unwrap_or(serde_json::Value::Null);
                let actions: Vec<Action> = if let Some([x, y]) = v
                    .get("click")
                    .and_then(serde_json::Value::as_array)
                    .map(Vec::as_slice)
                {
                    vec![Action::ClickAt(
                        x.as_f64().unwrap_or(0.0),
                        y.as_f64().unwrap_or(0.0),
                    )]
                } else if let Some([dx, dy]) = v
                    .get("wheel")
                    .and_then(serde_json::Value::as_array)
                    .map(Vec::as_slice)
                {
                    vec![Action::Scroll {
                        target: None,
                        by: crate::ScrollBy::Pixels(
                            dx.as_f64().filter(|v| v.is_finite()).unwrap_or(0.0),
                            dy.as_f64().filter(|v| v.is_finite()).unwrap_or(0.0),
                        ),
                        point: None,
                    }]
                } else if let Some(k) = v.get("key").and_then(serde_json::Value::as_str) {
                    vec![Action::Press(k.to_string())]
                } else if let Some(t) = v.get("text").and_then(serde_json::Value::as_str) {
                    t.chars().map(|c| Action::Press(c.to_string())).collect()
                } else {
                    plain(
                        &stream,
                        "400 Bad Request",
                        "send {click:[x,y]}, {wheel:[dx,dy]}, {key} or {text}",
                    );
                    return Ok(());
                };
                for a in actions {
                    if let Err(e) = driver.input(a) {
                        plain(&stream, "422 Unprocessable Entity", &e);
                        return Ok(());
                    }
                    self.inputs += 1;
                }
                respond(&stream, "204 No Content", "", &cors, b"");
            }
            ("POST", "/done") => {
                self.ended = Some(Ended::Done);
                respond(&stream, "204 No Content", "", &cors, b"");
            }
            ("POST", "/refuse") => {
                self.ended = Some(Ended::Refused {
                    why: "the person could not help".into(),
                });
                respond(&stream, "204 No Content", "", &cors, b"");
            }
            _ => plain(&stream, "404 Not Found", "no such route"),
        }
        Ok(())
    }
}
