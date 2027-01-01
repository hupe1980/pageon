//! Windows of another origin: the few members that a script may use.

use super::*;

/// The wrapper of `obj` in another realm of this engine (its main world).
pub(super) fn in_realm<'s>(
    cx: &mut Cx<'_, 's, '_>,
    realm: Rc<Realm>,
    obj: Obj,
) -> Option<v8::Local<'s, v8::Object>> {
    let kept = enter(cx, realm, |other| {
        let o = other.wrap(obj);
        v8::Global::new(other.scope, o)
    })?;
    Some(v8::Local::new(cx.scope, &kept))
}

/// Runs `f` in another realm of this engine (its main world).
pub(crate) fn enter<T>(
    cx: &mut Cx<'_, '_, '_>,
    realm: Rc<Realm>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T,
) -> Option<T> {
    let ctx = realm.worlds.borrow().first().map(|w| w.context.clone())?;
    let context = v8::Local::new(cx.scope, &ctx);
    let scope = &mut v8::ContextScope::new(cx.scope, context);
    Some(f(&mut Cx {
        scope,
        realm,
        world: 0,
    }))
}

/// An object of another realm of this engine, as that realm wraps it.
pub(crate) fn wrap_foreign<'s>(
    cx: &mut Cx<'_, 's, '_>,
    realm: u32,
    obj: Obj,
) -> v8::Local<'s, v8::Object> {
    foreign(cx, realm)
        .ok()
        .and_then(|r| in_realm(cx, r, obj))
        .unwrap_or_else(|| v8::Object::new(cx.scope))
}

/// Another realm of this engine.
pub(crate) fn foreign(cx: &Cx<'_, '_, '_>, realm: u32) -> crate::cv::R<Rc<Realm>> {
    let realms = &cx.realm.shared.borrow().realms;
    realms
        .get(realm as usize)
        .and_then(std::rc::Weak::upgrade)
        .ok_or_else(|| crate::cv::Error::dom("NotSupportedError", crate::cv::FOREIGN))
}

/// The window `o` of another document, as an argument.
pub(crate) fn window_arg(cx: &mut Cx<'_, '_, '_>, o: v8::Local<'_, v8::Object>) -> Option<Obj> {
    let (frames, _) = frame_of(cx);
    let context = match crate::realm::of_global(cx.scope, o) {
        Some(realm) => {
            let engine = cx.realm.shared.borrow().engine;
            let at = (frames.borrow().entries.iter())
                .position(|e| e.engine == engine && e.realm == Some(realm))?;
            u32::try_from(at).ok()?
        }
        None => holder_context(cx.scope, o)?,
    };
    let known = wrap(cx, context, Part::Window);
    known
        .strict_equals(o.into())
        .then_some(Obj::Frame(context, Part::Window))
}

/// What `Obj::Frame` stands for, as this realm and world see it.
pub(crate) fn wrap<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
    part: Part,
) -> v8::Local<'s, v8::Object> {
    let (frames, own) = frame_of(cx);
    let found = match part {
        Part::Window => Some(window(cx, &frames, own, context)),
        Part::Document => {
            let realm = local_realm(cx, &frames.borrow(), context);
            realm.and_then(|r| {
                let root = r.dom.borrow().root();
                in_realm(cx, r, Obj::Node(root))
            })
        }
        Part::Owner => {
            let (parent, owner) = {
                let f = frames.borrow();
                let e = f.entries.get(context as usize);
                (e.and_then(|e| e.parent), e.and_then(|e| e.owner))
            };
            let realm = parent.and_then(|p| local_realm(cx, &frames.borrow(), p));
            realm
                .zip(owner)
                .and_then(|(r, n)| in_realm(cx, r, Obj::Node(n)))
        }
    };
    found.unwrap_or_else(|| v8::Object::new(cx.scope))
}

/// A window: this one, another realm's of this engine, or a remote window.
pub(super) fn window<'s>(
    cx: &mut Cx<'_, 's, '_>,
    frames: &Rc<RefCell<Frames>>,
    own: u32,
    context: u32,
) -> v8::Local<'s, v8::Object> {
    if context == own {
        return cx.scope.get_current_context().global(cx.scope);
    }
    let local = local_realm(cx, &frames.borrow(), context);
    if let Some(r) = local
        && let Some(ctx) = r.worlds.borrow().first().map(|w| w.context.clone())
    {
        let context = v8::Local::new(cx.scope, &ctx);
        return context.global(cx.scope);
    }
    remote(cx, context)
}

/// The cached object of a remote window (`member` `""`) or one of its members.
pub(super) fn cached<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
    member: &'static str,
    make: impl FnOnce(&mut Cx<'_, 's, '_>) -> v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Object> {
    let key = (cx.world, context, member);
    let hit = cx.st().remote.get(&key).cloned();
    if let Some(g) = hit {
        return v8::Local::new(cx.scope, &g);
    }
    let o = make(cx);
    let g = v8::Global::new(cx.scope, o);
    cx.st().remote.insert(key, g);
    o
}

