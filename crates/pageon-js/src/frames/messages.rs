//! `postMessage` between windows: what may be sent, when it is delivered.

use super::*;

/// `postMessage(message, targetOrigin | {targetOrigin}, transfer)` on a remote window.
pub(super) fn remote_post(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let Some(to) = args.data().uint32_value(scope) else {
        return;
    };
    with_realm(scope, |cx| {
        let r = (|| {
            let (message, target, transfer) = post_args(cx, &args)?;
            post(cx, to, &message, &target, transfer)
        })();
        if let Err(e) = r {
            cv::throw(cx, e);
        }
    });
}

/// `postMessage(message, targetOrigin, transfer)` or `postMessage(message, options)`: the
/// message, target origin (`/` when left out) and transfer list. An object second argument
/// (an array too) is the options dictionary, as WebIDL overload resolution picks it.
pub(super) fn post_args(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
) -> R<(Value, String, Vec<Value>)> {
    if args.length() < 1 {
        return Err(Error::args("Window.postMessage", 0));
    }
    let message = cx.keep(args.get(0));
    let second = args.get(1);
    let (target, transfer) = if second.is_object() && !second.is_string() {
        let o = cv::object(cx, second, "WindowPostMessageOptions")?;
        let target = cv::get(cx, o, "targetOrigin")?;
        let target = if target.is_undefined() {
            "/".to_string()
        } else {
            cv::string(cx, target)?
        };
        let transfer = cv::get(cx, o, "transfer")?;
        (target, transfer)
    } else if second.is_null_or_undefined() {
        ("/".to_string(), args.get(2))
    } else {
        (cv::string(cx, second)?, args.get(2))
    };
    let transfer = if transfer.is_null_or_undefined() {
        Vec::new()
    } else {
        cv::seq(cx, transfer, |cx, v| Ok(cv::value(cx, v)))?
    };
    Ok((message, target, transfer))
}

/// `postMessage` on this realm's own window (either overload): a message to this document.
pub(crate) fn window_post_any(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let (message, target, transfer) = post_args(cx, args)?;
        let own = frame_of(cx).1;
        post(cx, own, &message, &target, transfer)?;
        cx.ret(())
    });
}

/// Queues a message from this document to context `to`; `MessagePort`s in `transfer` move
/// with it.
pub(crate) fn post(
    cx: &mut Cx<'_, '_, '_>,
    to: u32,
    message: &Value,
    target_origin: &str,
    transfer: Vec<Value>,
) -> R<()> {
    let (frames, own) = frame_of(cx);
    // The sender is the realm whose script calls (another realm of this engine when a script
    // posts through a frame's window), as browsers take the incumbent realm.
    let caller = crate::realm::entered(cx.scope)
        .filter(|r| !Rc::ptr_eq(r, &cx.realm) && Rc::ptr_eq(&r.shared, &cx.realm.shared));
    let (own, origin) = match caller.and_then(|r| {
        let st = r.st.borrow();
        st.frame
            .as_ref()
            .filter(|(f, _)| Rc::ptr_eq(f, &frames))
            .map(|(_, c)| (*c, st.origin.clone()))
    }) {
        Some(sender) => sender,
        None => (own, cx.st().origin.clone()),
    };
    let target = match target_origin {
        "*" => None,
        "/" => Some(origin.clone()),
        s => match url::Url::parse(s) {
            Ok(u) => Some(u.origin().ascii_serialization()),
            Err(_) => {
                return Err(Error::dom(
                    "SyntaxError",
                    format!("Invalid target origin '{s}' in a call to 'postMessage'."),
                ));
            }
        },
    };
    let other = outside(cx, to);
    if other.is_some() && !transfer.is_empty() {
        return Err(Error::dom(
            "DataCloneError",
            "nothing can be transferred to a window in another tab",
        ));
    }
    let (ports, rest) = crate::dom::basics::take_ports(cx, transfer, None)?;
    let data = crate::dom::session::serialize_transfer(cx, message, &rest)?;
    if data.len() > crate::dom::session::MAX_STATE {
        return Err(Error::dom(
            "DataCloneError",
            "the message is larger than 16 MiB",
        ));
    }
    if let Some((windows, id)) = other {
        let sent = own_window(cx).is_none_or(|from| {
            windows.borrow_mut().post(Letter {
                from,
                to: id,
                origin,
                target_origin: target,
                data,
            })
        });
        if !sent {
            mail_full(cx, "postMessage");
        }
        return Ok(());
    }
    let queued = frames.borrow_mut().enqueue(Message {
        sent: sent(cx),
        from: own,
        to,
        origin,
        target_origin: target,
        data,
        ports,
        kind: Kind::Post,
    });
    if queued == Err(true) {
        mail_full(cx, "postMessage");
    }
    Ok(())
}

/// The stamp of a message sent now.
pub(crate) fn sent(cx: &Cx<'_, '_, '_>) -> (u64, crate::realm::Due) {
    let mut sh = cx.realm.shared.borrow_mut();
    (sh.engine, sh.stamp(0.0))
}

/// Reports a full mailbox.
pub(crate) fn mail_full(cx: &Cx<'_, '_, '_>, what: &str) {
    mail_full_at(cx, what, MAX_MAIL);
}

/// Reports a mailbox where `most` messages wait: once, however many a page still sends.
pub(crate) fn mail_full_at(cx: &Cx<'_, '_, '_>, what: &str, most: usize) {
    let text = format!("{what}: {most} messages are already waiting; further messages are dropped");
    let mut sh = cx.realm.shared.borrow_mut();
    if sh.errors.iter().all(|e| e.message != text) {
        sh.error(crate::PageErrorKind::Exception, text, what);
    }
}

