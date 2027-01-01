//! Tools that a page declares (WebMCP).

use super::*;

/// The longest description of a page tool the agent reads: what the WebMCP draft recommends.
pub(super) const MAX_TOOL_TEXT: usize = 750;

/// A schema name or type as the agent sees it: a plain identifier as is, anything else quoted
/// and clipped (page data cannot pass as view syntax).
pub(super) fn schema_word(s: &str) -> String {
    let plain = !s.is_empty()
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if plain {
        s.to_string()
    } else {
        pageon_agent::quote::quote(&pageon_agent::quote::clip(s, 40))
    }
}

/// A tool's parameters from its `inputSchema`: `from: string, date?: string`.
pub(super) fn params(schema: Option<&str>) -> String {
    let Some(v) = schema.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()) else {
        return String::new();
    };
    let required: Vec<&str> = v["required"]
        .as_array()
        .map(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    let Some(props) = v["properties"].as_object() else {
        return String::new();
    };
    // Required parameters first, in their declared order; then the optional ones.
    let mut names: Vec<&str> = required
        .iter()
        .copied()
        .filter(|r| props.contains_key(*r))
        .collect();
    names.extend(
        props
            .keys()
            .map(String::as_str)
            .filter(|k| !required.contains(k)),
    );
    let more = names.len().saturating_sub(MAX_PARAMS);
    let mut shown: Vec<String> = names
        .into_iter()
        .take(MAX_PARAMS)
        .map(|k| {
            let ty = props[k]["type"].as_str().unwrap_or("any");
            let opt = if required.contains(&k) { "" } else { "?" };
            format!("{}{opt}: {}", schema_word(k), schema_word(ty))
        })
        .collect();
    if more > 0 {
        shown.push(format!("{more} more"));
    }
    shown.join(", ")
}

/// `s` cut at `max` characters, saying so.
pub(super) fn cut_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push_str(&format!(" … [cut at {max} characters]"));
    t
}

/// Most page tools that a view describes. Chrome's own check warns from this number on, and
/// models choose worse from longer lists.
const MAX_TOOLS: usize = 40;
/// Most characters of all tool lines of a view together.
const MAX_TOOL_LINES: usize = 16 << 10;
/// Most parameters of a tool that its line names.
const MAX_PARAMS: usize = 20;
/// Most characters of a list of names.
const MAX_NAMES: usize = 1 << 10;

/// A tool of the page as the agent reads it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ToolLine {
    name: String,
    origin: String,
    text: String,
}

impl ToolLine {
    fn same_tool(&self, other: &Self) -> bool {
        self.name == other.name && self.origin == other.origin
    }
}

/// The lines of `tools`, as many as fit; the others by name.
fn describe(tools: &[&ToolLine]) -> Vec<String> {
    let mut out = Vec::new();
    let mut size = 0;
    for t in tools.iter().take(MAX_TOOLS) {
        size += t.text.chars().count();
        if size > MAX_TOOL_LINES {
            break;
        }
        out.push(t.text.clone());
    }
    let rest = &tools[out.len()..];
    if !rest.is_empty() {
        out.push(format!(
            "tools not described: {} (find \"WORDS\" describes those that match)",
            names(rest)
        ));
    }
    out
}

/// The quoted names of `tools`, as many as fit, and how many more there are.
fn names(tools: &[&ToolLine]) -> String {
    let mut out = String::new();
    for (i, t) in tools.iter().enumerate() {
        let name = pageon_agent::quote::quote(&t.name);
        if out.len() + name.len() > MAX_NAMES {
            out.push_str(&format!(" and {} more", tools.len() - i));
            break;
        }
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&name);
    }
    out
}

/// What the agent reads of the page's tools `now`, when it last read `before`: all of them the
/// first time, then what is new, changed or gone.
pub(super) fn tool_news(before: Option<&[ToolLine]>, now: &[ToolLine]) -> Vec<String> {
    let old = before.unwrap_or_default();
    if now.is_empty() && !old.is_empty() {
        return vec!["tools: none (the page unregistered them)".into()];
    }
    let new: Vec<&ToolLine> = now.iter().filter(|t| !old.contains(t)).collect();
    let mut out = describe(&new);
    let is_gone = |t: &&ToolLine| !now.iter().any(|n| n.same_tool(t));
    let gone: Vec<&ToolLine> = old.iter().filter(is_gone).collect();
    if !gone.is_empty() {
        out.push(format!("tools gone: {}", names(&gone)));
    }
    out
}