/// A remote window: a null-prototype object whose properties are intercepted.
pub(super) fn remote<'s>(cx: &mut Cx<'_, 's, '_>, context: u32) -> v8::Local<'s, v8::Object> {
    cached(cx, context, "", |cx| {
        let t = v8::ObjectTemplate::new(cx.scope);
        t.set_internal_field_count(1);
        t.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(remote_get)
                .setter(remote_set)
                .deleter(remote_delete)
                .definer(remote_define),
        );
        t.set_indexed_property_handler(
            v8::IndexedPropertyHandlerConfiguration::new()
                .getter(remote_index)
                .setter(remote_index_set)
                .deleter(remote_index_delete)
                .definer(remote_index_define),
        );
        holder_object(cx, &t, context)
    })
}

pub(super) fn holder_object<'s>(
    cx: &mut Cx<'_, 's, '_>,
    t: &v8::Local<'_, v8::ObjectTemplate>,
    context: u32,
) -> v8::Local<'s, v8::Object> {
    let o = t
        .new_instance(cx.scope)
        .unwrap_or_else(|| v8::Object::new(cx.scope));
    let id = v8::Integer::new_from_unsigned(cx.scope, context);
    o.set_internal_field(0, id.into());
    let null = v8::null(cx.scope);
    o.set_prototype(cx.scope, null.into());
    o
}

/// The context a remote window (or its `location`) stands for, if `o` is one of this realm's.
pub(crate) fn remote_context(cx: &mut Cx<'_, '_, '_>, o: v8::Local<'_, v8::Object>) -> Option<u32> {
    let entries: Vec<(u32, v8::Global<v8::Object>)> = cx
        .st()
        .remote
        .iter()
        .filter(|((w, _, m), _)| *w == cx.world && m.is_empty())
        .map(|((_, c, _), g)| (*c, g.clone()))
        .collect();
    entries
        .into_iter()
        .find(|(_, g)| v8::Local::new(cx.scope, g).strict_equals(o.into()))
        .map(|(c, _)| c)
}

/// The context id in a remote object's internal field.
pub(super) fn holder_context(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
) -> Option<u32> {
    if holder.internal_field_count() < 1 {
        return None;
    }
    let d = holder.get_internal_field(scope, 0)?;
    let v = v8::Local::<v8::Value>::try_from(d).ok()?;
    v.uint32_value(scope)
}

/// Runs `f` in the accessing realm.
pub(super) fn with_realm<T>(
    scope: &mut v8::PinScope<'_, '_>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T,
) -> Option<T> {
    let (realm, world) = crate::realm::current(scope)?;
    let mut cx = Cx {
        scope,
        realm,
        world,
    };
    Some(f(&mut cx))
}

pub(super) fn security_error(cx: &mut Cx<'_, '_, '_>) {
    let origin = cx.st().origin.clone();
    cv::throw(
        cx,
        Error::dom(
            "SecurityError",
            format!(
                "Blocked a frame with origin \"{origin}\" from accessing a cross-origin frame."
            ),
        ),
    );
}

pub(super) fn key_name(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
) -> Option<String> {
    (!key.is_symbol()).then(|| key.to_rust_string_lossy(scope))
}

pub(super) fn remote_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    // Symbols (`@@toStringTag`, `@@hasInstance`, …) read as undefined: the prototype is null.
    let Some(name) = key_name(scope, key) else {
        return v8::Intercepted::kNo;
    };
    // `then` reads as undefined, so a remote window can resolve a promise.
    if name == "then" {
        return v8::Intercepted::kNo;
    }
    let holder = args.holder();
    let Some(context) = holder_context(scope, holder) else {
        return v8::Intercepted::kNo;
    };
    with_realm(scope, |cx| {
        let v: v8::Local<'_, v8::Value> = match name.as_str() {
            "window" | "self" | "frames" => holder.into(),
            "length" => {
                let (frames, _) = frame_of(cx);
                let n = frames.borrow().children(context).len();
                v8::Integer::new_from_unsigned(cx.scope, u32::try_from(n).unwrap_or(0)).into()
            }
            "top" | "parent" => {
                let (frames, _) = frame_of(cx);
                let target = {
                    let f = frames.borrow();
                    if name == "top" {
                        f.top(context)
                    } else {
                        f.entries
                            .get(context as usize)
                            .and_then(|e| e.parent)
                            .unwrap_or(context)
                    }
                };
                wrap(cx, target, Part::Window).into()
            }
            "opener" => match outside(cx, context) {
                Some((w, id)) if w.borrow().opener(id) == own_window(cx) => {
                    wrap(cx, 0, Part::Window).into()
                }
                _ => v8::null(cx.scope).into(),
            },
            "closed" => {
                let closed = outside(cx, context).is_some_and(|(w, id)| w.borrow().closed(id));
                v8::Boolean::new(cx.scope, closed).into()
            }
            "postMessage" => member_fn(cx, context, "postMessage", remote_post).into(),
            "close" => member_fn(cx, context, "close", remote_close).into(),
            "focus" => member_fn(cx, context, "focus", remote_noop).into(),
            "blur" => member_fn(cx, context, "blur", remote_noop).into(),
            "location" => remote_location(cx, context).into(),
            // A child frame by name (its window, whatever its origin).
            _ => match named_child(cx, context, &name) {
                Some(child) => wrap(cx, child, Part::Window).into(),
                None => {
                    security_error(cx);
                    return;
                }
            },
        };
        rv.set(v8::Local::new(&*cx.scope, v));
    });
    v8::Intercepted::kYes
}

