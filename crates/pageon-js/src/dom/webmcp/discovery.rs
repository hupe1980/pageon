//! WebMCP between documents: `document.modelContext.getTools()`, `Tool` and `Tool.execute()`.
//!
//! Each document publishes its registrations to the page's directory ([`Frames::tools`]), so a
//! document of any engine reads them synchronously. An execution travels as mail
//! ([`Kind::ToolCall`], answered by [`Kind::ToolDone`], abandoned with [`Kind::ToolCancel`]) on
//! the page's mailbox, under its bound; `toolchange` is [`Kind::ToolChange`] mail. The owner
//! re-checks the registration's id and its exposure to the caller's origin in its own realm on
//! every call, and only a `DOMException` name crosses back on failure. These calls are page
//! script: they carry no agent label and are not the agent's steps.

use crate::cv::{self, Cx, Error, Obj, Part, R, Value};
use crate::frames::{Execution, Kind, MAX_MAIL, Message, ToolEntry, frame_of, mail_full};
use crate::generated::{Iface, ModelContextGetToolOptions, ToolExecuteOptions};
use crate::realm::Slot;

use super::{Annotations, Api, Registration};

/// A `Tool.execute()` call this document made, waiting for its answer.
#[derive(Debug)]
pub(crate) struct Call {
    uuid: u64,
    resolver: v8::Global<v8::PromiseResolver>,
    signal: Option<u32>,
}

/// An execution of one of this document's tools for a document of the page.
#[derive(Debug)]
pub(crate) struct Running {
    uuid: u64,
    /// The calling document's context.
    caller: u32,
    /// The callback's signal.
    signal: u32,
    name: String,
    api: Api,
}

/// A `Tool`: a snapshot of one registration, taken by `getTools()`.
#[derive(Debug, Clone)]
pub struct Snapshot {
    id: u64,
    owner: u32,
    name: String,
    title: String,
    description: String,
    input_schema: Option<Value>,
    output_schema: Option<Value>,
    annotations: Option<Value>,
    origin: String,
}

/// Adds a registration to the page's directory.
pub(crate) fn publish(cx: &mut Cx<'_, '_, '_>, r: &Registration) {
    let (frames, own) = frame_of(cx);
    frames.borrow_mut().tools.push(ToolEntry {
        context: own,
        id: r.info.id,
        name: r.info.name.clone(),
        origin: r.info.origin.clone(),
        exposed: r.exposed.clone(),
        natural: r.natural.clone(),
    });
}

/// Removes registrations of this document from the page's directory.
pub(crate) fn withdraw(cx: &mut Cx<'_, '_, '_>, ids: &[u64]) {
    let (frames, own) = frame_of(cx);
    frames
        .borrow_mut()
        .tools
        .retain(|t| t.context != own || !ids.contains(&t.id));
}

/// The draft's "notify documents of a tool change": `toolchange` at every document of the page
/// the tool is exposed to (as mail; the receiving document checks its `tools` feature).
pub(crate) fn notify(cx: &mut Cx<'_, '_, '_>, exposed: &[String]) {
    let (frames, own) = frame_of(cx);
    let origin = cx.st().origin.clone();
    let mut full = false;
    {
        let mut f = frames.borrow_mut();
        let targets: Vec<u32> = f
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.realm.is_some() && super::exposed_to(&origin, exposed, &e.origin))
            .filter_map(|(i, _)| u32::try_from(i).ok())
            .collect();
        for to in targets {
            let m = mail(cx, own, to, &origin, Kind::ToolChange);
            if f.enqueue(m) == Err(true) {
                full = true;
            }
        }
    }
    if full {
        mail_full(cx, "toolchange");
    }
}

fn mail(cx: &Cx<'_, '_, '_>, from: u32, to: u32, origin: &str, kind: Kind) -> Message {
    Message {
        sent: crate::frames::sent(cx),
        from,
        to,
        origin: origin.to_string(),
        target_origin: None,
        data: Vec::new(),
        ports: Vec::new(),
        kind,
    }
}

