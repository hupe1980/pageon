//! Plugins: how the users of pageon extend it (`--plugin DIR`). A plugin is a folder with
//! `plugin.json`. Its JavaScript module takes part in what happens by handlers for events, and
//! gives tools. It runs in a caged process of its own, which reaches its folder and the hosts it
//! names, and no page. What protects a session stays in the broker, whatever a plugin answers.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use pageon_env::{Env, Live, NetError, Request, Response};
use serde_json::{Value, json};

use crate::{Action, LoadOptions, Sandbox, SandboxOptions};

/// The longest a plugin may take for one answer.
const LIMIT: Duration = Duration::from_secs(30);
/// Largest file of a plugin that is read.
const MAX_FILE: u64 = 32 << 20;

/// Where a plugin can take part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Hook {
    /// Before a request leaves.
    Request,
    /// When its answer is in.
    Response,
    /// A document was opened.
    Page,
    /// Before the agent acts.
    Action,
    /// The value of `secret://PLUGIN/NAME`.
    Secret,
    /// The session ends.
    End,
    /// Not an event: it gives tools.
    Tool,
}

/// `plugin.json`.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: String,
    #[serde(default, rename = "description")]
    _description: String,
    /// The module, for plugins that take part by code.
    #[serde(default)]
    script: Option<String>,
    /// Where it takes part: it is started for these only.
    #[serde(default)]
    hooks: Vec<Hook>,
    /// Origins it may reach.
    #[serde(default)]
    hosts: Vec<String>,
    /// Environment variables whose values it gets.
    #[serde(default)]
    settings: Vec<String>,
    /// Lists in Adblock Plus syntax, by file name.
    #[serde(default)]
    rules: Vec<String>,
    /// Scripts that run in pages.
    #[serde(default, rename = "pageScripts")]
    page_scripts: Vec<PageScript>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PageScript {
    urls: Vec<Pattern>,
    file: String,
}

/// Addresses, as extensions of browsers write them: `https://*.example/shop/*`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Pattern {
    scheme: String,
    host: String,
    path: String,
}

impl TryFrom<String> for Pattern {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let help = || {
            format!(
                "{text:?} is no address pattern: write https://*.example/* or *://shop.example/cart*"
            )
        };
        let (scheme, rest) = text.split_once("://").ok_or_else(help)?;
        let (host, path) = rest.split_once('/').ok_or_else(help)?;
        let name = host.strip_prefix("*.").unwrap_or(host);
        let known = matches!(scheme, "*" | "http" | "https" | "ws" | "wss");
        if !known || name.is_empty() || (name.contains('*') && host != "*") {
            return Err(help());
        }
        Ok(Self {
            scheme: scheme.into(),
            host: host.to_ascii_lowercase(),
            path: format!("/{path}"),
        })
    }
}

impl From<Pattern> for String {
    fn from(p: Pattern) -> Self {
        format!("{}://{}{}", p.scheme, p.host, p.path)
    }
}

impl Pattern {
    /// Whether an address is one of these. `*` in the host stands for whole names only, so that
    /// no other site can look like the one that is meant.
    pub(crate) fn takes(&self, url: &str) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        let scheme = match self.scheme.as_str() {
            "*" => matches!(url.scheme(), "http" | "https" | "ws" | "wss"),
            own => own == url.scheme(),
        };
        let name = url.host_str().unwrap_or_default();
        let with_port = match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name.to_owned(),
        };
        let host = |own: &str| match own.strip_prefix("*.") {
            Some(site) => {
                let sub =
                    |n: &str| n == site || n.strip_suffix(site).is_some_and(|n| n.ends_with('.'));
                sub(name) || sub(&with_port)
            }
            None => own == "*" || own == name || own == with_port,
        };
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        scheme && host(&self.host) && glob(&self.path, path)
    }
}

/// `*` stands for any text.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// What a handler wants to see. An empty list stands for all.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Filter {
    urls: Vec<Pattern>,
    types: Vec<String>,
    content_types: Vec<String>,
    actions: Vec<String>,
}