impl crate::Engine {
    /// Puts the messages waiting for this engine's documents in its task queue: its own where
    /// they were sent, another engine's behind what is due now (each has its own clock).
    pub(crate) fn collect_mail(&mut self) {
        let Some(frames) = self.frame_tree() else {
            return;
        };
        if frames.borrow().mailbox.is_empty() {
            return;
        }
        let id = self.id();
        let mine = frames.borrow_mut().take_for(id);
        let mut sh = self.shared.borrow_mut();
        for m in mine {
            let (from, due) = m.sent;
            let due = if from == id { due } else { sh.stamp(0.0) };
            sh.mail.insert(due, crate::realm::Mail::Frame(m));
        }
    }

    /// Delivers a message to one of the engine's documents as a `message` event; dropped when
    /// the target's origin does not match.
    pub(crate) fn frame_mail(&mut self, m: &Message) {
        let Some(frames) = self.frame_tree() else {
            return;
        };
        if let Kind::Cast { key, cast } = &m.kind {
            crate::dom::broadcast::here(&self.shared, key, cast, None);
            return;
        }
        let target = {
            let f = frames.borrow();
            match m.kind {
                // A port's realm (a worker's too); one that moved on is sent after it.
                Kind::Port { port } => f
                    .ports
                    .get(port as usize)
                    .and_then(|l| l.home)
                    .filter(|h| h.0 == m.to)
                    .map(|h| h.1)
                    .or_else(|| f.entries.get(m.to as usize).and_then(|e| e.realm)),
                _ => f.entries.get(m.to as usize).and_then(|e| {
                    let matches = m.target_origin.as_ref().is_none_or(|t| *t == e.origin);
                    e.realm.filter(|_| matches)
                }),
            }
        };
        let Some(realm) = target else { return };
        let (_, fired) = self.guarded(|e| {
            e.with_cx(realm, |cx| deliver(cx, m));
        });
        self.terminated(fired, "message");
    }
}

/// Delivers one message to this document: a `message` event, or WebMCP's tool mail.
pub(super) fn deliver(cx: &mut Cx<'_, '_, '_>, m: &Message) {
    if let Kind::Port { port } = m.kind {
        crate::dom::basics::port_arrived(cx, port, m.data.clone(), m.ports.clone());
        return;
    }
    if m.kind != Kind::Post {
        crate::dom::webmcp::deliver(cx, m);
        return;
    }
    let Ok(data) = crate::dom::session::deserialize(cx, &m.data) else {
        return;
    };
    let ports = crate::dom::basics::adopt_ports(cx, &m.ports);
    let own = frame_of(cx).1;
    let source = if m.from == own {
        Obj::Window
    } else {
        Obj::Frame(m.from, Part::Window)
    };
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
        message: Some(Box::new((m.origin.clone(), String::new(), Some(source)))),
        ports,
        ..EventData::default()
    };
    let e = cx.alloc(Iface::MessageEvent, Slot::Event(Box::new(ev)));
    let _ = crate::dom::event_target::dispatch(cx, Target::Window, e);
}

/// `MessageEvent`: what `postMessage` delivers.
#[allow(missing_docs)]
pub mod message_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: MessageEventInit) -> R<Obj> {
        let source = match &init.source {
            Some(v) => {
                let v = cx.local(v);
                let global = cx.scope.get_current_context().global(cx.scope);
                if v.strict_equals(global.into()) {
                    Some(Obj::Window)
                } else if let Ok(o) = v8::Local::<v8::Object>::try_from(v)
                    && let Some(c) = remote_context(cx, o)
                {
                    Some(Obj::Frame(c, Part::Window))
                } else if v.is_null_or_undefined() {
                    None
                } else {
                    return Err(Error::Type(
                        "Failed to construct 'MessageEvent': The provided value is not a window."
                            .into(),
                    ));
                }
            }
            None => None,
        };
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
            detail: init.data,
            message: Some(Box::new((init.origin, init.last_event_id, source))),
            ports: init.ports.iter().filter_map(|p| p.slab().ok()).collect(),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::MessageEvent, Slot::Event(Box::new(data))))
    }

    fn fields<T>(cx: &mut Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&EventData) -> T) -> R<T> {
        match cx.realm.st.borrow().slot(this.slab()?) {
            Some(Slot::Event(e)) => Ok(f(e)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_ports(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        Ok(fields(cx, this, |e| e.ports.clone())?
            .into_iter()
            .map(Obj::Slab)
            .collect())
    }

    pub fn get_data(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        match fields(cx, this, |e| e.detail.clone())? {
            Some(v) => Ok(v),
            None => {
                let n = v8::null(cx.scope);
                Ok(cx.keep(n.into()))
            }
        }
    }

    pub fn get_origin(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        fields(cx, this, |e| {
            e.message.as_ref().map(|m| m.0.clone()).unwrap_or_default()
        })
    }

    pub fn get_last_event_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        fields(cx, this, |e| {
            e.message.as_ref().map(|m| m.1.clone()).unwrap_or_default()
        })
    }

    pub fn get_source(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let source = fields(cx, this, |e| e.message.as_ref().and_then(|m| m.2))?;
        Ok(source.map(|o| {
            let w: v8::Local<v8::Value> = cx.wrap(o).into();
            cx.keep(w)
        }))
    }
}
