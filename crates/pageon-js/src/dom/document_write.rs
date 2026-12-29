//! `document.open`, `write`, `writeln` and `close`.
//!
//! While the page parses, the text goes right after the running script and is parsed next
//! (scripts in it run like any parsed script). Afterwards a script writes a new document in
//! place of the one that is there, most often into an empty frame: its nodes are there after
//! each call, its scripts run in their order, and `load` fires after `close` and the last
//! script.

use pageon_dom::{NodeId, ParseOptions, Parser, Step};

use crate::cv::{Cx, Obj, R};
use crate::modules::ScriptJob;
use crate::realm::Target;

/// Most bytes a document's scripts write after it was parsed.
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Most documents scripts write in the place of one.
const MAX_DOCUMENTS: u32 = 64;

/// A document that a script writes, or wrote and whose `load` has not fired.
#[derive(Debug)]
pub struct Typed {
    /// `None` after `close`.
    parser: Option<Parser>,
    /// A job takes up what was written.
    queued: bool,
}

/// What scripts wrote after the document was parsed.
#[derive(Debug, Default)]
pub struct Writes {
    now: Option<Typed>,
    documents: u32,
    bytes: usize,
}

impl Writes {
    /// Whether a parser is still open.
    pub(crate) fn open(&self) -> bool {
        self.now.is_some()
    }
}

fn text(cx: &mut Cx<'_, '_, '_>, args: &v8::FunctionCallbackArguments) -> R<String> {
    let mut out = String::new();
    for i in 0..args.length() {
        out.push_str(&crate::cv::string(cx, args.get(i))?);
    }
    Ok(out)
}

fn refuse(cx: &Cx<'_, '_, '_>, why: &str) {
    crate::dom::console_line(cx, "warn", why.into());
}

fn has_src(cx: &Cx<'_, '_, '_>, script: NodeId) -> bool {
    cx.dom()
        .get(script)
        .is_some_and(|n| n.attr("src").is_some())
}

/// Puts an empty document in the place of the one that is there; `false` when it stays.
fn open(cx: &mut Cx<'_, '_, '_>) -> R<bool> {
    {
        let mut st = cx.st();
        if st.written.is_some() || (st.writes.now.is_some() && st.current_script.is_some()) {
            return Ok(false);
        }
        if st.writes.documents >= MAX_DOCUMENTS {
            drop(st);
            refuse(cx, "document.open: too many documents were written here.");
            return Ok(false);
        }
        st.writes.documents += 1;
        st.writes.now = None;
    }
    let root = cx.dom().root();
    let kids: Vec<NodeId> = cx.dom().children(root).collect();
    for k in kids {
        crate::dom::detach(cx, k)?;
    }
    let url = crate::frames::writer_url(cx);
    {
        let mut st = cx.st();
        for t in [Target::Window, Target::Node(root)] {
            st.listeners.remove(&t);
            st.handlers.retain(|(_, h, _), _| *h != t);
        }
        if let Some(url) = url {
            st.url = url;
        }
        st.ready_state = "loading";
        st.writes.now = Some(Typed {
            parser: Some(Parser::over(
                cx.realm.dom.clone(),
                ParseOptions { scripting: true },
            )),
            queued: false,
        });
    }
    Ok(true)
}

/// Has the engine take up what was written, once.
fn queue(cx: &Cx<'_, '_, '_>) {
    if let Some(t) = cx.st().writes.now.as_mut()
        && !std::mem::replace(&mut t.queued, true)
    {
        let realm = cx.realm.id;
        let mut sh = cx.realm.shared.borrow_mut();
        sh.scripts.push_back(ScriptJob::Written { realm });
    }
}

fn append(cx: &mut Cx<'_, '_, '_>, s: &str) -> R<()> {
    if let Some(w) = cx.st().written.as_mut() {
        w.push_str(s);
        return Ok(());
    }
    if cx.st().writes.bytes.saturating_add(s.len()) > MAX_BYTES {
        refuse(cx, "document.write: too much text was written here.");
        return Ok(());
    }
    cx.st().writes.bytes += s.len();
    let script = cx.st().current_script.filter(|&n| cx.dom().is_connected(n));
    if let Some(script) = script {
        if cx.st().writes.now.is_some() {
            return after(cx, script, s);
        }
        if has_src(cx, script) {
            refuse(
                cx,
                "document.write of a script that was loaded later is ignored: it would replace the document.",
            );
            return Ok(());
        }
    }
    if cx
        .st()
        .writes
        .now
        .as_ref()
        .is_none_or(|t| t.parser.is_none())
        && !open(cx)?
    {
        return Ok(());
    }
    let parser = cx.st().writes.now.as_mut().and_then(|t| t.parser.take());
    let Some(mut parser) = parser else {
        return Ok(());
    };
    parser.feed(s);
    let mut scripts = Vec::new();
    while let Step::Script(n) = parser.step() {
        scripts.push(n);
    }
    if let Some(t) = cx.st().writes.now.as_mut() {
        t.parser = Some(parser);
    }
    crate::modules::written(cx, &scripts);
    queue(cx);
    Ok(())
}

