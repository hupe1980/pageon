//! WebMCP, as the draft stands at 66f20ac: `window.toolManager` registers tools and says when
//! they are ready, `document.modelContext.getTools()` discovers the tools of the page's
//! documents ([`discovery`]), forms with `toolname` are tools ([`forms`]). The 4c7ed44
//! `document.modelContext.registerTool`, which Chrome's origin trial serves until M166, writes
//! the same tool map. Each tool keeps provenance the engine records at registration (origin,
//! registering script, third-party frame), which the page cannot change; the agent side reads
//! the map through [`crate::Engine::tools`].

pub(crate) mod discovery;
mod forms;

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::cv::{self, Cx, Error, Obj, R, Value};
use crate::generated::{
    Iface, ModelContextRegisterToolOptions, ModelContextTool, ToolActivatedEventInit,
    ToolAnnotations, ToolCancelEventInit, ToolManagerRegisterToolOptions, ToolManagerTool,
};
use crate::realm::{EventData, Slot, Target, Timer};

pub(crate) use discovery::{Snapshot, deliver};
pub(crate) use forms::{declared, parameters};

/// How long one `waitForToolsUntil` call holds a document's tools "not ready" at most, in
/// virtual ms (the draft leaves the timeout to the implementation).
pub const READY_TIMEOUT_MS: u64 = 5_000;

/// The API a tool came from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Api {
    /// `window.toolManager.registerTool`.
    #[default]
    ToolManager,
    /// The legacy `document.modelContext.registerTool` (Chrome's origin trial, to M166).
    ModelContext,
    /// A `<form toolname>` (the declarative API).
    Form,
}

/// A tool's annotations, as registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Annotations {
    /// `readOnlyHint`, or `effectHint: "none"`.
    pub read_only: bool,
    /// `untrustedContentHint`, or `outputTrustHint: "untrusted"`.
    pub untrusted_content: bool,
    /// `consequentialHint`, or `effectHint: "consequential"`.
    pub consequential: bool,
    /// `debugging`, or `audienceHint: "developer"`.
    pub debugging: bool,
}

impl From<ToolAnnotations> for Annotations {
    fn from(a: ToolAnnotations) -> Self {
        // The older hints and the newer ones, side by side: either tightens. A tool that says
        // it changes something is not read-only, whatever else it says.
        let effect = a.effect_hint.as_str();
        Self {
            read_only: match effect {
                "none" => true,
                "unknown" => a.read_only_hint,
                _ => false,
            },
            untrusted_content: a.untrusted_content_hint || a.output_trust_hint == "untrusted",
            consequential: a.consequential_hint || effect == "consequential",
            debugging: a.debugging || a.audience_hint == "developer",
        }
    }
}

/// A tool's natural-language properties: what makes it the browser agent's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Natural {
    /// `title`.
    pub title: Option<String>,
    /// `description`.
    pub description: String,
    /// `inputSchema` as JSON object text (optional only for legacy tools).
    pub input_schema: Option<String>,
    /// `outputSchema` as JSON object text (optional only for legacy tools).
    pub output_schema: Option<String>,
    /// `annotations`, if given.
    pub annotations: Option<Annotations>,
}

/// One registration (one `registerTool` call that succeeded).
#[derive(Debug, Clone)]
pub struct Registration {
    pub(crate) info: ToolInfo,
    pub(crate) execute: Value,
    pub(crate) signal: Option<u32>,
    /// Serialized origins of `exposedTo`.
    pub(crate) exposed: Vec<String>,
    /// `None`: registered without natural-language properties (for other documents only).
    pub(crate) natural: Option<Rc<Natural>>,
}