/// The tools that have each word of `query` in their line, as many as `limit`.
pub(super) fn tools_with(tools: &[ToolLine], query: &str, limit: usize) -> Vec<String> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let has = |t: &&ToolLine| {
        let text = t.text.to_lowercase();
        !words.is_empty() && words.iter().all(|w| text.contains(w))
    };
    describe(&tools.iter().filter(has).take(limit).collect::<Vec<_>>())
}

impl<'s, E: Env> Tab<'s, E> {
    /// The page's tools as an agent reads them: quoted name and description, parameters,
    /// provenance and hints.
    pub(super) fn tool_lines(&mut self) -> Vec<ToolLine> {
        let q = pageon_agent::quote::quote;
        let line = |t: pageon_js::ToolInfo| {
            // Cut short, a description could lose the limit it states.
            let long = t.description.chars().count();
            let description = if long > MAX_TOOL_TEXT {
                format!("(description withheld: {long} characters, at most {MAX_TOOL_TEXT})")
            } else {
                q(&t.description)
            };
            let mut text = format!(
                "tool {} {} ({}) origin {} script {}",
                q(&t.name),
                description,
                params(t.input_schema.as_deref()),
                t.origin,
                pageon_agent::quote::clip(&t.script, 200)
            );
            for (on, mark) in [
                (t.third_party, "third-party frame"),
                (t.consequential, "consequential"),
                (t.autosubmit, "submits itself"),
                (t.read_only, "read-only"),
                (t.debugging, "debugging"),
            ] {
                if on {
                    text.push(' ');
                    text.push_str(mark);
                }
            }
            ToolLine {
                name: t.name,
                origin: t.origin,
                text,
            }
        };
        self.tools().into_iter().map(|(_, t)| line(t)).collect()
    }

    /// The page's tools in every frame (WebMCP): `(frame, tool)`, the top-level
    /// document first.
    pub(crate) fn tools(&mut self) -> Vec<(usize, pageon_js::ToolInfo)> {
        let mut out = Vec::new();
        for frame in 0..self.frames_meta().len() {
            let Ok(live) = self.live(frame) else { continue };
            let tools = live.engine.borrow().tools(live.realm);
            out.extend(tools.into_iter().map(|t| (frame, t)));
        }
        out
    }

    /// Calls a page tool: `execute(input, {signal})`, settled like any action; the result is
    /// JSON text (page data).
    pub(super) fn call_tool(
        &mut self,
        name: &str,
        origin: Option<&str>,
        input: &serde_json::Value,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        if !input.is_object() {
            return Err(ActionError::Tool(format!(
                "the input of {name} must be a JSON object, not {input}"
            )));
        }
        let found = self
            .tools()
            .into_iter()
            .find(|(_, t)| t.name == name && origin.is_none_or(|o| t.origin == o));
        let Some((frame, tool)) = found else {
            return Err(ActionError::Tool(format!(
                "no tool {} on the page{}",
                pageon_agent::quote::quote(name),
                origin.map(|o| format!(" from {o}")).unwrap_or_default()
            )));
        };
        // A form that submits itself for an agent is a write nobody reviewed: consequential.
        let consequential = tool.consequential || tool.autosubmit;
        {
            let net = self.session.net().clone();
            let mut n = net.borrow_mut();
            n.labels = vec![format!("tool:{name}")];
            if consequential {
                n.labels.push("consequential".into());
            }
        }
        out.consequential = consequential;
        if let Some(form) = tool.form {
            out.tool_origin = Some(tool.origin.clone());
            let r = self.call_form_tool(frame, &tool, form, input, out);
            self.session.net().borrow_mut().labels.clear();
            return r;
        }
        out.tool_origin = Some(tool.origin.clone());
        let live = self.live(frame)?;
        let errors = self.frame_errors(frame);
        // The registration resolved above, by id: one replaced under its name since is not
        // run with input meant for the old one.
        let called = live
            .engine
            .borrow_mut()
            .call_tool(live.realm, tool.id, input);
        let settled = self.after(frame, &live, errors, out);
        self.session.net().borrow_mut().labels.clear();
        let handle = called.map_err(|t| ActionError::Tool(page_text(&t.text)))?;
        settled?;
        if out.navigated.is_some() {
            out.tool_result = Some("null".into());
            return Ok(());
        }
        // A call still running when its window ends is abandoned: its signal aborts and
        // `toolcancel` fires, as when any caller abandons a call.
        let pending = matches!(
            live.engine.borrow_mut().promise_state(live.realm, handle),
            pageon_js::PromiseState::Pending
        );
        live.engine.borrow_mut().end_tool_call(live.realm, !pending);
        if pending {
            refresh(&mut self.doc);
        }
        self.tool_value(&live, handle, name, out)
    }