/// An answer to an execution (bounded by the executions in flight, so never refused).
fn answer(cx: &mut Cx<'_, '_, '_>, to: u32, kind: Kind) {
    let (frames, own) = frame_of(cx);
    let origin = cx.st().origin.clone();
    frames
        .borrow_mut()
        .mailbox
        .push_back(mail(cx, own, to, &origin, kind));
}

/// `ModelContext.getTools(options)`.
pub(crate) fn get_tools(
    cx: &mut Cx<'_, '_, '_>,
    _this: Obj,
    options: ModelContextGetToolOptions,
) -> R<Value> {
    let r = find(cx, options);
    match r {
        Ok(tools) => {
            let (resolver, p) = super::super::net::promise(cx)?;
            let mut items = Vec::with_capacity(tools.len());
            for t in tools {
                let o = snapshot(cx, t)?;
                items.push(cx.wrap(o).into());
            }
            let a = v8::Array::new_with_elements(cx.scope, &items);
            let r = v8::Local::new(cx.scope, &resolver);
            let _ = r.resolve(cx.scope, a.into());
            Ok(p)
        }
        Err(Error::Terminated) => Err(Error::Terminated),
        Err(e) => super::super::net::settled(cx, Err(e)),
    }
}

/// The directory entries a `getTools()` call returns, sorted by name.
fn find(cx: &mut Cx<'_, '_, '_>, options: ModelContextGetToolOptions) -> R<Vec<ToolEntry>> {
    if !cx.st().client.tools {
        return Err(super::not_allowed());
    }
    let from = super::trustworthy_origins(options.from_origins.as_deref().unwrap_or_default())?;
    let caller = cx.st().origin.clone();
    let (frames, _) = frame_of(cx);
    let f = frames.borrow();
    let mut out: Vec<ToolEntry> = f
        .tools
        .iter()
        .filter(|t| {
            (t.origin == caller || from.contains(&t.origin))
                && super::exposed_to(&t.origin, &t.exposed, &caller)
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// A new `Tool` object in this realm.
fn snapshot(cx: &mut Cx<'_, '_, '_>, t: ToolEntry) -> R<Obj> {
    let natural = t.natural.as_deref();
    let parse = |cx: &mut Cx<'_, '_, '_>, s: Option<&String>| -> R<Option<Value>> {
        let Some(s) = s else { return Ok(None) };
        let text = cx.str(s);
        let v = v8::json::parse(cx.scope, text).ok_or(Error::Terminated)?;
        Ok(Some(cx.keep(v)))
    };
    let input_schema = parse(cx, natural.and_then(|n| n.input_schema.as_ref()))?;
    let output_schema = parse(cx, natural.and_then(|n| n.output_schema.as_ref()))?;
    let annotations = natural
        .and_then(|n| n.annotations)
        .map(|a| annotations(cx, a));
    let snap = Snapshot {
        id: t.id,
        owner: t.context,
        name: t.name,
        title: natural.and_then(|n| n.title.clone()).unwrap_or_default(),
        description: natural.map(|n| n.description.clone()).unwrap_or_default(),
        input_schema,
        output_schema,
        annotations,
        origin: t.origin,
    };
    Ok(cx.alloc(Iface::Tool, Slot::Tool(Box::new(snap))))
}

/// A `ToolAnnotations` dictionary as a JavaScript object.
fn annotations(cx: &mut Cx<'_, '_, '_>, a: Annotations) -> Value {
    let o = v8::Object::new(cx.scope);
    for (k, v) in [
        ("readOnlyHint", a.read_only),
        ("untrustedContentHint", a.untrusted_content),
        ("consequentialHint", a.consequential),
        ("debugging", a.debugging),
    ] {
        let k = cx.str(k);
        let v = v8::Boolean::new(cx.scope, v);
        let _ = o.create_data_property(cx.scope, k.into(), v.into());
    }
    cx.keep(o.into())
}

fn with_snapshot<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&Snapshot) -> T) -> R<T> {
    match cx.realm.st.borrow().slot(this.slab()?) {
        Some(Slot::Tool(s)) => Ok(f(s)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// `Tool`.
pub mod tool {
    use super::*;

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with_snapshot(cx, this, |s| s.name.clone())
    }

    pub fn get_title(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with_snapshot(cx, this, |s| s.title.clone())
    }

    pub fn get_description(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with_snapshot(cx, this, |s| s.description.clone())
    }

    pub fn get_input_schema(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        with_snapshot(cx, this, |s| s.input_schema.clone())
    }

    pub fn get_output_schema(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        with_snapshot(cx, this, |s| s.output_schema.clone())
    }

    pub fn get_annotations(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        with_snapshot(cx, this, |s| s.annotations.clone())
    }

    pub fn get_origin(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with_snapshot(cx, this, |s| s.origin.clone())
    }

    /// The owner's window (pageon drops a page's documents together, so it is always active
    /// while this realm runs).
    pub fn get_source(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let owner = with_snapshot(cx, this, |s| s.owner)?;
        let own = frame_of(cx).1;
        Ok(Some(if owner == own {
            Obj::Window
        } else {
            Obj::Frame(owner, Part::Window)
        }))
    }

    /// `execute(inputObject, options)`.
    pub fn execute(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        input: Option<Value>,
        options: ToolExecuteOptions,
    ) -> R<Value> {
        let (resolver, promise) = super::super::super::net::promise(cx)?;
        match start(cx, this, input, options, resolver.clone()) {
            Ok(()) => Ok(promise),
            Err(Error::Terminated) => Err(Error::Terminated),
            Err(e) => {
                let v = cv::error_value(cx, e).ok_or(Error::Terminated)?;
                let r = v8::Local::new(cx.scope, &resolver);
                let _ = r.reject(cx.scope, v);
                Ok(promise)
            }
        }
    }
}

/// The draft's `execute()` steps up to posting the call; `Err` rejects the promise.
fn start(
    cx: &mut Cx<'_, '_, '_>,
    this: Obj,
    input: Option<Value>,
    options: ToolExecuteOptions,
    resolver: v8::Global<v8::PromiseResolver>,
) -> R<()> {
    let (id, owner, origin) = with_snapshot(cx, this, |s| (s.id, s.owner, s.origin.clone()))?;
    if let Some(v) = &input
        && !cx.local(v).is_object()
    {
        return Err(Error::Type(
            "Failed to execute 'execute' on 'Tool': parameter 1 is not of type 'object'.".into(),
        ));
    }
    if !cx.st().client.tools {
        return Err(super::not_allowed());
    }
    if origin == "null" {
        return Err(Error::Dom(
            "NotSupportedError",
            "tools of documents with an opaque origin cannot be executed".into(),
        ));
    }
    let input = match &input {
        Some(v) => super::serialize_object(cx, v, "the input")?,
        None => "{}".into(),
    };
    let signal = super::signal_of(cx, options.signal);
    if let Some(reason) = signal.and_then(|s| super::abort_reason(cx, s)) {
        return Err(Error::Thrown(reason));
    }
    let caller = cx.st().origin.clone();
    let (frames, own) = frame_of(cx);
    let mut f = frames.borrow_mut();
    let known = f.tools.iter().any(|t| {
        t.context == owner && t.id == id && super::exposed_to(&t.origin, &t.exposed, &caller)
    });
    if !known {
        return Err(not_found());
    }
    if f.executions.len() >= MAX_MAIL {
        drop(f);
        return Err(too_many(cx));
    }
    f.execution_seq += 1;
    let uuid = f.execution_seq;
    let queued = f.enqueue(mail(
        cx,
        own,
        owner,
        &caller,
        Kind::ToolCall { uuid, id, input },
    ));
    if let Err(first) = queued {
        drop(f);
        if first {
            mail_full(cx, "Tool.execute");
        }
        return Err(Error::Dom(
            "OperationError",
            format!("{MAX_MAIL} messages are already waiting in the page"),
        ));
    }
    f.executions.push(Execution {
        uuid,
        caller: own,
        target: owner,
    });
    drop(f);
    cx.st().webmcp.calls.push(Call {
        uuid,
        resolver,
        signal,
    });
    Ok(())
}

fn not_found() -> Error {
    Error::Dom(
        "NotFoundError",
        "the tool is not registered, or not exposed to this document".into(),
    )
}

/// Too many executions in flight: reported once per overflow, as a full mailbox is.
fn too_many(cx: &mut Cx<'_, '_, '_>) -> Error {
    let first = cx.st().refused.insert("Tool.execute");
    if first {
        mail_full(cx, "Tool.execute");
    }
    Error::Dom(
        "OperationError",
        format!("{MAX_MAIL} tool executions are already in flight in the page"),
    )
}

/// A caller's signal aborted: its calls reject with the reason and are cancelled at the owner.
pub(crate) fn caller_aborted(cx: &mut Cx<'_, '_, '_>, signal: u32) -> R<()> {
    if !cx
        .st()
        .webmcp
        .calls
        .iter()
        .any(|c| c.signal == Some(signal))
    {
        return Ok(());
    }
    let Some(reason) = super::abort_reason(cx, signal) else {
        return Ok(());
    };
    let calls: Vec<Call> = {
        let mut st = cx.st();
        let (gone, kept) = std::mem::take(&mut st.webmcp.calls)
            .into_iter()
            .partition(|c| c.signal == Some(signal));
        st.webmcp.calls = kept;
        gone
    };
    let (frames, _) = frame_of(cx);
    for c in calls {
        let r = v8::Local::new(cx.scope, &c.resolver);
        let why = cx.local(&reason);
        let _ = r.reject(cx.scope, why);
        let target = {
            let mut f = frames.borrow_mut();
            let at = f.executions.iter().position(|e| e.uuid == c.uuid);
            at.map(|i| f.executions.remove(i).target)
        };
        if let Some(to) = target {
            answer(cx, to, Kind::ToolCancel { uuid: c.uuid });
        }
    }
    Ok(())
}

/// Delivers WebMCP mail to this document.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, m: &Message) {
    let _ = match &m.kind {
        Kind::ToolCall { uuid, id, input } => run(cx, m, *uuid, *id, input),
        Kind::ToolDone { uuid, result } => done(cx, *uuid, result),
        Kind::ToolCancel { uuid } => cancel(cx, *uuid),
        Kind::ToolChange => changed(cx),
        Kind::Post | Kind::Port { .. } | Kind::Cast { .. } => Ok(()),
    };
}

fn changed(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    if !cx.st().client.tools {
        return Ok(());
    }
    let Obj::Slab(id) = super::model_context_of(cx) else {
        return Ok(());
    };
    super::super::event_target::fire(
        cx,
        crate::realm::Target::Object(id),
        "toolchange",
        false,
        false,
    )
    .map(|_| ())
}

/// The draft's "tool execute steps" and "invoke the execute callback", in the owner's realm.
fn run(cx: &mut Cx<'_, '_, '_>, m: &Message, uuid: u64, id: u64, input: &str) -> R<()> {
    let own_origin = cx.st().origin.clone();
    let found = cx
        .st()
        .tools
        .iter()
        .find(|t| t.info.id == id && super::exposed_to(&own_origin, &t.exposed, &m.origin))
        .map(|t| (t.execute.clone(), t.info.name.clone(), t.info.api));
    let Some((exec, name, api)) = found else {
        answer(
            cx,
            m.from,
            Kind::ToolDone {
                uuid,
                result: Err("NotFoundError"),
            },
        );
        return Ok(());
    };
    let Obj::Slab(signal) = super::super::net::fresh_signal(cx) else {
        return Ok(());
    };
    cx.st().webmcp.running.push(Running {
        uuid,
        caller: m.from,
        signal,
        name: name.clone(),
        api,
    });
    let signal_obj = cx.wrap(Obj::Slab(signal));
    let data = v8::Number::new(cx.scope, uuid as f64);
    let fulfilled = v8::Function::builder(fulfilled)
        .data(data.into())
        .build(cx.scope);
    let rejected = v8::Function::builder(rejected)
        .data(data.into())
        .build(cx.scope);
    let (Some(fulfilled), Some(rejected)) = (fulfilled, rejected) else {
        return Err(Error::Terminated);
    };
    let outcome = {
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        let called = (|| {
            let f = v8::Local::<v8::Function>::try_from(v8::Local::new(tc, &exec)).ok()?;
            let s = v8::String::new(tc, input)?;
            let parsed = v8::json::parse(tc, s)?;
            let options = v8::Object::new(tc);
            let key = v8::String::new(tc, "signal")?;
            options.set(tc, key.into(), signal_obj.into())?;
            let recv = v8::undefined(tc).into();
            f.call(tc, recv, &[parsed, options.into()])
        })();
        if tc.is_execution_terminating() {
            return Err(Error::Terminated);
        }
        // A callback that throws returns a rejected promise (`Promise<any>` callbacks).
        let resolver = v8::PromiseResolver::new(tc).ok_or(Error::Terminated)?;
        match called {
            Some(v) => resolver.resolve(tc, v),
            None => {
                let e = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
                tc.reset();
                resolver.reject(tc, e)
            }
        };
        resolver.get_promise(tc)
    };
    let _ = outcome.then2(cx.scope, fulfilled, rejected);
    super::activated(cx, &name, api)
}

fn uuid_of(cx: &mut Cx<'_, '_, '_>, args: &v8::FunctionCallbackArguments) -> u64 {
    args.data().number_value(cx.scope).unwrap_or(0.0) as u64
}

/// Takes the running execution `uuid` (`None` when it was cancelled meanwhile).
fn take_running(cx: &mut Cx<'_, '_, '_>, uuid: u64) -> Option<Running> {
    let mut st = cx.st();
    let at = st.webmcp.running.iter().position(|r| r.uuid == uuid)?;
    Some(st.webmcp.running.remove(at))
}

fn fulfilled(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let uuid = uuid_of(cx, args);
        if let Some(r) = take_running(cx, uuid) {
            let v = args.get(0);
            let text = {
                let scope = &mut *cx.scope;
                v8::tc_scope!(let tc, scope);
                let s = v8::json::stringify(tc, v).map(|s| s.to_rust_string_lossy(tc));
                tc.reset();
                s
            };
            let result = match text {
                Some(t) if t != "undefined" => Ok(t),
                _ => Err("OperationError"),
            };
            answer(cx, r.caller, Kind::ToolDone { uuid, result });
        }
        cx.ret(())
    });
}