impl Filter {
    fn takes(&self, seen: &Seen<'_>) -> bool {
        let word = |all: &[String], one: Option<&str>| {
            all.is_empty() || one.is_none_or(|one| all.iter().any(|w| w == one))
        };
        word(&self.types, seen.kind)
            && word(&self.actions, seen.action)
            && (self.content_types.is_empty()
                || seen.content_type.is_none_or(|t| {
                    self.content_types
                        .iter()
                        .any(|own| match own.strip_suffix('*') {
                            Some(start) => t.starts_with(start),
                            None => t == own,
                        })
                }))
            && (self.urls.is_empty()
                || seen
                    .url
                    .is_none_or(|url| self.urls.iter().any(|p| p.takes(url))))
    }
}

/// What a filter is asked about; what is not known yet is left out.
#[derive(Default, Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub(crate) url: Option<&'a str>,
    /// What a request is for (`document`, `image`, `fetch`).
    pub(crate) kind: Option<&'a str>,
    pub(crate) content_type: Option<&'a str>,
    pub(crate) action: Option<&'a str>,
}

#[derive(Debug, serde::Deserialize)]
struct Handler {
    event: Hook,
    filter: Filter,
}

/// What the module registered.
#[derive(Debug, Default, serde::Deserialize)]
struct Gives {
    handlers: Vec<Handler>,
    tools: Vec<Value>,
}

/// What a handler said.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Said {
    Value(Value),
    Response(Head),
}

/// The start of an answer that a handler made; its body is beside it.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct Head {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    #[serde(skip)]
    pub(crate) body: Vec<u8>,
}

/// A plugin of the operator.
pub(crate) struct Plugin {
    manifest: Manifest,
    dir: PathBuf,
    settings: Vec<(String, String)>,
    /// Its process, started when it is first needed.
    running: RefCell<Option<Running>>,
}

struct Running {
    sandbox: Sandbox<Reach>,
    tab: u32,
    desk: Rc<RefCell<Desk>>,
    gives: Rc<Gives>,
    log: Vec<String>,
    /// An event has no answer: one that comes late must not pass for that of the next.
    stuck: bool,
}

/// What passes between the host and the page of a plugin.
#[derive(Default)]
struct Desk {
    event: Vec<u8>,
    body: Vec<u8>,
    answer: Option<Vec<u8>>,
    answer_body: Vec<u8>,
}

impl std::fmt::Debug for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugin")
            .field("name", &self.manifest.name)
            .finish_non_exhaustive()
    }
}