    /// Calls a form tool (WebMCP's declarative API): fills its fields as typing, selecting
    /// and clicking do, fires `toolactivated`, then submits it if it says `toolautosubmit`.
    /// The result is the page's `respondWith` answer, the JSON-LD of the page the submission
    /// loaded, or, for a form the agent must submit itself, its submit button.
    pub(super) fn call_form_tool(
        &mut self,
        frame: usize,
        tool: &pageon_js::ToolInfo,
        form: NodeId,
        input: &serde_json::Value,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let name = tool.name.as_str();
        let live = self.live(frame)?;
        let errors = self.frame_errors(frame);
        let params = live.engine.borrow().tool_parameters(live.realm, form);
        let fail = |m: String| ActionError::Tool(format!("{name}: {m}"));
        for (key, value) in input.as_object().into_iter().flatten() {
            let Some(&(_, node)) = params.iter().find(|(n, _)| n == key) else {
                let known: Vec<&str> = params.iter().map(|(n, _)| n.as_str()).collect();
                return Err(fail(format!(
                    "no parameter {key:?} (it has {})",
                    known.join(", ")
                )));
            };
            let (tag, ty) = {
                let dom = live.dom.borrow();
                let n = dom.get(node);
                (
                    n.and_then(|x| x.local_name().map(str::to_string))
                        .unwrap_or_default(),
                    n.and_then(|x| x.attr("type"))
                        .unwrap_or("text")
                        .to_ascii_lowercase(),
                )
            };
            let text = |v: &serde_json::Value| match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            match (tag.as_str(), ty.as_str()) {
                ("select", _) => {
                    let values: Vec<String> = match value {
                        serde_json::Value::Array(a) => a.iter().map(text).collect(),
                        v => vec![text(v)],
                    };
                    let done = live.engine.borrow_mut().select(live.realm, node, &values);
                    match done {
                        Ok(()) => {}
                        Err(pageon_js::NotSelected::Missing(m)) => {
                            return Err(fail(format!("{key}: no option {}", m.join(", "))));
                        }
                        Err(pageon_js::NotSelected::Disabled(o)) => {
                            return Err(fail(format!("{key}: the option {o} is disabled")));
                        }
                        Err(pageon_js::NotSelected::Several(o, values)) => {
                            let values = values.join(", ");
                            return Err(fail(format!(
                                "{key}: several options are {o}; give a value: {values}"
                            )));
                        }
                    }
                }
                ("input", "checkbox") => {
                    let want = value
                        .as_bool()
                        .ok_or_else(|| fail(format!("{key} takes true or false")))?;
                    let mut engine = live.engine.borrow_mut();
                    if engine.checked(live.realm, node) != want {
                        engine.click(live.realm, node, None);
                    }
                }
                ("input", "radio") => {
                    let want = text(value);
                    let radio = {
                        let dom = live.dom.borrow();
                        dom.traverse(form).find_map(|e| match e {
                            pageon_dom::Edge::Enter(r) => dom.get(r).and_then(|x| {
                                (x.is_html("input")
                                    && x.attr("type")
                                        .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                                    && x.attr("name") == Some(key.as_str())
                                    && x.attr("value").unwrap_or("on") == want)
                                    .then_some(r)
                            }),
                            pageon_dom::Edge::Leave(_) => None,
                        })
                    };
                    let r = radio.ok_or_else(|| fail(format!("{key}: no choice {want:?}")))?;
                    live.engine.borrow_mut().click(live.realm, r, None);
                }
                _ => self.enter_value(frame, &live, node, &text(value), out)?,
            }
        }
        live.engine.borrow_mut().tool_activated(live.realm, name);
        if !tool.autosubmit {
            self.after(frame, &live, errors, out)?;
            let button = live.engine.borrow_mut().default_button(live.realm, form);
            let submit = button.and_then(|b| {
                self.episode.ref_of(
                    &format!("F{frame}"),
                    self.frame_document(frame)?.nav,
                    crate::capture::backend(frame, b),
                )
            });
            out.tool_result =
                Some(serde_json::json!({"filled": true, "submit": submit}).to_string());
            return Ok(());
        }
        let answer = live.engine.borrow_mut().agent_submit(live.realm, form);
        self.after(frame, &live, errors, out)?;
        if !out.invalid.is_empty() {
            return Ok(());
        }
        match answer {
            Some(h) if out.navigated.is_none() => self.tool_value(&live, h, name, out),
            _ => {
                out.tool_result = Some(if out.navigated.is_some() {
                    self.json_ld().unwrap_or_else(|| "null".into())
                } else {
                    "null".into()
                });
                Ok(())
            }
        }
    }