pub(super) fn remote_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let name = key_name(scope, key);
    let context = holder_context(scope, args.holder());
    with_realm(scope, |cx| {
        if name.as_deref() == Some("location") {
            send(cx, context, value, false);
        } else {
            security_error(cx);
        }
    });
    v8::Intercepted::kYes
}

pub(super) fn remote_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _key: v8::Local<'s, v8::Name>,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

pub(super) fn remote_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _key: v8::Local<'s, v8::Name>,
    _desc: &v8::PropertyDescriptor,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

pub(super) fn remote_index<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(context) = holder_context(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let found = with_realm(scope, |cx| {
        let (frames, _) = frame_of(cx);
        let child = frames
            .borrow()
            .children(context)
            .get(index as usize)
            .copied()?;
        let w = wrap(cx, child, Part::Window);
        rv.set(v8::Local::new(&*cx.scope, w).into());
        Some(())
    })
    .flatten();
    if found.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

pub(super) fn remote_index_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _index: u32,
    _value: v8::Local<'s, v8::Value>,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

pub(super) fn remote_index_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _index: u32,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

pub(super) fn remote_index_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _index: u32,
    _desc: &v8::PropertyDescriptor,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

/// A remote window's `location`: `href` and `replace` exist; writing either sends the window
/// there ([`go`]); reading is a cross-origin access.
pub(super) fn remote_location<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
) -> v8::Local<'s, v8::Object> {
    cached(cx, context, "location", |cx| {
        let t = v8::ObjectTemplate::new(cx.scope);
        t.set_internal_field_count(1);
        t.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(location_get)
                .setter(location_set)
                .deleter(remote_delete)
                .definer(remote_define),
        );
        holder_object(cx, &t, context)
    })
}

pub(super) fn location_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_name(scope, key) else {
        return v8::Intercepted::kNo;
    };
    if name == "then" {
        return v8::Intercepted::kNo;
    }
    let Some(context) = holder_context(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    with_realm(scope, |cx| {
        if name == "replace" {
            let f = member_fn(cx, context, "location.replace", location_replace);
            rv.set(v8::Local::new(&*cx.scope, f).into());
        } else if let Some(url) = same_origin_url(cx, context) {
            // A window of another tab with this origin: its address reads as usual, so a page
            // can wait for the window it opened to come back.
            match name.as_str() {
                "reload" => {
                    let f = member_fn(cx, context, "location.reload", location_reload);
                    rv.set(v8::Local::new(&*cx.scope, f).into());
                }
                "href" | "origin" | "protocol" | "host" | "hostname" | "port" | "pathname"
                | "search" | "hash" => {
                    let part =
                        crate::dom::html::url_part(url::Url::parse(&url).ok().as_ref(), &name);
                    if let Some(s) = v8::String::new(cx.scope, &part) {
                        rv.set(v8::Local::new(&*cx.scope, s).into());
                    }
                }
                _ => security_error(cx),
            }
        } else {
            security_error(cx);
        }
    });
    v8::Intercepted::kYes
}

pub(super) fn location_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let name = key_name(scope, key);
    let context = holder_context(scope, args.holder());
    with_realm(scope, |cx| {
        if name.as_deref() == Some("href") {
            send(cx, context, value, false);
        } else {
            security_error(cx);
        }
    });
    v8::Intercepted::kYes
}

pub(super) fn location_replace(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let context = args.data().uint32_value(scope);
    let value = args.get(0);
    with_realm(scope, |cx| send(cx, context, value, true));
}

pub(super) fn location_reload(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let context = args.data().uint32_value(scope);
    with_realm(scope, |cx| {
        if let Some((windows, id)) = context.and_then(|c| outside(cx, c))
            && same_origin_url(cx, context.unwrap_or_default()).is_some()
        {
            let client = cx.st().client.clone();
            let request = None;
            windows.borrow_mut().send(id, Sent { client, request });
        }
    });
}

/// `close()` on the window of another tab.
pub(super) fn remote_close(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let context = args.data().uint32_value(scope);
    with_realm(scope, |cx| {
        if let Some((windows, id)) = context.and_then(|c| outside(cx, c)) {
            windows.borrow_mut().close_by_script(id);
        }
    });
}

/// A member function of a remote window, made once per (world, window, member).
pub(super) fn member_fn<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
    member: &'static str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) -> v8::Local<'s, v8::Object> {
    cached(cx, context, member, |cx| {
        let data = v8::Integer::new_from_unsigned(cx.scope, context);
        v8::Function::builder(callback)
            .data(data.into())
            .build(cx.scope)
            .map_or_else(|| v8::Object::new(cx.scope), Into::into)
    })
}

pub(super) fn remote_noop(
    _scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
}
