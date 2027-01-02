//! Several tabs in one session.

use super::*;

/// What the server reads about the tabs, whatever a backend keeps in them.
pub(super) trait TabSet {
    fn current_id(&self) -> Option<u32>;
    fn count(&self) -> usize;
    /// The open tabs, the current one last.
    fn handles(&self) -> Vec<u32>;
    /// The open tab that step `n` opened, while a reset runs the steps again.
    fn opened_by(&self, n: usize) -> Option<u32>;
    /// The handle that the tab which opens next gets.
    fn upcoming(&self) -> u32;
}

/// The session's tabs: handles `t1`, `t2`, … in opening order, never reused; the most
/// recently used last, which is the current one.
pub(super) struct Tabs<T> {
    pub(super) list: Vec<(u32, T)>,
    pub(super) next: u32,
    /// The tab whose page opened a tab.
    pub(super) openers: std::collections::HashMap<u32, u32>,
    /// The handle of the tab that each step opened. A reset gives it back.
    pub(super) born: std::collections::BTreeMap<usize, u32>,
    /// The step that a reset runs again.
    pub(super) again: Option<usize>,
}

impl<T> Tabs<T> {
    pub(super) fn new() -> Self {
        Self {
            list: Vec::new(),
            next: 0,
            openers: Default::default(),
            born: Default::default(),
            again: None,
        }
    }

    pub(super) fn current(&self) -> Option<&T> {
        self.list.last().map(|(_, t)| t)
    }

    pub(super) fn current_mut(&mut self) -> Option<&mut T> {
        self.list.last_mut().map(|(_, t)| t)
    }

    pub(super) fn take_current(&mut self) -> Option<(u32, T)> {
        self.list.pop()
    }

    /// Names the tab that step `n` opened: `handle`, or the next.
    fn name(&mut self, n: Option<usize>, handle: Option<u32>) -> u32 {
        let h = handle.unwrap_or_else(|| self.upcoming());
        self.next = self.next.max(h);
        if self.again.is_none() {
            self.born.extend(n.map(|n| (n, h)));
        }
        h
    }

    /// Adds the tab that step `n` opened as the current one, under `handle` or the next new handle.
    pub(super) fn put(&mut self, n: Option<usize>, handle: Option<u32>, t: T) {
        let h = self.name(n, handle);
        self.list.push((h, t));
    }

    /// Adds the tab of a popup behind the current one, whose page opened it.
    pub(super) fn put_behind(&mut self, n: Option<usize>, t: T) -> u32 {
        let h = self.name(n, None);
        if let Some(opener) = self.current_id() {
            self.openers.insert(h, opener);
        }
        let at = self.list.len().saturating_sub(1);
        self.list.insert(at, (h, t));
        h
    }

    /// Takes the current tab, whose page closed it; the tab that opened it becomes current.
    pub(super) fn take_closed(&mut self) -> Option<T> {
        let (h, t) = self.list.pop()?;
        if let Some(opener) = self.openers.remove(&h) {
            self.select(opener);
        }
        Some(t)
    }

    /// Whether `action` reads a download, which takes a tab of its own.
    pub(super) fn reads(&self, action: &Action) -> Result<bool, ActionError> {
        let reads = action.reads_download();
        if reads && self.list.len() >= MAX_TABS {
            return Err(ActionError::Unsupported(format!(
                "{MAX_TABS} tabs are open, the most a session holds; close one first"
            )));
        }
        Ok(reads)
    }

    /// Goes to the tab of the download the agent reads, if it opened.
    pub(super) fn read(
        &mut self,
        reads: bool,
        opened: Result<(), LoadError>,
        o: &Outcome,
    ) -> Result<(), ActionError> {
        if reads {
            opened.map_err(ActionError::Navigation)?;
            if let Some(h) = o.opened.as_ref().and_then(OpenedTab::handle) {
                self.select(h);
            }
        }
        Ok(())
    }

    pub(super) fn select(&mut self, h: u32) -> bool {
        let Some(i) = self.list.iter().position(|(x, _)| *x == h) else {
            return false;
        };
        let t = self.list.remove(i);
        self.list.push(t);
        true
    }

    pub(super) fn remove(&mut self, h: u32) -> Option<T> {
        let i = self.list.iter().position(|(x, _)| *x == h)?;
        Some(self.list.remove(i).1)
    }

    pub(super) fn in_order(&self) -> Vec<(u32, &T)> {
        let mut v: Vec<_> = self.list.iter().map(|(h, t)| (*h, t)).collect();
        v.sort_by_key(|(h, _)| *h);
        v
    }

    /// Takes every tab out for a reset, which gives those it opens again their handles.
    pub(super) fn set_aside(&mut self) -> Self {
        let empty = Self {
            next: self.next,
            born: self.born.clone(),
            ..Self::new()
        };
        std::mem::replace(self, empty)
    }
}

impl<T> TabSet for Tabs<T> {
    fn current_id(&self) -> Option<u32> {
        self.list.last().map(|(h, _)| *h)
    }

