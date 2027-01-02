//! Globals sites read at startup: `screen`, the `CSS` namespace, `DOMParser` and
//! `createHTMLDocument` (inert documents), `MessageChannel`, `InputEvent`.

use pageon_dom::{NodeData, NodeId};

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::{Iface, InputEventInit};
use crate::realm::{EventData, InputData, Slot, Target};

// ----- screen -----

pub mod screen {
    use super::*;

    fn size(cx: &Cx<'_, '_, '_>) -> (i32, i32) {
        let v = cx.realm.screen();
        (
            i32::try_from(v.width).unwrap_or(i32::MAX),
            i32::try_from(v.height).unwrap_or(i32::MAX),
        )
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<i32> {
        Ok(size(cx).0)
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<i32> {
        Ok(size(cx).1)
    }

    pub fn get_avail_width(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<i32> {
        Ok(size(cx).0)
    }

    pub fn get_avail_height(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<i32> {
        Ok(size(cx).1)
    }

    pub fn get_color_depth(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u32> {
        Ok(24)
    }

    pub fn get_pixel_depth(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u32> {
        Ok(24)
    }

    pub fn get_orientation(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(crate::dom::platform_apis::orientation(cx))
    }
}

// ----- CSS -----

pub mod css {
    use super::*;

    /// CSSOM's serialize-an-identifier.
    pub fn escape(_cx: &mut Cx<'_, '_, '_>, _this: Obj, ident: String) -> R<String> {
        let chars: Vec<char> = ident.chars().collect();
        let mut out = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let first_dash = i == 1 && chars[0] == '-';
            match c {
                '\0' => out.push('\u{FFFD}'),
                '\u{1}'..='\u{1f}' | '\u{7f}' => out.push_str(&format!("\\{:x} ", c as u32)),
                '0'..='9' if i == 0 || first_dash => out.push_str(&format!("\\{:x} ", c as u32)),
                '-' if i == 0 && chars.len() == 1 => out.push_str("\\-"),
                c if c as u32 >= 0x80 || c == '-' || c == '_' || c.is_ascii_alphanumeric() => {
                    out.push(c);
                }
                c => {
                    out.push('\\');
                    out.push(c);
                }
            }
        }
        Ok(out)
    }

    /// `CSS.supports(property, value)` or `CSS.supports(conditionText)`, as `@supports`
    /// evaluates them.
    pub fn supports(_cx: &mut Cx<'_, '_, '_>, _this: Obj, a: String, b: Option<String>) -> R<bool> {
        Ok(match b {
            Some(value) => !a.is_empty() && pageon_layout::css_supports(&format!("({a}: {value})")),
            None => pageon_layout::css_supports(&a),
        })
    }
}

// ----- DOMParser, createHTMLDocument -----

/// A new document in the realm's arena, never connected to the realm's own: no browsing
/// context, so nothing in it runs, loads or lays out. Its scripts are marked already started.
pub(crate) fn inert_document(cx: &Cx<'_, '_, '_>, html: &str) -> NodeId {
    let parsed = pageon_dom::parse_inert(html);
    let mut dom = cx.dom_mut();
    let doc = dom.create(NodeData::Document);
    let mut kids = Vec::new();
    for c in parsed.children(parsed.root()).collect::<Vec<_>>() {
        if let Some(n) = dom.copy(Some(&parsed), c, true) {
            let _ = dom.append(doc, n);
            kids.push(n);
        }
    }
    drop(dom);
    crate::dom::mark_scripts_started(cx, &kids);
    doc
}

pub mod dom_parser {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        Ok(cx.alloc(Iface::DOMParser, Slot::Serializer))
    }

    /// `parseFromString(string, type)`: an inert document.
    pub fn parse_from_string(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        text: String,
        ty: String,
    ) -> R<Obj> {
        match ty.as_str() {
            "text/html" => Ok(Obj::Node(inert_document(cx, &text))),
            "text/xml" | "application/xml" | "application/xhtml+xml" | "image/svg+xml" => {
                Ok(Obj::Node(crate::dom::xml::parse(cx, &text, &ty)))
            }
            _ => Err(Error::Type(format!(
                "Failed to execute 'parseFromString' on 'DOMParser': The provided value '{ty}' is not a valid enum value of type DOMParserSupportedType."
            ))),
        }
    }
}

// ----- MessageChannel -----

/// One end of a `MessageChannel`.
#[derive(Debug, Default, Clone)]
pub struct Port {
    /// The other end (slab id).
    pub peer: Option<u32>,
    /// Messages wait until the port is started (`start()` or setting `onmessage`).
    pub started: bool,
    /// Closed (or transferred away) ends neither send nor receive.
    pub closed: bool,
    /// Messages that arrived before the port started, with the ports they carry.
    pub waiting: Vec<(Value, Vec<u32>)>,
    /// The page-wide id once this port or its other end crossed documents: messages then go
    /// through the frame tree's mailbox (`peer` is unset).
    pub global: Option<u64>,
}

fn port<T>(cx: &Cx<'_, '_, '_>, id: u32, f: impl FnOnce(&mut Port) -> T) -> R<T> {
    match cx.st().slot_mut(id) {
        Some(Slot::Port(p)) => Ok(f(p)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// Queues `data` for the port as a task (delivered by the engine in posting order).
fn queue(cx: &Cx<'_, '_, '_>, to: u32, data: Value, ports: Vec<u32>) {
    let realm = cx.realm.id;
    let mail = crate::realm::Mail::Port {
        realm,
        to,
        data,
        ports,
    };
    cx.realm.shared.borrow_mut().post(mail);
}

/// Hands a message to a port: queued as a task once the port started, kept until then.
fn arrive(cx: &Cx<'_, '_, '_>, to: u32, data: Value, ports: Vec<u32>) -> R<()> {
    let (started, closed) = port(cx, to, |p| (p.started, p.closed))?;
    if closed {
        return Ok(());
    }
    if started {
        queue(cx, to, data, ports);
    } else {
        port(cx, to, |p| p.waiting.push((data, ports)))?;
    }
    Ok(())
}

/// A port in realm `realm` of this engine (this one or a same-origin frame's).
fn port_at<T>(cx: &Cx<'_, '_, '_>, realm: usize, id: u32, f: impl FnOnce(&mut Port) -> T) -> R<T> {
    if realm == cx.realm.id {
        return port(cx, id, f);
    }
    let r = cx
        .realm
        .shared
        .borrow()
        .realms
        .get(realm)
        .and_then(|r| r.upgrade());
    let Some(r) = r else {
        return Err(Error::Type("Illegal invocation".into()));
    };
    let mut st = r.st.borrow_mut();
    match st.slot_mut(id) {
        Some(Slot::Port(p)) => Ok(f(p)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// The context of realm `realm`'s document in the frame tree (this realm's: `own`).
fn context_of(cx: &Cx<'_, '_, '_>, realm: usize, own: u32) -> u32 {
    if realm == cx.realm.id {
        return own;
    }
    cx.realm
        .shared
        .borrow()
        .realms
        .get(realm)
        .and_then(|r| r.upgrade())
        .and_then(|r| r.st.borrow().frame.as_ref().map(|f| f.1))
        .unwrap_or(own)
}

/// Writes a message for another document, a worker or a port: a structured clone of `value`
/// with what `transfer` moves, and the page-wide ids of the `MessagePort`s among it. `sender`
/// is the port posting, which cannot carry itself. [`receive`] reads it.
pub(crate) fn send(
    cx: &mut Cx<'_, '_, '_>,
    value: &Value,
    transfer: Vec<Value>,
    sender: Option<u32>,
) -> R<(Vec<u8>, Vec<u64>)> {
    let (found, ports, rest) = ports_of(cx, transfer, sender)?;
    let data = crate::dom::session::serialize_transfer(cx, value, &rest, ports)?;
    Ok((data, take_ports(cx, found)?))
}

/// Reads a message that [`send`] wrote: its value and its ports, now this document's.
pub(crate) fn receive(cx: &mut Cx<'_, '_, '_>, data: &[u8], ports: &[u64]) -> R<(Value, Vec<u32>)> {
    let ports = adopt_ports(cx, ports);
    let objects = ports.iter().map(|p| {
        let o = cx.wrap(Obj::Slab(*p));
        v8::Global::new(cx.scope, o)
    });
    let objects = objects.collect();
    let value = crate::dom::session::deserialize_with(cx, data, objects)?;
    Ok((value, ports))
}

/// Ports by realm and slab id, their objects, and the other things of a transfer list.
type Listed = (Vec<(usize, u32)>, Vec<Value>, Vec<Value>);

/// The `MessagePort`s of a transfer list, each free to move. A port may come from a
/// same-origin frame's realm.
fn ports_of(cx: &mut Cx<'_, '_, '_>, transfer: Vec<Value>, sender: Option<u32>) -> R<Listed> {
    let mut found: Vec<(usize, u32)> = Vec::new();
    let (mut objects, mut rest) = (Vec::new(), Vec::new());
    for t in transfer {
        let v = cx.local(&t);
        let at = match crate::cv::foreign_slab(cx, v, Iface::MessagePort) {
            Some(at) => Some(at),
            None => {
                let v = cx.local(&t);
                match crate::cv::obj(cx, v, Iface::MessagePort) {
                    Ok(o) => Some((cx.realm.id, o.slab()?)),
                    Err(_) => None,
                }
            }
        };
        let Some(at) = at else {
            rest.push(t);
            continue;
        };
        let closed = port_at(cx, at.0, at.1, |p| p.closed)?;
        let own_sender = at.0 == cx.realm.id && sender == Some(at.1);
        if found.contains(&at) || own_sender || closed {
            return Err(Error::dom(
                "DataCloneError",
                format!(
                    "Failed to execute 'postMessage': Port at index {} is a duplicate, \
                     the source port, or already neutered.",
                    found.len()
                ),
            ));
        }
        found.push(at);
        objects.push(t);
    }
    if found.is_empty() {
        return Ok((found, objects, rest));
    }
    let (frames, _) = crate::frames::frame_of(cx);
    let mut fresh = 0;
    for &(r, id) in &found {
        if port_at(cx, r, id, |p| p.global.is_none())? {
            fresh += 1;
        }
    }
    if frames.borrow().ports.len() + 2 * fresh > crate::frames::MAX_PORTS {
        return Err(Error::dom(
            "DataCloneError",
            format!(
                "Failed to execute 'postMessage': more than {} MessagePorts transferred on this page.",
                crate::frames::MAX_PORTS
            ),
        ));
    }
    Ok((found, objects, rest))
}

/// Moves ports out of their documents: their objects there are closed, and each travels as a
/// page-wide id.
fn take_ports(cx: &mut Cx<'_, '_, '_>, found: Vec<(usize, u32)>) -> R<Vec<u64>> {
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let (frames, own) = crate::frames::frame_of(cx);
    let mut ids = Vec::with_capacity(found.len());
    for (realm, id) in found {
        let (peer, global, waiting) = port_at(cx, realm, id, |p| {
            p.closed = true;
            (p.peer.take(), p.global, std::mem::take(&mut p.waiting))
        })?;
        let g = match global {
            Some(g) => g,
            None => {
                // A port still entangled within its document: both ends get page-wide ids,
                // the one staying there keeps its object.
                let ctx = context_of(cx, realm, own);
                let mut f = frames.borrow_mut();
                let g = f.ports.len() as u64;
                f.ports.push(crate::frames::PortLink {
                    peer: g + 1,
                    ..Default::default()
                });
                f.ports.push(crate::frames::PortLink {
                    peer: g,
                    home: peer.map(|q| (ctx, realm, q)),
                    closed: peer.is_none(),
                    ..Default::default()
                });
                drop(f);
                if let Some(q) = peer {
                    port_at(cx, realm, q, |p| {
                        p.peer = None;
                        p.global = Some(g + 1);
                    })?;
                }
                g
            }
        };
        // What waited at the port travels with it (serialized here; same engine).
        let mut moved = Vec::with_capacity(waiting.len());
        for (v, inner) in waiting {
            let inner = inner.iter().map(|p| {
                let o: v8::Local<'_, v8::Value> = cx.wrap(Obj::Slab(*p)).into();
                cx.keep(o)
            });
            let inner = inner.collect();
            moved.push(send(cx, &v, inner, None)?);
        }
        let mut f = frames.borrow_mut();
        if let Some(link) = f.ports.get_mut(g as usize) {
            link.home = None;
            link.pending.splice(0..0, moved);
        }
        ids.push(g);
    }
    Ok(ids)
}

/// Makes the ports a message carried into this document's objects: each takes over what
/// arrived for it on the way.
fn adopt_ports(cx: &mut Cx<'_, '_, '_>, ids: &[u64]) -> Vec<u32> {
    let (frames, own) = crate::frames::frame_of(cx);
    let mut out = Vec::with_capacity(ids.len());
    for &g in ids {
        let slab = cx.st().alloc(
            Iface::MessagePort,
            Slot::Port(Box::new(Port {
                global: Some(g),
                ..Port::default()
            })),
        );
        let pending = {
            let mut f = frames.borrow_mut();
            let Some(link) = f.ports.get_mut(g as usize) else {
                continue;
            };
            link.home = Some((own, cx.realm.id, slab));
            std::mem::take(&mut link.pending)
        };
        for (bytes, inner) in pending {
            if let Ok((v, inner)) = receive(cx, &bytes, &inner) {
                let _ = port(cx, slab, |p| p.waiting.push((v, inner)));
            }
        }
        out.push(slab);
    }
    out
}

/// Sends a message to the other end of transferred port `g`, wherever it lives now.
fn send_remote(cx: &mut Cx<'_, '_, '_>, g: u64, data: Vec<u8>, ports: Vec<u64>) {
    let (frames, own) = crate::frames::frame_of(cx);
    let origin = cx.st().origin.clone();
    let mut f = frames.borrow_mut();
    let Some(peer) = f.ports.get(g as usize).map(|l| l.peer) else {
        return;
    };
    let Some(link) = f.ports.get_mut(peer as usize) else {
        return;
    };
    if link.closed {
        return;
    }
    match link.home {
        Some((to, _, _)) => {
            let sent = crate::frames::sent(cx);
            let full = f.enqueue(crate::frames::Message {
                sent,
                from: own,
                to,
                origin,
                target_origin: None,
                data,
                ports,
                kind: crate::frames::Kind::Port { port: peer },
            }) == Err(true);
            drop(f);
            if full {
                crate::frames::mail_full(cx, "MessagePort.postMessage");
            }
        }
        None if link.pending.len() < crate::frames::MAX_MAIL => link.pending.push((data, ports)),
        None => {}
    }
}

/// A message for transferred port `g` reached this document: handed to its object here, or
/// sent on if the port moved again meanwhile.
pub(crate) fn port_arrived(cx: &mut Cx<'_, '_, '_>, g: u64, data: Vec<u8>, ports: Vec<u64>) {
    let (frames, own) = crate::frames::frame_of(cx);
    let home = frames.borrow().ports.get(g as usize).and_then(|l| l.home);
    match home {
        Some((ctx, realm, slab)) if ctx == own && realm == cx.realm.id => {
            let Ok((v, inner)) = receive(cx, &data, &ports) else {
                return;
            };
            let _ = arrive(cx, slab, v, inner);
        }
        _ => {
            // Re-address it from its sender's side: the peer of `g` sends to `g`.
            let peer = frames.borrow().ports.get(g as usize).map(|l| l.peer);
            if let Some(peer) = peer {
                send_remote(cx, peer, data, ports);
            }
        }
    }
}

/// Starts a port: what waited is delivered.
fn start_port(cx: &Cx<'_, '_, '_>, id: u32) -> R<()> {
    let waiting = port(cx, id, |p| {
        p.started = true;
        std::mem::take(&mut p.waiting)
    })?;
    for (d, ports) in waiting {
        queue(cx, id, d, ports);
    }
    Ok(())
}

/// Delivers one message to a port: a `message` event, unless the port closed meanwhile.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, to: u32, data: Value, ports: Vec<u32>) -> R<()> {
    if port(cx, to, |p| p.closed).unwrap_or(true) {
        return Ok(());
    }
    let time = {
        let sh = cx.realm.shared.borrow();
        sh.now - sh.origin
    };
    let ev = EventData {
        ty: "message".into(),
        initialized: true,
        trusted: true,
        time,
        detail: Some(data),
        message: Some(Box::new((String::new(), String::new(), None))),
        ports,
        ..EventData::default()
    };
    let e = cx.alloc(Iface::MessageEvent, Slot::Event(Box::new(ev)));
    crate::dom::event_target::dispatch(cx, Target::Object(to), e).map(|_| ())
}

pub mod message_channel {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        let a = cx
            .st()
            .alloc(Iface::MessagePort, Slot::Port(Box::default()));
        let b = cx
            .st()
            .alloc(Iface::MessagePort, Slot::Port(Box::default()));
        port(cx, a, |p| p.peer = Some(b))?;
        port(cx, b, |p| p.peer = Some(a))?;
        Ok(cx.alloc(Iface::MessageChannel, Slot::Channel(a, b)))
    }

    fn ends(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(u32, u32)> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Channel(a, b)) => Ok((*a, *b)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_port1(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(Obj::Slab(ends(cx, this)?.0))
    }

    pub fn get_port2(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(Obj::Slab(ends(cx, this)?.1))
    }
}

pub mod message_port {
    use super::*;

    /// `postMessage(message, transfer)`: a structured clone queued for the other end, in
    /// this document or, once an end was transferred, in another one. `MessagePort`s in
    /// `transfer` move with the message.
    pub fn post_message(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        message: Value,
        transfer: Vec<Value>,
    ) -> R<()> {
        let id = this.slab()?;
        let (peer, closed, global) = port(cx, id, |p| (p.peer, p.closed, p.global))?;
        // The other end in the transfer list dooms the message: the transfer happens, the
        // message is dropped (HTML's "doomed").
        let doomed = peer.is_some_and(|peer| {
            transfer.iter().any(|t| {
                let v = cx.local(t);
                crate::cv::obj(cx, v, Iface::MessagePort)
                    .ok()
                    .and_then(|o| o.slab().ok())
                    == Some(peer)
            })
        });
        let (data, ports) = send(cx, &message, transfer, Some(id))?;
        if closed || doomed {
            return Ok(());
        }
        if let Some(g) = global {
            send_remote(cx, g, data, ports);
            return Ok(());
        }
        match peer {
            Some(peer) => {
                let (data, ports) = receive(cx, &data, &ports)?;
                arrive(cx, peer, data, ports)
            }
            None => Ok(()),
        }
    }

    /// `postMessage(message, transfer)` or `postMessage(message, {transfer})`: both overloads.
    pub(crate) fn post_message_any(
        scope: &mut v8::PinScope,
        args: v8::FunctionCallbackArguments,
        mut rv: v8::ReturnValue,
    ) {
        crate::cv::call(scope, &args, &mut rv, |cx, args| {
            let this = cx.this(args, Iface::MessagePort)?;
            if args.length() == 0 {
                return Err(Error::args("MessagePort.postMessage", 0));
            }
            let message = crate::cv::value(cx, args.get(0));
            let second = args.get(1);
            let list = if second.is_array() {
                second
            } else if let Ok(o) = v8::Local::<v8::Object>::try_from(second) {
                let key = cx.str("transfer");
                o.get(cx.scope, key.into())
                    .unwrap_or_else(|| v8::undefined(cx.scope).into())
            } else {
                v8::undefined(cx.scope).into()
            };
            let transfer = if list.is_null_or_undefined() {
                Vec::new()
            } else {
                crate::cv::seq(cx, list, |cx, v| Ok(crate::cv::value(cx, v)))?
            };
            post_message(cx, this, message, transfer)?;
            cx.ret(())
        });
    }

    pub fn start(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        start_port(cx, this.slab()?)
    }

    pub fn close(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.slab()?;
        let (peer, global) = port(cx, id, |p| {
            p.closed = true;
            (p.peer.take(), p.global)
        })?;
        if let Some(peer) = peer {
            let _ = port(cx, peer, |p| p.peer = None);
        }
        if let Some(g) = global {
            let (frames, _) = crate::frames::frame_of(cx);
            if let Some(link) = frames.borrow_mut().ports.get_mut(g as usize) {
                link.closed = true;
            }
        }
        Ok(())
    }
}

pub mod message_event_target {
    use super::*;

    pub fn get_onmessage(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        crate::cv::handler_get(cx, this, "message")
    }

    /// Setting `onmessage` starts the port, as in browsers.
    pub fn set_onmessage(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Value>) -> R<()> {
        crate::cv::handler_set(cx, this, "message", v)?;
        if let Ok(id) = this.slab()
            && matches!(cx.st().slot(id), Some(Slot::Port(_)))
        {
            start_port(cx, id)?;
        }
        Ok(())
    }

    pub fn get_onmessageerror(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        crate::cv::handler_get(cx, this, "messageerror")
    }

    pub fn set_onmessageerror(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Value>) -> R<()> {
        crate::cv::handler_set(cx, this, "messageerror", v)
    }
}

// ----- InputEvent -----

pub mod input_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: InputEventInit) -> R<Obj> {
        let time = {
            let sh = cx.realm.shared.borrow();
            sh.now - sh.origin
        };
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time,
            ui_detail: init.detail,
            input: InputData::default(),
            input_kind: Some(Box::new((init.input_type, init.data, init.is_composing))),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::InputEvent, Slot::Event(Box::new(data))))
    }

    fn kind(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(String, Option<String>, bool)> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Event(e)) => Ok(e.input_kind.as_deref().cloned().unwrap_or_default()),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_input_type(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(kind(cx, this)?.0)
    }

    pub fn get_data(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        Ok(kind(cx, this)?.1)
    }

    pub fn get_is_composing(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(kind(cx, this)?.2)
    }

    pub fn get_data_transfer(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        crate::dom::editing::event_transfer(cx, this)
    }

    /// `getTargetRanges()`: what a `beforeinput` would change, as static ranges.
    pub fn get_target_ranges(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        let Obj::Slab(id) = this else {
            return Err(Error::Type("Illegal invocation".into()));
        };
        let ranges = match cx.st().slot(id) {
            Some(Slot::Event(e)) if e.dispatching && e.ty == "beforeinput" => e.ranges.clone(),
            Some(Slot::Event(_)) => Vec::new(),
            _ => return Err(Error::Type("Illegal invocation".into())),
        };
        Ok(ranges
            .into_iter()
            .map(|(s, e)| crate::dom::ranges::new_static(cx, s, e))
            .collect())
    }
}