/// What the agent sees of a tool (no function).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolInfo {
    /// A new id per registration (a tool registered again under its name gets another).
    #[serde(default)]
    pub id: u64,
    /// The form of a declarative tool (`<form toolname>`).
    #[serde(skip)]
    pub form: Option<pageon_dom::NodeId>,
    /// A declarative tool whose form submits itself when called (`toolautosubmit`).
    #[serde(default)]
    pub autosubmit: bool,
    /// Name.
    pub name: String,
    /// Title, if given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Description (page text).
    pub description: String,
    /// `inputSchema` as JSON text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<String>,
    /// `outputSchema` as JSON text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<String>,
    /// `readOnlyHint`.
    #[serde(default)]
    pub read_only: bool,
    /// `consequentialHint`.
    #[serde(default)]
    pub consequential: bool,
    /// `untrustedContentHint`.
    #[serde(default)]
    pub untrusted_content: bool,
    /// `debugging`: for developer tooling rather than end users (relaxes nothing).
    #[serde(default)]
    pub debugging: bool,
    /// The API that registered it.
    #[serde(default)]
    pub api: Api,
    /// The registering document's origin (engine fact).
    pub origin: String,
    /// The registering script: its URL, `inline`, or `callback` (engine fact).
    pub script: String,
    /// Registered by a cross-origin frame (engine fact).
    #[serde(default)]
    pub third_party: bool,
}

/// A document's WebMCP state besides its tool map.
#[derive(Debug, Default)]
pub struct DocState {
    /// The legacy API's deprecation warning was given.
    legacy_warned: bool,
    /// Pending `waitForToolsUntil` calls, counted per deadline (virtual ms). Ready ⇔ empty.
    ready: BTreeMap<u64, u32>,
    /// The release reaction for the latest deadline (one function per deadline, not per call).
    release: Option<(u64, Value)>,
    /// The agent's call in progress: its signal, the tool's name and API.
    agent_call: Option<(u32, String, Api)>,
    /// `Tool.execute()` calls this document made that have not finished.
    pub(crate) calls: Vec<discovery::Call>,
    /// Executions of this document's tools for other documents (or itself).
    pub(crate) running: Vec<discovery::Running>,
}