    /// Puts text into a field as the agent's `type` does: a `secret://` handle is filled at
    /// once with the secret for the field's origin; anything else is typed.
    pub(super) fn enter_value(
        &mut self,
        frame: usize,
        live: &Rc<LiveDoc>,
        node: NodeId,
        text: &str,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        Self::admit_entry(live, &mut live.engine.borrow_mut(), Some(node), text, false)?;
        match text.strip_prefix("secret://") {
            Some(name) => {
                let origin = self.frame_origin(frame);
                let v = self
                    .session
                    .env()
                    .secret(name, &origin)
                    .map_err(|e| ActionError::Secret(e.to_string()))?;
                self.session.keep_secret(v.clone(), text.to_string());
                live.engine.borrow_mut().fill_secret(live.realm, node, &v);
            }
            None => {
                let env = self.session.env();
                let refuses = crate::capture::is_password;
                let mut engine = live.engine.borrow_mut();
                let typed = engine.type_text(live.realm, node, text, env, refuses);
                out.became = super::run::halted(typed, text).or(out.became.take());
            }
        }
        Ok(())
    }

    /// The settled value of a tool's answer as its result (JSON text, page data, cut at
    /// 32 KB), or why there is none.
    pub(super) fn tool_value(
        &self,
        live: &Rc<LiveDoc>,
        handle: pageon_js::Handle,
        name: &str,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let mut engine = live.engine.borrow_mut();
        let value = match engine.promise_state(live.realm, handle) {
            pageon_js::PromiseState::NotPromise => handle,
            pageon_js::PromiseState::Fulfilled(v) => v,
            pageon_js::PromiseState::Rejected(e) => {
                let why = engine
                    .describe(live.realm, e, false)
                    .ok()
                    .and_then(|d| {
                        d.get("description")
                            .or(d.get("value"))
                            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                    })
                    .unwrap_or_else(|| "rejected".into());
                // The message, not the stack.
                let why = why.lines().next().unwrap_or_default().to_string();
                return Err(ActionError::Tool(format!(
                    "{name} rejected: {}",
                    page_text(&why)
                )));
            }
            pageon_js::PromiseState::Pending => {
                return Err(ActionError::Tool(format!(
                    "{name} did not finish within {} ms",
                    self.options.settle_ms
                )));
            }
        };
        // Serializing runs page code (`toJSON`, getters). If that navigates the page, the
        // document the result came from is going away: drop the result (WebMCP #429).
        let leaving = engine.navigation_pending(live.realm);
        let json = engine
            .describe(live.realm, value, true)
            .map_err(|e| ActionError::Tool(format!("{name}'s result cannot be serialized: {e}")))?;
        if !leaving && engine.navigation_pending(live.realm) {
            return Err(ActionError::Tool(format!(
                "{name}'s result was dropped: serializing it navigated the page"
            )));
        }
        let text = json
            .get("value")
            .map_or_else(|| "null".to_string(), ToString::to_string);
        const MAX: usize = 32 * 1024;
        out.tool_result = Some(if text.len() > MAX {
            let mut cut = MAX;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            format!("{}… (cut at 32 KB)", &text[..cut])
        } else {
            text
        });
        Ok(())
    }
}