    fn count(&self) -> usize {
        self.list.len()
    }

    fn handles(&self) -> Vec<u32> {
        self.list.iter().map(|(h, _)| *h).collect()
    }

    fn opened_by(&self, n: usize) -> Option<u32> {
        let h = self.born.get(&n)?;
        // A later step may have put another page in its place.
        let until = self.again.unwrap_or(usize::MAX).max(n);
        let replaced = self.born.range(n..=until).skip(1).any(|(_, x)| x == h);
        (!replaced && self.list.iter().any(|(x, _)| x == h)).then_some(*h)
    }

    fn upcoming(&self) -> u32 {
        let again = self.again.and_then(|n| self.born.get(&n));
        again.copied().unwrap_or(self.next + 1)
    }
}

/// Most tabs a session holds (each holds a page in memory).
pub(super) const MAX_TABS: usize = 8;

/// The last file of an outcome that can be read and was not opened.
fn unread(outcome: &Value) -> Option<usize> {
    let d = outcome["downloads"].as_array()?.last()?;
    let text = |k: &str| d[k].as_str().unwrap_or_default().to_string();
    let file = crate::Download {
        handle: text("handle"),
        url: String::new(),
        filename: text("filename"),
        content_type: text("content_type"),
        bytes: Vec::new(),
        path: None,
    };
    let n = file.handle.strip_prefix("download:")?.parse().ok()?;
    (outcome["opened"].is_null() && file.is_document()).then_some(n)
}

/// Adds `structuredContent.tab` (the current tab), the tab line while several tabs are open,
/// and how to open reported popups.
pub(super) fn tagged(surface: Surface, b: &dyn Backend, mut result: Value) -> Value {
    // Session totals are independent of tab selection.
    if result["structuredContent"]["usage"].is_object() {
        return result;
    }
    let Some(i) = result["content"]
        .as_array()
        .and_then(|c| c.iter().position(|x| x["type"] == "text"))
    else {
        return result;
    };
    let mut text = result["content"][i]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let outcome = &result["structuredContent"]["outcome"];
    if outcome["status"] == "unknown"
        && let Some(ms) = outcome["due_ms"].as_u64()
    {
        text.push_str(&format!(
            "\nwait for the pending timer with {}",
            Fix::Wait(ms).render(surface)
        ));
    }
    if let Some(h) = outcome["opened"]["tab"].as_str().and_then(tab_handle) {
        text.push_str(&if b.tabs().current_id() == Some(h) {
            format!("\nit opened as tab t{h}; the page before stays open in its own tab")
        } else {
            format!("\n{}", Fix::SelectTab(h).render(surface))
        });
    }
    if let Some(n) = unread(outcome) {
        text.push_str(&format!("\n{}", Fix::Read(n).render(surface)));
    }
    if let Some(url) = outcome["popups"][0].as_str() {
        // Only JSON can safely embed a page-provided URL in a tool call.
        if surface == Surface::Mcp {
            text.push_str(&format!(
                "\nopen a popup as a tab with browser_tabs {{\"action\": \"new\", \"url\": {}}}",
                json!(url)
            ));
        } else {
            text.push_str(&format!("\n{}", Fix::NewTab.render(surface)));
        }
    }
    if let Some(h) = b.tabs().current_id() {
        if b.tabs().count() > 1 {
            let ends_with_step = text
                .rsplit('\n')
                .next()
                .is_some_and(|l| l.starts_with("step "));
            text.push_str(&if ends_with_step {
                format!(" · tab t{h}")
            } else {
                format!("\ntab t{h}")
            });
        }
        if result["structuredContent"].is_object() {
            result["structuredContent"]["tab"] = json!(format!("t{h}"));
        }
    }
    result["content"][i]["text"] = json!(text);
    result
}

/// A failed load never replaces the current tab. A broken sandbox may have lost it.
/// Loads `url` in the current tab, as its next step: `back` returns to the page before. A tab
/// is opened when there is none, or when its process has ended.
pub(super) fn visit(b: &mut dyn Backend, url: &str) -> Result<Outcome, LoadError> {
    if !b.has_tab() || b.stop_report().is_some() {
        return b.open(url);
    }
    match b.act(Action::Goto(url.into())) {
        Ok(mut o) => {
            // The agent wants to see what is there: a file that came instead of a page is read.
            let file = o.downloads.last().filter(|d| d.is_document());
            let file = file
                .filter(|_| o.navigated.is_none())
                .map(|d| d.handle.clone());
            if let Some(read) = file.and_then(|f| b.act(Action::Goto(f)).ok()) {
                o = o.then(read);
            }
            o.action = format!("open {url}");
            Ok(o)
        }
        Err(ActionError::Navigation(e)) => Err(e),
        Err(e) => Err(LoadError::Sandbox(e.to_string())),
    }
}

pub(super) fn open_error(surface: Surface, b: &dyn Backend, error: LoadError) -> Value {
    let message = if b.has_tab() && !matches!(error, LoadError::Sandbox(_)) {
        format!("{error}. The page is unchanged")
    } else {
        error.to_string()
    };
    tool_error("navigation", message, error.guidance_for(surface))
}