fn rejected(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let uuid = uuid_of(cx, args);
        if let Some(r) = take_running(cx, uuid) {
            answer(
                cx,
                r.caller,
                Kind::ToolDone {
                    uuid,
                    result: Err("OperationError"),
                },
            );
        }
        cx.ret(())
    });
}

/// The caller's side: the execution finished (unless it was abandoned meanwhile).
fn done(cx: &mut Cx<'_, '_, '_>, uuid: u64, result: &Result<String, &'static str>) -> R<()> {
    let (frames, _) = frame_of(cx);
    {
        let mut f = frames.borrow_mut();
        let Some(at) = f.executions.iter().position(|e| e.uuid == uuid) else {
            return Ok(());
        };
        f.executions.remove(at);
    }
    let call = {
        let mut st = cx.st();
        let at = st.webmcp.calls.iter().position(|c| c.uuid == uuid);
        at.map(|i| st.webmcp.calls.remove(i))
    };
    let Some(call) = call else { return Ok(()) };
    let r = v8::Local::new(cx.scope, &call.resolver);
    match result {
        Ok(text) => {
            let s = cx.str(text);
            let _ = r.resolve(cx.scope, s.into());
        }
        Err(name) => {
            let message = match *name {
                "NotFoundError" => "the tool is not registered, or not exposed to this document",
                "AbortError" => "the tool's document was unloaded",
                _ => "the tool failed",
            };
            let e = cv::error_value(cx, Error::dom(name, message)).ok_or(Error::Terminated)?;
            let _ = r.reject(cx.scope, e);
        }
    }
    Ok(())
}

/// The owner's side: the caller abandoned the execution.
fn cancel(cx: &mut Cx<'_, '_, '_>, uuid: u64) -> R<()> {
    let Some(r) = take_running(cx, uuid) else {
        return Ok(());
    };
    super::super::net::abort(cx, r.signal)?;
    super::cancelled(cx, &r.name, r.api)
}