/// Puts what a script of a written document writes behind the script.
fn after(cx: &mut Cx<'_, '_, '_>, script: NodeId, s: &str) -> R<()> {
    let Some(parent) = cx.dom().parent(script) else {
        return Ok(());
    };
    let context = cx
        .dom()
        .get(parent)
        .and_then(|n| n.local_name().map(str::to_owned))
        .unwrap_or_else(|| "body".into());
    let nodes = crate::dom::parse_running(cx, &context, false, s);
    // Behind what the script wrote before.
    let last = cx.st().last_written.filter(|&(by, _)| by == script);
    let mut place = last
        .map(|(_, n)| n)
        .filter(|&n| cx.dom().parent(n) == Some(parent))
        .unwrap_or(script);
    for n in nodes {
        let next = cx.dom().next_sibling(place);
        crate::dom::insert(cx, parent, n, next)?;
        place = n;
    }
    cx.st().last_written = Some((script, place));
    Ok(())
}

fn close(cx: &mut Cx<'_, '_, '_>) {
    let parser = cx.st().writes.now.as_mut().and_then(|t| t.parser.take());
    if let Some(parser) = parser {
        drop(parser.finish());
        queue(cx);
    }
}

impl crate::Engine {
    /// Takes up what scripts wrote into the document of `realm`: links, frames and custom
    /// elements; after `close` and the last script in order, its `load`.
    pub(crate) fn run_written(&mut self, realm: usize) {
        let Some(r) = self.realm(realm).cloned() else {
            return;
        };
        let closed = match r.st.borrow_mut().writes.now.as_mut() {
            Some(t) => {
                t.queued = false;
                t.parser.is_none()
            }
            None => return,
        };
        let _ = self.input(realm, "document.write", |cx| {
            let root = cx.dom().root();
            let kids: Vec<NodeId> = cx.dom().children(root).collect();
            crate::modules::inserted(cx, &kids);
            let frames = {
                let dom = cx.dom();
                dom.traverse(root).any(|e| {
                    matches!(e, pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("iframe")))
                })
            };
            if frames {
                crate::frames::wanted(cx);
            }
            Ok(())
        });
        self.upgrade_custom_elements(realm);
        let waits = self
            .shared
            .borrow()
            .in_order
            .iter()
            .any(|&(at, _)| at == realm);
        // The last of these scripts asks again.
        if !closed || waits {
            return;
        }
        r.st.borrow_mut().writes.now = None;
        let root = Target::Node(r.dom.borrow().root());
        self.set_ready_state(realm, "interactive");
        self.fire(realm, root, "DOMContentLoaded", true);
        self.set_ready_state(realm, "complete");
        self.fire(realm, Target::Window, "load", false);
        if let Some((parent, owner)) = crate::frames::owner_of(&r) {
            self.fire(parent, Target::Node(owner), "load", false);
        }
    }

    /// Whether a written document waits for its scripts to fire `load`.
    pub(crate) fn writes_wait(&self, realm: usize) -> bool {
        self.realm(realm).is_some_and(|r| {
            let st = r.st.borrow();
            st.writes.now.as_ref().is_some_and(|t| t.parser.is_none())
        })
    }
}

fn call(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
    f: impl FnOnce(&mut Cx<'_, '_, '_>, &v8::FunctionCallbackArguments) -> R<()>,
) {
    crate::cv::call(scope, &args, &mut rv, |cx, args| {
        cx.this(args, crate::generated::Iface::Document)?;
        f(cx, args)?;
        cx.ret(())
    });
}

/// `write(...text)`.
pub(crate) fn write_any(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    call(scope, args, rv, |cx, args| {
        let t = text(cx, args)?;
        append(cx, &t)
    });
}

/// `writeln(...text)`.
pub(crate) fn writeln_any(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    call(scope, args, rv, |cx, args| {
        let t = text(cx, args)?;
        append(cx, &format!("{t}\n"))
    });
}

/// `close()`.
pub(crate) fn close_any(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    call(scope, args, rv, |cx, _| {
        close(cx);
        Ok(())
    });
}

/// `open()` gives the document; `open(url, name, features)` is `window.open`.
pub(crate) fn open_any(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    crate::cv::call(scope, &args, &mut rv, |cx, args| {
        let this = cx.this(args, crate::generated::Iface::Document)?;
        if args.length() > 2 {
            let url = crate::cv::string(cx, args.get(0))?;
            let name = crate::cv::string(cx, args.get(1))?;
            let features = crate::cv::string(cx, args.get(2))?;
            let w: Option<Obj> = crate::dom::window::open(cx, this, url, name, features)?;
            return cx.ret(w);
        }
        open(cx)?;
        cx.ret(this)
    });
}