/// A plain word: a file name, or the name of a tool.
fn is_word(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Plugin {
    /// Reads `plugin.json` of `dir` and the settings it names.
    pub(crate) fn load(dir: &Path) -> Result<Self, String> {
        let file = dir.join("plugin.json");
        let wrong = |why: String| format!("{}: {why}", file.display());
        let text = std::fs::read_to_string(&file).map_err(|e| wrong(e.to_string()))?;
        let manifest: Manifest = serde_json::from_str(&text).map_err(|e| wrong(e.to_string()))?;
        manifest.check().map_err(wrong)?;
        let mut settings = Vec::new();
        for var in &manifest.settings {
            let value = std::env::var(var).map_err(|_| {
                format!(
                    "the plugin {} needs the environment variable {var}",
                    manifest.name
                )
            })?;
            settings.push((var.clone(), value));
        }
        Ok(Self {
            manifest,
            dir: dir.to_path_buf(),
            settings,
            running: RefCell::default(),
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.manifest.name
    }

    pub(crate) fn has(&self, hook: Hook) -> bool {
        self.manifest.hooks.contains(&hook)
    }

    /// Its lists of rules for requests.
    pub(crate) fn rules(&self) -> Vec<PathBuf> {
        let rules = self.manifest.rules.iter();
        rules.map(|f| self.dir.join(f)).collect()
    }

    /// Its scripts for pages.
    pub(crate) fn page_scripts(&self) -> Result<Vec<pageon_env::PageScript>, String> {
        let scripts = self.manifest.page_scripts.iter();
        scripts
            .map(|s| {
                let source = String::from_utf8(read(&self.dir, &s.file)?)
                    .map_err(|_| format!("{}: not UTF-8", s.file))?;
                Ok(pageon_env::PageScript {
                    id: format!("{}-{}", self.name(), s.file),
                    urls: s.urls.iter().cloned().map(String::from).collect(),
                    source,
                })
            })
            .collect()
    }

    /// The handlers of an event whose filter takes what is `seen`, by number.
    pub(crate) fn handlers(&self, hook: Hook, seen: &Seen<'_>) -> Result<Vec<usize>, String> {
        if !self.has(hook) {
            return Ok(Vec::new());
        }
        let gives = self.gives()?;
        let all = gives.handlers.iter().enumerate();
        Ok(all
            .filter(|(_, h)| h.event == hook && h.filter.takes(seen))
            .map(|(n, _)| n)
            .collect())
    }

    /// Asks a handler. `answer`: the answer of the network, for `response`.
    pub(crate) fn ask(
        &self,
        handler: usize,
        input: Value,
        answer: Option<&Response>,
    ) -> Result<Said, String> {
        let mut event = json!({"handler": handler, "args": [input]});
        let mut body = Vec::new();
        if let Some(r) = answer {
            let headers = r.headers.iter().filter(|(k, _)| k != "set-cookie");
            let headers: Vec<_> = headers.collect();
            event["response"] = json!({"status": r.status, "headers": headers});
            body.clone_from(&r.body);
        }
        self.with(|r| r.run(&event, body))
    }

    /// Its tools, as `tools/list` shows them: their names begin with its own.
    pub(crate) fn tools(&self) -> Result<Vec<Value>, String> {
        if !self.has(Hook::Tool) {
            return Ok(Vec::new());
        }
        let gives = self.gives()?;
        let tools = gives.tools.iter().map(|t| {
            let schema = match &t["inputSchema"] {
                Value::Object(_) => t["inputSchema"].clone(),
                _ => json!({"type": "object"}),
            };
            json!({
                "name": format!("{}_{}", self.name(), t["name"].as_str().unwrap_or_default()),
                "description": self.told(t["description"].as_str().unwrap_or_default()),
                "inputSchema": schema,
            })
        });
        Ok(tools.collect())
    }

    /// Runs one of its tools: its answer as text.
    pub(crate) fn tool(&self, name: &str, input: &Value) -> Result<String, String> {
        let gives = self.gives()?;
        let n = gives.tools.iter().position(|t| t["name"] == name);
        let n = n.ok_or_else(|| format!("the plugin {} has no tool {name}", self.name()))?;
        let event = json!({"tool": n, "args": [input]});
        Ok(self.told(&match self.with(|r| r.run(&event, Vec::new()))? {
            Said::Value(Value::String(s)) => s,
            Said::Value(v) => v.to_string(),
            Said::Response(r) => String::from_utf8_lossy(&r.body).into_owned(),
        }))
    }

    /// The hooks that have a handler, and its tools: what `pageon plugin check` shows.
    pub(crate) fn summary(&self) -> Result<String, String> {
        let mut lines = vec![format!("{}: ok", self.name())];
        if self.manifest.script.is_some() {
            let gives = self.gives()?;
            for h in &gives.handlers {
                lines.push(format!("  on {}", format!("{:?}", h.event).to_lowercase()));
            }
            for t in self.tools()? {
                lines.push(format!("  tool {}", t["name"].as_str().unwrap_or_default()));
            }
        }
        for host in &self.manifest.hosts {
            lines.push(format!("  reaches {host}"));
        }
        for file in &self.manifest.rules {
            lines.push(format!("  rules {file}"));
        }
        for s in self.page_scripts()? {
            lines.push(format!("  runs {} on {}", s.id, s.urls.join(", ")));
        }
        Ok(lines.join("\n"))
    }

    /// Text of the plugin for others: the values of its settings are replaced by their names.
    pub(crate) fn told(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (var, value) in &self.settings {
            crate::secrets::hide(&mut text, value, var);
        }
        text
    }

    pub(crate) fn failed(&self, why: &str) -> String {
        format!("the plugin {} failed: {}", self.name(), self.told(why))
    }

    fn gives(&self) -> Result<Rc<Gives>, String> {
        self.with(|r| Ok(r.gives.clone()))
    }

    /// Runs `job` with its process, which is started when there is none or it has ended.
    fn with<T>(&self, job: impl FnOnce(&mut Running) -> Result<T, String>) -> Result<T, String> {
        // The step of the agent waits for the plugin, but it is not the page's time.
        pageon_env::off_the_clock(LIMIT + Duration::from_secs(5), || {
            let mut running = self.running.borrow_mut();
            if running
                .as_ref()
                .is_none_or(|r| r.sandbox.stop_report().is_some())
            {
                *running = Some(self.start()?);
            }
            let Some(r) = running.as_mut() else {
                return Err("it did not start".into());
            };
            let done = job(r);
            let answered = !r.stuck;
            // What it writes to its console is for its author.
            for text in r.log.drain(..) {
                eprintln!("[plugin {}] {}", self.name(), self.told(&text));
            }
            if !answered {
                *running = None;
            }
            done
        })
        .map_err(|why| self.failed(&why))
    }

    fn start(&self) -> Result<Running, String> {
        let script = self.manifest.script.as_deref().unwrap_or_default();
        let origin = format!("https://{}.plugin.invalid", self.name());
        let settings: serde_json::Map<String, Value> = self
            .settings
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        let desk = Rc::<RefCell<Desk>>::default();
        let host = Reach {
            page: include_str!("plugin.html").replace("main.js", script),
            settings: Value::Object(settings).to_string(),
            origin: origin.clone(),
            dir: self.dir.clone(),
            hosts: self.manifest.hosts.clone(),
            desk: desk.clone(),
            live: Live::default(),
        };
        let options = SandboxOptions {
            command_timeout: LIMIT + Duration::from_secs(5),
            ..SandboxOptions::default()
        };
        let mut sandbox = Sandbox::new(host, options).map_err(|e| e.to_string())?;
        sandbox.set_work_budget(LIMIT);
        let load = LoadOptions {
            // `Reach` lets it to its hosts only, which may be on this computer.
            allow_private_network: true,
            allow_files: false,
            settle_ms: u64::try_from(LIMIT.as_millis()).unwrap_or(u64::MAX),
            ..LoadOptions::default()
        };
        let (tab, opened) = sandbox.open_tab(&origin, load).map_err(|e| e.to_string())?;
        // A module that does not load says so here only.
        if let Some(e) = opened.errors.first() {
            let file = e.source.rsplit('/').next().unwrap_or_default();
            let file = if file.is_empty() { script } else { file };
            return Err(match e.line {
                // The message of a module that does not parse ends with its line.
                0 => format!("{file}: {}", e.message),
                line => format!("{file}:{line}: {}", e.message),
            });
        }
        let mut running = Running {
            sandbox,
            tab,
            desk,
            gives: Rc::default(),
            stuck: false,
            log: opened.console.iter().map(|(_, t)| t.clone()).collect(),
        };
        let Said::Value(gives) = running.run(&json!({}), Vec::new())? else {
            return Err("it did not start".into());
        };
        let gives: Gives = serde_json::from_value(gives).map_err(|e| format!("{script}: {e}"))?;
        self.check_gives(&gives)
            .map_err(|why| format!("{script}: {why}"))?;
        running.gives = Rc::new(gives);
        Ok(running)
    }

    /// The manifest tells the operator all that a plugin does: what it does not name is refused.
    fn check_gives(&self, gives: &Gives) -> Result<(), String> {
        let undeclared = |hook: Hook| {
            let hook = format!("{hook:?}").to_lowercase();
            format!("add {hook:?} to \"hooks\" in plugin.json to use it")
        };
        if let Some(h) = gives.handlers.iter().find(|h| !self.has(h.event)) {
            return Err(undeclared(h.event));
        }
        if !gives.tools.is_empty() && !self.has(Hook::Tool) {
            return Err(undeclared(Hook::Tool));
        }
        for t in &gives.tools {
            let name = t["name"].as_str().unwrap_or_default();
            if !is_word(name) || t["description"].as_str().is_none_or(str::is_empty) {
                return Err(format!(
                    "the tool {name:?} needs a name of letters, digits, - and _, and a description"
                ));
            }
        }
        Ok(())
    }
}

impl Manifest {
    fn check(&self) -> Result<(), String> {
        let name = &self.name;
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return Err(format!(
                "name {name:?}: at most 32 lower case letters and digits"
            ));
        }
        if self.rules.is_empty() && self.page_scripts.is_empty() && self.script.is_none() {
            return Err("give a script, rules or pageScripts".into());
        }
        if self.script.is_some() == self.hooks.is_empty() {
            return Err(
                "a script and \"hooks\" go together: name the events it handles, and \"tool\""
                    .into(),
            );
        }
        let scripts = self.page_scripts.iter().map(|s| &s.file);
        for file in self.rules.iter().chain(&self.script).chain(scripts) {
            if !is_word(file) {
                return Err(format!("{file:?}: name a file of the folder"));
            }
        }
        for host in &self.hosts {
            let url = url::Url::parse(host).map_err(|e| format!("host {host:?}: {e}"))?;
            let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if host.contains('*')
                || url.origin().ascii_serialization() != *host
                || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
            {
                return Err(format!(
                    "host {host:?}: write an origin with https, such as https://api.example"
                ));
            }
        }
        Ok(())
    }
}

impl Running {
    /// Gives the page an event and takes its answer.
    fn run(&mut self, event: &Value, body: Vec<u8>) -> Result<Said, String> {
        *self.desk.borrow_mut() = Desk {
            event: event.to_string().into_bytes(),
            body,
            ..Desk::default()
        };
        let action = Action::Tool {
            name: "run".into(),
            origin: None,
            input: json!({}),
        };
        let done = self.sandbox.act_tab(self.tab, action);
        if let Ok(out) = &done {
            self.log.extend(out.console.iter().map(|(_, t)| t.clone()));
        }
        let mut desk = self.desk.borrow_mut();
        let Some(answer) = desk.answer.take() else {
            self.stuck = true;
            let limit = LIMIT.as_secs();
            return Err(match done {
                Err(e) if self.sandbox.stop_report().is_some() => {
                    format!("no answer within {limit} s, or it ended ({e})")
                }
                _ => "no answer: it waits for what does not come".into(),
            });
        };
        let answer: Value = serde_json::from_slice(&answer).map_err(|e| e.to_string())?;
        if let Some(why) = answer["error"].as_str() {
            return Err(match answer["at"].as_str() {
                Some(at) if !at.is_empty() => format!("{at}: {why}"),
                _ => why.to_owned(),
            });
        }
        let mut said = serde_json::from_value(answer).map_err(|e| e.to_string())?;
        if let Said::Response(head) = &mut said {
            head.body = std::mem::take(&mut desk.answer_body);
        }
        Ok(said)
    }
}

/// What a plugin reaches: its folder, under its own origin, and its hosts.
struct Reach {
    page: String,
    settings: String,
    origin: String,
    dir: PathBuf,
    hosts: Vec<String>,
    desk: Rc<RefCell<Desk>>,
    live: Live,
}

impl Reach {
    fn own(&self, path: &str, req: &Request) -> Result<Response, NetError> {
        let mut desk = self.desk.borrow_mut();
        // No file has a `~` in its name.
        let (kind, body) = match (req.method.as_str(), path) {
            ("GET", "/") => ("text/html", self.page.clone().into_bytes()),
            ("GET", "/~settings") => ("application/json", self.settings.clone().into_bytes()),
            ("GET", "/~event") => ("application/json", desk.event.clone()),
            ("GET", "/~body") => ("application/octet-stream", std::mem::take(&mut desk.body)),
            ("POST", "/~body") => {
                desk.answer_body.clone_from(&req.body);
                ("text/plain", Vec::new())
            }
            ("POST", "/~answer") => {
                desk.answer = Some(req.body.clone());
                ("text/plain", Vec::new())
            }
            _ => {
                let file = path.trim_start_matches('/');
                // A plain name: no folder, no `..`, nothing hidden.
                if !is_word(file) {
                    return Err(NetError::Blocked(format!(
                        "{file:?} is no file of the plugin"
                    )));
                }
                let kind = match file.rsplit_once('.').map(|(_, e)| e) {
                    Some("js" | "mjs") => "text/javascript",
                    Some("json") => "application/json",
                    Some("wasm") => "application/wasm",
                    _ => "text/plain",
                };
                (kind, read(&self.dir, file).map_err(NetError::Io)?)
            }
        };
        let text = kind.starts_with("text/") || kind == "application/json";
        let charset = if text { "; charset=utf-8" } else { "" };
        Ok(Response {
            status: 200,
            headers: vec![
                ("content-type".into(), format!("{kind}{charset}")),
                ("cache-control".into(), "no-store".into()),
            ],
            body,
            cache: Default::default(),
        })
    }
}

/// A file of the folder itself: a link may not lead out of it.
fn read(dir: &Path, file: &str) -> Result<Vec<u8>, String> {
    let missing = |e: std::io::Error| format!("{file}: {e}");
    let dir = dir.canonicalize().map_err(missing)?;
    let path = dir.join(file).canonicalize().map_err(missing)?;
    let meta = std::fs::metadata(&path).map_err(missing)?;
    if !path.starts_with(&dir) || !meta.is_file() {
        return Err(format!("{file}: not a file of the plugin"));
    }
    if meta.len() > MAX_FILE {
        return Err(format!("{file}: larger than 32 MiB"));
    }
    std::fs::read(path).map_err(missing)
}

impl Env for Reach {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        let url = url::Url::parse(&req.url).map_err(|e| NetError::Blocked(e.to_string()))?;
        let origin = url.origin().ascii_serialization();
        if origin == self.origin {
            return self.own(url.path(), req);
        }
        if !self.hosts.contains(&origin) {
            return Err(NetError::Blocked(format!(
                "add {origin:?} to \"hosts\" in plugin.json to reach it"
            )));
        }
        // The manifest is the permission: a service need not know of plugins (CORS).
        let asks = req.method == "OPTIONS"
            && req
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("access-control-request-method"));
        let mut answer = if asks {
            Response {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
                cache: Default::default(),
            }
        } else {
            self.live.fetch(req)?
        };
        answer
            .headers
            .retain(|(k, _)| !k.starts_with("access-control-"));
        let mut allow = |name: &str, value: &str| {
            answer
                .headers
                .push((format!("access-control-{name}"), value.to_owned()));
        };
        allow("allow-origin", &self.origin);
        allow("allow-methods", "GET, POST, PUT, PATCH, DELETE");
        allow("allow-headers", "*, authorization");
        allow("expose-headers", "*");
        Ok(answer)
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.live.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.live.random_u64()
    }
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    #[test]
    fn a_pattern_takes_the_site_it_names() {
        for (pattern, url, takes) in [
            ("https://shop.example/*", "https://shop.example/a?b=c", true),
            ("https://shop.example/*", "http://shop.example/a", false),
            (
                "https://shop.example/*",
                "https://evil.test/https://shop.example/",
                false,
            ),
            (
                "https://shop.example/*",
                "https://shop.example.evil.test/",
                false,
            ),
            (
                "https://shop.example/*",
                "https://shop.example@evil.test/",
                false,
            ),
            ("*://*.example/cart*", "https://a.b.example/cart/1", true),
            ("*://*.example/cart*", "https://example/cart", true),
            ("*://*.example/cart*", "https://notexample/cart", false),
            ("*://*/*.mp3", "https://a.test/x.mp3", true),
            ("*://*/*.mp3", "https://a.test/x.mp3?y", false),
            ("*://*/a*b*c", "https://a.test/a-b-b-c", true),
            ("http://127.0.0.1:80/*", "http://127.0.0.1/x", false),
            ("http://127.0.0.1:8080/*", "http://127.0.0.1:8080/x", true),
            ("http://127.0.0.1/*", "http://127.0.0.1:8080/x", true),
        ] {
            let p = Pattern::try_from(pattern.to_owned());
            assert_eq!(p.map(|p| p.takes(url)), Ok(takes), "{pattern} {url}");
        }
        for wrong in [
            "",
            "shop.example",
            "https://shop.example",
            "https://sh*p.example/",
            "file:///*",
        ] {
            assert!(Pattern::try_from(wrong.to_owned()).is_err(), "{wrong}");
        }
    }
}