pub(crate) fn valid_name(n: &str) -> bool {
    (1..=128).contains(&n.len())
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// The draft's "serialize a JavaScript object to a JSON object string": `JSON.stringify`,
/// whose exception is rethrown; a result that is not a JSON object or array is a `TypeError`.
pub(crate) fn serialize_object(cx: &mut Cx<'_, '_, '_>, v: &Value, what: &str) -> R<String> {
    let l = cx.local(v);
    let text = {
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        match v8::json::stringify(tc, l) {
            Some(s) => s.to_rust_string_lossy(tc),
            None => {
                if tc.is_execution_terminating() {
                    return Err(Error::Terminated);
                }
                return match tc.exception() {
                    Some(e) => Err(Error::Thrown(v8::Global::new(tc, e))),
                    None => Err(Error::Type(format!("{what} cannot be serialized"))),
                };
            }
        }
    };
    if text.starts_with('{') || text.starts_with('[') {
        Ok(text)
    } else {
        Err(Error::Type(format!(
            "{what} must serialize to a JSON object"
        )))
    }
}

/// A legacy optional schema: absent, `null` and `undefined` are none.
fn optional_schema(cx: &mut Cx<'_, '_, '_>, v: &Option<Value>, what: &str) -> R<Option<String>> {
    match v {
        Some(v) if !cx.local(v).is_null_or_undefined() => serialize_object(cx, v, what).map(Some),
        _ => Ok(None),
    }
}

/// The draft's "tool is exposed to an origin".
pub(crate) fn exposed_to(owner: &str, exposed: &[String], accessing: &str) -> bool {
    owner == accessing || exposed.iter().any(|o| o == accessing)
}

/// Parses origins (`exposedTo`, `fromOrigins`): each must be a potentially trustworthy origin
/// (`SecurityError`); returns them serialized.
pub(crate) fn trustworthy_origins(list: &[String]) -> R<Vec<String>> {
    list.iter()
        .map(|o| match url::Url::parse(o) {
            Ok(u) if pageon_net::site::trustworthy(&u) => Ok(u.origin().ascii_serialization()),
            _ => Err(Error::Dom(
                "SecurityError",
                format!("{o:?} is not a potentially trustworthy origin"),
            )),
        })
        .collect()
}

/// The registering script, as the engine knows it.
fn script(cx: &mut Cx<'_, '_, '_>) -> String {
    let st = cx.st();
    let Some(node) = st.current_script else {
        return "callback".into();
    };
    let base = url::Url::parse(&st.url).ok();
    drop(st);
    let src = cx
        .realm
        .dom
        .borrow()
        .get(node)
        .and_then(|n| n.attr("src").map(str::to_string));
    match src {
        Some(s) => base
            .and_then(|b| b.join(s.trim()).ok())
            .map_or(s, |u| u.to_string()),
        None => "inline".into(),
    }
}

fn next_id(cx: &Cx<'_, '_, '_>) -> u64 {
    let mut sh = cx.realm.shared.borrow_mut();
    sh.tool_seq += 1;
    sh.tool_seq
}

/// `document.modelContext`.
pub(crate) fn model_context_of(cx: &mut Cx<'_, '_, '_>) -> Obj {
    super::window_same(cx, "modelContext", Iface::ModelContext, Slot::ModelContext)
}

/// `window.toolManager`.
pub(crate) fn tool_manager_of(cx: &mut Cx<'_, '_, '_>) -> Obj {
    super::window_same(cx, "toolManager", Iface::ToolManager, Slot::ToolManager)
}

fn not_allowed() -> Error {
    Error::Dom(
        "NotAllowedError",
        "the \"tools\" permissions-policy feature is not allowed in this document".into(),
    )
}

fn signal_of(cx: &Cx<'_, '_, '_>, signal: Option<Obj>) -> Option<u32> {
    match signal {
        Some(Obj::Slab(id)) => Some(id),
        _ => None,
    }
    .filter(|&id| matches!(cx.realm.st.borrow().slot(id), Some(Slot::Signal(_))))
}

/// The abort reason of a signal, if it is aborted.
pub(crate) fn abort_reason(cx: &mut Cx<'_, '_, '_>, signal: u32) -> Option<Value> {
    let reason = match cx.realm.st.borrow().slot(signal) {
        Some(Slot::Signal(d)) if d.is_aborted() => d.reason().cloned(),
        _ => return None,
    };
    reason.or_else(|| {
        let e = cv::error_value(
            cx,
            Error::dom("AbortError", "signal is aborted without reason"),
        )?;
        Some(cx.keep(e))
    })
}

fn duplicate(cx: &Cx<'_, '_, '_>, name: &str) -> R<()> {
    if cx
        .realm
        .st
        .borrow()
        .tools
        .iter()
        .any(|t| t.info.name == name)
    {
        return Err(Error::Dom(
            "InvalidStateError",
            format!("a tool named {name:?} is already registered"),
        ));
    }
    Ok(())
}

fn bad_name(name: &str) -> Error {
    Error::Dom(
        "InvalidStateError",
        format!("{name:?} is not a valid tool name (1–128 of A–Z, a–z, 0–9, _ - .)"),
    )
}

/// A validated registration, before it is added.
struct New {
    api: Api,
    name: String,
    natural: Option<Natural>,
    execute: Value,
    exposed: Vec<String>,
    signal: Option<u32>,
}

/// Adds a registration to the document's tool map and the page's directory, and tells the
/// documents it is exposed to.
fn add(cx: &mut Cx<'_, '_, '_>, n: New) {
    let (origin, third_party) = {
        let st = cx.st();
        (st.origin.clone(), st.client.third_party())
    };
    let script = script(cx);
    let id = next_id(cx);
    let a = n
        .natural
        .as_ref()
        .and_then(|x| x.annotations)
        .unwrap_or_default();
    let info = ToolInfo {
        id,
        form: None,
        autosubmit: false,
        name: n.name,
        title: n.natural.as_ref().and_then(|x| x.title.clone()),
        description: n
            .natural
            .as_ref()
            .map(|x| x.description.clone())
            .unwrap_or_default(),
        input_schema: n.natural.as_ref().and_then(|x| x.input_schema.clone()),
        output_schema: n.natural.as_ref().and_then(|x| x.output_schema.clone()),
        read_only: a.read_only,
        consequential: a.consequential,
        untrusted_content: a.untrusted_content,
        debugging: a.debugging,
        api: n.api,
        origin,
        script,
        third_party,
    };
    let reg = Registration {
        info,
        execute: n.execute,
        signal: n.signal,
        exposed: n.exposed,
        natural: n.natural.map(Rc::new),
    };
    discovery::publish(cx, &reg);
    let exposed = reg.exposed.clone();
    cx.st().tools.push(reg);
    discovery::notify(cx, &exposed);
}

/// Unregisters the tools a signal guarded (aborting the registration's signal unregisters it),
/// and abandons the `Tool.execute()` calls it guarded.
pub(crate) fn signal_aborted(cx: &mut Cx<'_, '_, '_>, signal: u32) -> R<()> {
    let removed: Vec<Registration> = {
        let mut st = cx.st();
        if !st.tools.iter().any(|t| t.signal == Some(signal)) {
            Vec::new()
        } else {
            let (gone, kept) = std::mem::take(&mut st.tools)
                .into_iter()
                .partition(|t| t.signal == Some(signal));
            st.tools = kept;
            gone
        }
    };
    if !removed.is_empty() {
        discovery::withdraw(cx, &removed.iter().map(|r| r.info.id).collect::<Vec<_>>());
        for r in &removed {
            discovery::notify(cx, &r.exposed);
        }
    }
    discovery::caller_aborted(cx, signal)
}

/// `ToolManager`.
pub mod tool_manager {
    use super::*;

    pub fn register_tool(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        tool: ToolManagerTool,
        options: ToolManagerRegisterToolOptions,
    ) -> R<Value> {
        let r = register(cx, tool, options);
        super::super::net::settled_unit(cx, r)
    }

    /// The draft's `registerTool` steps, in order. (A document running script here is fully
    /// active: pageon drops a page's documents together.)
    fn register(
        cx: &mut Cx<'_, '_, '_>,
        tool: ToolManagerTool,
        options: ToolManagerRegisterToolOptions,
    ) -> R<()> {
        // Dictionary conversion: the required members.
        let name = tool
            .name
            .ok_or_else(|| Error::Type("registerTool: the tool needs a name".into()))?;
        let execute = tool
            .execute
            .ok_or_else(|| Error::Type("registerTool: the tool needs execute".into()))?;
        if !cx.local(&execute).is_function() {
            return Err(Error::Type(
                "registerTool: execute is not a function".into(),
            ));
        }
        let nlp = match tool.natural_language_properties {
            Some(p) => {
                let need = |m: &str| {
                    Error::Type(format!("registerTool: naturalLanguageProperties needs {m}"))
                };
                let description = p.description.ok_or_else(|| need("a description"))?;
                let input = p.input_schema.ok_or_else(|| need("inputSchema"))?;
                let output = p.output_schema.ok_or_else(|| need("outputSchema"))?;
                Some((p.title, description, input, output, p.annotations))
            }
            None => None,
        };
        if !cx.st().client.tools {
            return Err(not_allowed());
        }
        duplicate(cx, &name)?;
        if !valid_name(&name) {
            return Err(bad_name(&name));
        }
        let natural = match nlp {
            Some((title, description, input, output, annotations)) => {
                if description.is_empty() {
                    return Err(Error::Dom(
                        "InvalidStateError",
                        "the description is empty".into(),
                    ));
                }
                let input_schema = serialize_object(cx, &input, "inputSchema")?;
                let output_schema = serialize_object(cx, &output, "outputSchema")?;
                Some(Natural {
                    title,
                    description,
                    input_schema: Some(input_schema),
                    output_schema: Some(output_schema),
                    annotations: annotations.map(Annotations::from),
                })
            }
            None => None,
        };
        // Again: a schema's `toJSON` may have registered the name.
        duplicate(cx, &name)?;
        let signal = signal_of(cx, options.signal);
        if let Some(reason) = signal.and_then(|s| abort_reason(cx, s)) {
            return Err(Error::Thrown(reason));
        }
        let exposed = trustworthy_origins(&options.exposed_to)?;
        add(
            cx,
            New {
                api: Api::ToolManager,
                name,
                natural,
                execute,
                exposed,
                signal,
            },
        );
        Ok(())
    }

    /// `waitForToolsUntil(promise)`: the document's tools are not ready until `promise`
    /// settles or [`READY_TIMEOUT_MS`] of virtual time pass, whichever is first. Calls are
    /// counted per deadline, so the state stays bounded however often a page calls.
    pub fn wait_for_tools_until(cx: &mut Cx<'_, '_, '_>, _this: Obj, promise: Value) -> R<()> {
        if !cx.st().client.tools {
            return Err(not_allowed());
        }
        let now = cx.realm.shared.borrow().now;
        let deadline = now.max(0.0) as u64 + READY_TIMEOUT_MS;
        let first = {
            let mut st = cx.st();
            let n = st.webmcp.ready.entry(deadline).or_insert(0);
            *n = n.saturating_add(1);
            *n == 1
        };
        if first {
            let data = v8::Number::new(cx.scope, deadline as f64);
            let f = v8::Function::builder(ready_timeout)
                .data(data.into())
                .build(cx.scope)
                .ok_or(Error::Terminated)?;
            let cb = cx.keep(f.into());
            let realm = cx.realm.id;
            let mut sh = cx.realm.shared.borrow_mut();
            // The page's own timer, not the agent action's.
            let caused = std::mem::replace(&mut sh.uncaused, true);
            sh.schedule(
                Timer {
                    id: 0,
                    realm,
                    cb,
                    args: Vec::new(),
                    interval: None,
                    frame: false,
                    idle: false,
                    caused: false,
                    nesting: 0,
                },
                deadline as f64 - now,
            );
            sh.uncaused = caused;
        }
        let release = {
            let st = cx.st();
            st.webmcp
                .release
                .as_ref()
                .filter(|(d, _)| *d == deadline)
                .map(|(_, f)| f.clone())
        };
        let release = match release {
            Some(f) => f,
            None => {
                let data = v8::Number::new(cx.scope, deadline as f64);
                let f = v8::Function::builder(ready_release)
                    .data(data.into())
                    .build(cx.scope)
                    .ok_or(Error::Terminated)?;
                let f = cx.keep(f.into());
                cx.st().webmcp.release = Some((deadline, f.clone()));
                f
            }
        };
        // `Promise<any>`: a promise is taken as it is; any other value is resolved into one.
        let v = cx.local(&promise);
        let p = match v8::Local::<v8::Promise>::try_from(v) {
            Ok(p) => p,
            Err(_) => {
                let r = v8::PromiseResolver::new(cx.scope).ok_or(Error::Terminated)?;
                let _ = r.resolve(cx.scope, v);
                r.get_promise(cx.scope)
            }
        };
        let f = v8::Local::<v8::Function>::try_from(cx.local(&release))
            .map_err(|_| Error::Terminated)?;
        let _ = p.then2(cx.scope, f, f);
        Ok(())
    }

    fn deadline_of(cx: &mut Cx<'_, '_, '_>, args: &v8::FunctionCallbackArguments) -> u64 {
        args.data().number_value(cx.scope).unwrap_or(0.0) as u64
    }

    /// A `waitForToolsUntil` promise settled: its call is released.
    fn ready_release(
        scope: &mut v8::PinScope,
        args: v8::FunctionCallbackArguments,
        mut rv: v8::ReturnValue,
    ) {
        cv::call(scope, &args, &mut rv, |cx, args| {
            let deadline = deadline_of(cx, args);
            let mut st = cx.st();
            if let Some(n) = st.webmcp.ready.get_mut(&deadline) {
                *n -= 1;
                if *n == 0 {
                    st.webmcp.ready.remove(&deadline);
                }
            }
            drop(st);
            cx.ret(())
        });
    }

    /// A deadline passed: the calls still pending under it are released, with a warning.
    fn ready_timeout(
        scope: &mut v8::PinScope,
        args: v8::FunctionCallbackArguments,
        mut rv: v8::ReturnValue,
    ) {
        cv::call(scope, &args, &mut rv, |cx, args| {
            let deadline = deadline_of(cx, args);
            let left = cx.st().webmcp.ready.remove(&deadline);
            if left.is_some() {
                warn(
                    cx,
                    format!(
                        "waitForToolsUntil: the promise did not settle within {READY_TIMEOUT_MS} ms; tools are read as they are"
                    ),
                );
            }
            cx.ret(())
        });
    }
}

/// Records a console warning.
fn warn(cx: &Cx<'_, '_, '_>, text: String) {
    let mut sh = cx.realm.shared.borrow_mut();
    if sh.console.len() >= 1000 {
        sh.console.remove(0);
    }
    sh.console.push(("warn".into(), text));
    sh.console_total += 1;
}

/// `ModelContext`: the legacy registration (`webmcp-legacy.idl`); `getTools` is in
/// [`discovery`].
pub mod model_context {
    pub use super::tool_manager::wait_for_tools_until;
    use super::*;

    pub fn register_tool(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        tool: ModelContextTool,
        options: ModelContextRegisterToolOptions,
    ) -> R<Value> {
        if !std::mem::replace(&mut cx.st().webmcp.legacy_warned, true) {
            warn(
                cx,
                "document.modelContext.registerTool is deprecated (Chrome's origin trial ends in M166): use window.toolManager.registerTool, with description and schemas under naturalLanguageProperties".into(),
            );
        }
        let r = register(cx, tool, options);
        super::super::net::settled_unit(cx, r)
    }

    pub fn get_tools(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        options: crate::generated::ModelContextGetToolOptions,
    ) -> R<Value> {
        discovery::get_tools(cx, this, options)
    }

    /// The 4c7ed44 steps (0.6's order), with the current draft's object check for schemas.
    fn register(
        cx: &mut Cx<'_, '_, '_>,
        tool: ModelContextTool,
        options: ModelContextRegisterToolOptions,
    ) -> R<()> {
        if !cx.st().client.tools {
            return Err(not_allowed());
        }
        let name = tool
            .name
            .ok_or_else(|| Error::Type("registerTool: the tool needs a name".into()))?;
        let description = tool
            .description
            .ok_or_else(|| Error::Type("registerTool: the tool needs a description".into()))?;
        let execute = tool
            .execute
            .ok_or_else(|| Error::Type("registerTool: the tool needs execute".into()))?;
        if !cx.local(&execute).is_function() {
            return Err(Error::Type(
                "registerTool: execute is not a function".into(),
            ));
        }
        if !valid_name(&name) {
            return Err(bad_name(&name));
        }
        if description.is_empty() {
            return Err(Error::Dom(
                "InvalidStateError",
                "the description is empty".into(),
            ));
        }
        let exposed = trustworthy_origins(options.exposed_to.as_deref().unwrap_or_default())?;
        let input_schema = optional_schema(cx, &tool.input_schema, "inputSchema")?;
        let output_schema = optional_schema(cx, &tool.output_schema, "outputSchema")?;
        let signal = signal_of(cx, options.signal);
        if let Some(reason) = signal.and_then(|s| abort_reason(cx, s)) {
            return Err(Error::Thrown(reason));
        }
        duplicate(cx, &name)?;
        add(
            cx,
            New {
                api: Api::ModelContext,
                name,
                natural: Some(Natural {
                    title: tool.title,
                    description,
                    input_schema,
                    output_schema,
                    annotations: tool.annotations.map(Annotations::from),
                }),
                execute,
                exposed,
                signal,
            },
        );
        Ok(())
    }
}

/// The objects a tool's events fire at: the object it was registered with; form tools at both
/// while the legacy API exists.
fn event_targets(cx: &mut Cx<'_, '_, '_>, api: Api) -> Vec<u32> {
    let mut out = Vec::new();
    if matches!(api, Api::ToolManager | Api::Form)
        && let Obj::Slab(id) = tool_manager_of(cx)
    {
        out.push(id);
    }
    if matches!(api, Api::ModelContext | Api::Form)
        && let Obj::Slab(id) = model_context_of(cx)
    {
        out.push(id);
    }
    out
}

fn fire_tool_event(cx: &mut Cx<'_, '_, '_>, api: Api, iface: Iface, ty: &str, name: &str) -> R<()> {
    for target in event_targets(cx, api) {
        let data = EventData {
            ty: ty.into(),
            initialized: true,
            trusted: true,
            time: super::events::now(cx),
            tool: name.to_string(),
            ..EventData::default()
        };
        let e = cx.alloc(iface, Slot::Event(Box::new(data)));
        super::event_target::dispatch(cx, Target::Object(target), e)?;
    }
    Ok(())
}

/// Fires `toolactivated`: a tool's `execute` was invoked, or a form tool's fields were filled.
pub(crate) fn activated(cx: &mut Cx<'_, '_, '_>, name: &str, api: Api) -> R<()> {
    fire_tool_event(cx, api, Iface::ToolActivatedEvent, "toolactivated", name)
}

/// Fires `toolcancel`: a tool's execution was abandoned.
pub(crate) fn cancelled(cx: &mut Cx<'_, '_, '_>, name: &str, api: Api) -> R<()> {
    fire_tool_event(cx, api, Iface::ToolCancelEvent, "toolcancel", name)
}

/// The browser agent's call: the registration with id `id` (natural-language tools only), its
/// `execute` and the signal the call gets. `toolactivated` fires after `execute` is invoked.
pub(crate) fn agent_target(cx: &mut Cx<'_, '_, '_>, id: u64) -> Option<(Value, Obj, String, Api)> {
    let (exec, name, api) = cx
        .st()
        .tools
        .iter()
        .find(|t| t.info.id == id && t.natural.is_some())
        .map(|t| (t.execute.clone(), t.info.name.clone(), t.info.api))?;
    let signal = super::net::fresh_signal(cx);
    if let Obj::Slab(s) = signal {
        cx.st().webmcp.agent_call = Some((s, name.clone(), api));
    }
    Some((exec, signal, name, api))
}

/// Abandons the agent's call in progress: its signal aborts and `toolcancel` fires.
pub(crate) fn cancel_agent_call(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    let Some((signal, name, api)) = cx.st().webmcp.agent_call.take() else {
        return Ok(());
    };
    super::net::abort(cx, signal)?;
    cancelled(cx, &name, api)
}

/// Forgets the agent's call (it finished).
pub(crate) fn agent_call_done(cx: &mut Cx<'_, '_, '_>) {
    cx.st().webmcp.agent_call = None;
}

/// Whether the document's tools are not ready (a `waitForToolsUntil` call is pending).
pub(crate) fn waiting(realm: &crate::realm::Realm) -> bool {
    !realm.st.borrow().webmcp.ready.is_empty()
}

fn tool_event(
    cx: &mut Cx<'_, '_, '_>,
    iface: Iface,
    ty: String,
    init: (bool, bool, bool, String),
) -> Obj {
    let (bubbles, cancelable, composed, tool) = init;
    let data = EventData {
        ty,
        bubbles,
        cancelable,
        composed,
        initialized: true,
        time: super::events::now(cx),
        tool,
        ..EventData::default()
    };
    cx.alloc(iface, Slot::Event(Box::new(data)))
}

fn tool_name(cx: &Cx<'_, '_, '_>, this: Obj) -> R<String> {
    let id = this.slab()?;
    match cx.realm.st.borrow().slot(id) {
        Some(Slot::Event(e)) => Ok(e.tool.clone()),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// `ToolActivatedEvent`.
pub mod tool_activated_event {
    use super::*;

    pub fn constructor(
        cx: &mut Cx<'_, '_, '_>,
        ty: String,
        init: ToolActivatedEventInit,
    ) -> R<Obj> {
        Ok(tool_event(
            cx,
            Iface::ToolActivatedEvent,
            ty,
            (init.bubbles, init.cancelable, init.composed, init.tool_name),
        ))
    }

    pub fn get_tool_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        tool_name(cx, this)
    }
}

/// `ToolCancelEvent`.
pub mod tool_cancel_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: ToolCancelEventInit) -> R<Obj> {
        Ok(tool_event(
            cx,
            Iface::ToolCancelEvent,
            ty,
            (init.bubbles, init.cancelable, init.composed, init.tool_name),
        ))
    }

    pub fn get_tool_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        tool_name(cx, this)
    }
}