/// The number of a tab handle (`t2`).
pub(super) fn tab_handle(t: &str) -> Option<u32> {
    t.strip_prefix('t')?.parse().ok()
}

/// `browser_tabs`: list, new, select, close or inspect session usage.
pub(super) fn tabs_tool(surface: Surface, b: &mut dyn Backend, args: &Value) -> Reply {
    let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    let need = |k: &str| {
        arg(k).ok_or_else(|| {
            (
                -32602,
                format!("browser_tabs: missing string argument {k:?}"),
            )
        })
    };
    let unknown = |b: &mut dyn Backend, t: &str| {
        let open: Vec<String> = b.list().iter().map(|(h, _, _)| format!("t{h}")).collect();
        tool_error(
            "unknown_tab",
            format!("no tab {t:?} is open"),
            if open.is_empty() {
                format!("no tabs are open. {}", Fix::Open.render(surface))
            } else {
                format!("open tabs: {}", open.join(", "))
            },
        )
    };
    Ok(match need("action")?.as_str() {
        "usage" => {
            if args.as_object().is_none_or(|o| o.len() != 1) {
                return Err((-32602, "Session usage takes only action".into()));
            }
            let usage = b.usage();
            let text = match usage {
                crate::Usage::Active(t) => {
                    let of = |a: crate::Allowance| match a.limit {
                        Some(limit) => format!("{}/{limit}", a.used),
                        None => a.used.to_string(),
                    };
                    format!(
                        "active · requests {} · payload {} B · sockets {} B",
                        of(t.requests),
                        of(t.payload_bytes),
                        t.socket_bytes
                    )
                }
                crate::Usage::Stopped { sandbox_stop, .. } => {
                    format!("stopped · {}", json!(sandbox_stop))
                }
                crate::Usage::Unavailable => "usage unavailable".into(),
            };
            let snapshot = json!(usage);
            text_result(text, json!({"usage":snapshot}))
        }
        "list" => tab_list(surface, b, String::new()),
        "new" => {
            let url = need("url")?;
            if b.tabs().count() >= MAX_TABS {
                return Ok(tool_error(
                    "too_many_tabs",
                    format!("{MAX_TABS} tabs are open, the most a session holds"),
                    Fix::CloseTab.render(surface),
                ));
            }
            match crate::load::resolve_input(&url, b.allow_files())
                .and_then(|target| b.new_tab(&target))
            {
                Ok(o) => {
                    let obs = b.observe(false).unwrap_or_else(|e| e);
                    stepped(
                        b,
                        text_result(
                            format!("{o}\n\n{obs}"),
                            json!({"outcome": o, "observation": obs}),
                        ),
                    )
                }
                Err(e) => open_error(surface, b, e),
            }
        }
        "select" => {
            let t = need("tab")?;
            match tab_handle(&t) {
                Some(h) if b.select(h) => {
                    let obs = b.observe(false).unwrap_or_else(|e| e);
                    text_result(obs.clone(), json!({"observation": obs}))
                }
                _ => unknown(b, &t),
            }
        }
        "close" => {
            let t = match arg("tab") {
                Some(t) => t,
                None => match b.tabs().current_id() {
                    Some(h) => format!("t{h}"),
                    None => {
                        return Ok(tool_error("no_page", no_page(), Fix::Open.render(surface)));
                    }
                },
            };
            match tab_handle(&t) {
                Some(h) if b.close(h) => tab_list(surface, b, format!("closed {t}\n")),
                _ => unknown(b, &t),
            }
        }
        other => {
            return Err((
                -32602,
                format!(
                    "browser_tabs: unknown action {other:?}; use list, new, select, close or usage"
                ),
            ));
        }
    })
}

/// The open tabs, one line each, the current one marked.
pub(super) fn tab_list(surface: Surface, b: &mut dyn Backend, head: String) -> Value {
    let current = b.tabs().current_id();
    let tabs = b.list();
    let mut text = head;
    if tabs.is_empty() {
        text.push_str(&format!("no tabs are open. {}", Fix::Open.render(surface)));
    }
    let lines: Vec<String> = tabs
        .iter()
        .map(|(h, url, title)| {
            let mark = if Some(*h) == current {
                " (current)"
            } else {
                ""
            };
            format!(
                "t{h} {} {}{mark}",
                pageon_agent::quote::quote(title),
                pageon_env::redact_params(&pageon_agent::quote::address(url))
            )
        })
        .collect();
    text.push_str(&lines.join("\n"));
    let list = tab_fields(b);
    text_result(text, json!({"tabs": list}))
}

/// The open tabs as fields.
pub(super) fn tab_fields(b: &mut dyn Backend) -> Value {
    let current = b.tabs().current_id();
    b.list()
        .iter()
        .map(|(h, url, title)| json!({"id": format!("t{h}"), "title": title, "url": pageon_env::redact_params(url), "current": Some(*h) == current}))
        .collect()
}
