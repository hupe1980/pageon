//! The call context and the WebIDL ↔ V8 conversions used by the generated bindings.

use std::cell::{Ref, RefMut};
use std::rc::Rc;

use pageon_dom::{Dom, NodeId};

use crate::generated::Iface;
use crate::realm::{Realm, Slot, State, Target};

/// A JavaScript value kept beyond a callback.
pub type Value = v8::Global<v8::Value>;
/// A binding result.
pub type R<T> = Result<T, Error>;
/// Internal fields of every wrapper: interface, index (node or slab), generation.
pub const FIELDS: usize = 3;

/// What a wrapper stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Obj {
    /// A DOM node of the realm's document.
    Node(NodeId),
    /// The realm's global object.
    Window,
    /// A non-node object (event, collection, style declaration, …) in the realm's slab.
    Slab(u32),
    /// Another frame's window, document or `<iframe>`, by context id (see [`crate::frames`]).
    Frame(u32, Part),
    /// A node of another document of this engine (realm, node): insertions adopt it
    /// ([`crate::dom::adopt`]), most else refuses it.
    Foreign(u32, NodeId),
    /// Another object of another document of this engine (realm, slab id).
    Away(u32, u32),
}

/// What of another frame an [`Obj::Frame`] stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// Its window (the realm's global, or a remote window).
    Window,
    /// Its document (same engine only).
    Document,
    /// Its `<iframe>` element in the parent (same engine only).
    Owner,
}

impl Obj {
    /// The node, or a `TypeError`.
    pub fn node(self) -> R<NodeId> {
        match self {
            Obj::Node(n) => Ok(n),
            Obj::Foreign(..) => Err(Error::dom("NotSupportedError", FOREIGN)),
            _ => Err(Error::Type("not a node".into())),
        }
    }

    /// The slab id, or a `TypeError`.
    pub fn slab(self) -> R<u32> {
        match self {
            Obj::Slab(s) => Ok(s),
            Obj::Away(..) => Err(Error::dom("NotSupportedError", FOREIGN)),
            _ => Err(Error::Type("illegal invocation".into())),
        }
    }
}

/// Why an object of another document is refused.
pub const FOREIGN: &str = "The object belongs to another document.";

/// A binding failure, thrown into JavaScript.
#[derive(Debug)]
pub enum Error {
    /// `TypeError`.
    Type(String),
    /// `RangeError`.
    Range(String),
    /// A `DOMException` with its name.
    Dom(&'static str, String),
    /// A JavaScript exception to rethrow.
    Thrown(Value),
    /// Execution is being terminated (time or memory limit): unwind silently.
    Terminated,
}

impl Error {
    /// Missing required argument `i` of `ctx` (`Interface.member`).
    pub fn args(ctx: &str, i: i32) -> Self {
        let (iface, member) = ctx.split_once('.').unwrap_or((ctx, ""));
        let n = i + 1;
        Error::Type(format!(
            "Failed to execute '{member}' on '{iface}': {n} argument{} required, but only {i} present.",
            if n == 1 { "" } else { "s" }
        ))
    }

    /// A `DOMException`.
    pub fn dom(name: &'static str, msg: impl Into<String>) -> Self {
        Error::Dom(name, msg.into())
    }
}

/// A value returned to JavaScript, built without V8 lifetimes.
#[derive(Debug)]
pub enum Out {
    /// `undefined`.
    Undefined,
    /// `null`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number.
    Num(f64),
    /// A string.
    Str(String),
    /// A string as [`Text`] holds it.
    Text(String),
    /// A wrapped object.
    Obj(Obj),
    /// A JavaScript value.
    Value(Value),
    /// An array.
    List(Vec<Out>),
}

/// Rust values that convert to [`Out`].
pub trait IntoOut {
    /// The conversion.
    fn into_out(self) -> Out;
}

macro_rules! num_out {
    ($($t:ty),*) => {$(impl IntoOut for $t { fn into_out(self) -> Out { Out::Num(self as f64) } })*};
}
num_out!(i8, u8, i16, u16, i32, u32, i64, u64, f64);

impl IntoOut for () {
    fn into_out(self) -> Out {
        Out::Undefined
    }
}
impl IntoOut for bool {
    fn into_out(self) -> Out {
        Out::Bool(self)
    }
}
/// A string that may hold half a surrogate pair, written as UTF-8 (see `wide`).
#[derive(Debug, Clone)]
pub struct Text(pub String);

impl IntoOut for Text {
    fn into_out(self) -> Out {
        Out::Text(self.0)
    }
}

impl IntoOut for String {
    fn into_out(self) -> Out {
        Out::Str(self)
    }
}
impl IntoOut for Obj {
    fn into_out(self) -> Out {
        Out::Obj(self)
    }
}
impl IntoOut for Value {
    fn into_out(self) -> Out {
        Out::Value(self)
    }
}
impl IntoOut for Out {
    fn into_out(self) -> Out {
        self
    }
}
impl<T: IntoOut> IntoOut for Option<T> {
    fn into_out(self) -> Out {
        self.map_or(Out::Null, IntoOut::into_out)
    }
}
impl<T: IntoOut> IntoOut for Vec<T> {
    fn into_out(self) -> Out {
        Out::List(self.into_iter().map(IntoOut::into_out).collect())
    }
}

/// `(Node or DOMString)` arguments.
#[derive(Debug)]
pub enum NodeOrString {
    /// A node.
    Node(Obj),
    /// A string (becomes a text node).
    Str(String),
}

/// The options of `createElement`: the `is` member, or the string older pages give; empty
/// without one.
pub fn is_option(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<String> {
    let v = match v8::Local::<v8::Object>::try_from(v) {
        Ok(o) => {
            let k = cx.str("is");
            v8::tc_scope!(let tc, &mut *cx.scope);
            match o.get(tc, k.into()) {
                Some(v) => v,
                None => {
                    let e = tc.exception().map(|e| v8::Global::new(tc, e));
                    return Err(e.map_or(Error::Terminated, Error::Thrown));
                }
            }
        }
        Err(_) => v,
    };
    if v.is_null_or_undefined() {
        return Ok(String::new());
    }
    string(cx, v)
}

/// `(SomeOptions or boolean)` arguments.
#[derive(Debug)]
pub enum OrBool<D> {
    /// The dictionary.
    Dict(D),
    /// The boolean.
    Bool(bool),
}

/// How a `[Reflect]` attribute maps its content attribute.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // all kinds the generator can emit
pub enum Reflect {
    /// `DOMString`: the value, or `""`.
    Str,
    /// `DOMString?`: the value, or `null`.
    NullableStr,
    /// `USVString` URL: resolved against the document URL.
    Url,
    /// `boolean`: presence.
    Bool,
    /// `long` with a default.
    Long(i64),
    /// `long` limited to non-negative numbers (`maxLength`): -1 when absent or negative.
    NonNegative,
    /// `unsigned long` with a default.
    Unsigned(u64),
    /// `double` with a default.
    Double(f64),
    /// One of the known words, in any case.
    Keyword {
        known: &'static [&'static str],
        /// The value without the attribute (`None`: `null`).
        missing: Option<&'static str>,
        /// The value for another word.
        invalid: &'static str,
    },
}

/// The context of one call from JavaScript into the engine.
pub struct Cx<'a, 's, 'i> {
    /// The V8 scope.
    pub scope: &'a mut v8::PinScope<'s, 'i>,
    /// The realm (document, wrappers, listeners).
    pub realm: Rc<Realm>,
    /// The world the call runs in (0: the page's main world; others are isolated worlds of
    /// protocol clients, with their own wrappers).
    pub world: u32,
}

impl<'s> Cx<'_, 's, '_> {
    /// The realm's document.
    pub fn dom(&self) -> Ref<'_, Dom> {
        self.realm.dom.borrow()
    }

    /// The realm's document, for changes (counts a mutation, so layout is recomputed).
    pub fn dom_mut(&self) -> RefMut<'_, Dom> {
        self.realm.st.borrow_mut().mutations += 1;
        self.realm.dom.borrow_mut()
    }

    /// The realm's document, for changes that do not affect layout (live ranges, the
    /// selection, a text field's caret): no relayout follows.
    pub fn dom_quiet(&self) -> RefMut<'_, Dom> {
        self.realm.dom.borrow_mut()
    }

    /// The realm's state.
    pub fn st(&self) -> RefMut<'_, State> {
        self.realm.st.borrow_mut()
    }

    /// Converts and returns a value.
    pub fn ret<T: IntoOut>(&mut self, v: T) -> R<Out> {
        Ok(v.into_out())
    }

    /// Returns what a constructor made, with the prototype of `new.target` when a class
    /// extends the interface (`class Bus extends EventTarget`).
    pub fn constructed(&mut self, args: &v8::FunctionCallbackArguments, obj: Obj) -> R<Out> {
        if args.new_target().is_object() {
            let o = self.wrap(obj);
            self.subclass(args, o);
        }
        self.ret(obj)
    }

    /// [`Self::constructed`] for an interface whose wrapper the implementation makes itself
    /// (`ImageData`).
    pub fn constructed_value(
        &mut self,
        args: &v8::FunctionCallbackArguments,
        made: Value,
    ) -> R<Out> {
        if let Ok(o) = v8::Local::<v8::Object>::try_from(self.local(&made)) {
            self.subclass(args, o);
        }
        self.ret(made)
    }

    fn subclass(&mut self, args: &v8::FunctionCallbackArguments, o: v8::Local<'_, v8::Object>) {
        if let Ok(nt) = v8::Local::<v8::Object>::try_from(args.new_target()) {
            let key = self.str("prototype");
            if let Some(proto) = nt.get(self.scope, key.into()).filter(|p| p.is_object())
                && o.get_prototype(self.scope)
                    .is_none_or(|current| !current.strict_equals(proto))
            {
                let _ = o.set_prototype(self.scope, proto);
            }
        }
    }

    /// Returns an already converted value.
    pub fn ret_value(&mut self, v: Out) -> R<Out> {
        Ok(v)
    }

    /// A V8 string.
    pub fn str(&self, s: &str) -> v8::Local<'s, v8::String> {
        v8::String::new(self.scope, s).unwrap_or_else(|| v8::String::empty(self.scope))
    }

    /// The string that a [`Text`] holds.
    pub fn text(&self, s: &str) -> v8::Local<'s, v8::String> {
        match crate::wide::decode(s) {
            Some(units) => {
                v8::String::new_from_two_byte(self.scope, &units, v8::NewStringType::Normal)
                    .unwrap_or_else(|| v8::String::empty(self.scope))
            }
            None => self.str(s),
        }
    }

    /// A local handle for a kept value.
    pub fn local(&self, v: &Value) -> v8::Local<'s, v8::Value> {
        v8::Local::new(self.scope, v)
    }

    /// Keeps a value beyond this call.
    pub fn keep(&self, v: v8::Local<'_, v8::Value>) -> Value {
        v8::Global::new(self.scope, v)
    }

    /// The receiver of a call, checked against the expected interface.
    pub fn this(&mut self, args: &v8::FunctionCallbackArguments, iface: Iface) -> R<Obj> {
        let this = args.this();
        let global = self.scope.get_current_context().global(self.scope);
        if this.strict_equals(global.into()) {
            let own = if self.realm.worker.is_some() {
                Iface::DedicatedWorkerGlobalScope
            } else {
                Iface::Window
            };
            return if own.is_a(iface) {
                Ok(Obj::Window)
            } else {
                Err(illegal())
            };
        }
        unwrap_obj(self, this.into(), iface)
    }

    /// The wrapper of an object (created once, then the same object every time).
    pub fn wrap(&mut self, obj: Obj) -> v8::Local<'s, v8::Object> {
        match obj {
            Obj::Window => self.scope.get_current_context().global(self.scope),
            Obj::Frame(context, part) => crate::frames::wrap(self, context, part),
            Obj::Foreign(realm, node) => crate::frames::wrap_foreign(self, realm, Obj::Node(node)),
            Obj::Away(realm, id) => crate::frames::wrap_foreign(self, realm, Obj::Slab(id)),
            Obj::Node(id) => {
                if let Some(w) = self.realm.st.borrow().wrappers.get(&(self.world, id)) {
                    return v8::Local::new(self.scope, w);
                }
                let iface = crate::dom::node::iface_of(&self.dom(), id);
                self.wrap_as(id, iface)
            }
            Obj::Slab(i) => {
                let (iface, existing) = {
                    let st = self.realm.st.borrow();
                    let e = &st.slab[i as usize];
                    let w = e
                        .wrappers
                        .iter()
                        .find(|(w, _)| *w == self.world)
                        .map(|(_, g)| g.clone());
                    (e.iface, w)
                };
                if let Some(w) = existing {
                    return v8::Local::new(self.scope, &w);
                }
                let o = self.instance(iface, i, 0);
                let g = v8::Global::new(self.scope, o);
                self.realm.st.borrow_mut().slab[i as usize]
                    .wrappers
                    .push((self.world, g));
                o
            }
        }
    }

    /// The object of node `id` in this world from now on, of interface `iface`.
    pub(crate) fn wrap_as(&mut self, id: NodeId, iface: Iface) -> v8::Local<'s, v8::Object> {
        let o = self.instance(iface, id.index(), id.generation());
        let g = v8::Global::new(self.scope, o);
        let mut st = self.realm.st.borrow_mut();
        st.wrappers.insert((self.world, id), g);
        o
    }

    /// Runs `f` in another world of this realm: its context is entered, so wrappers, arrays and
    /// errors made by `f` are that world's.
    pub fn in_world<T>(&mut self, world: u32, f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T) -> T {
        if world == self.world {
            return f(self);
        }
        let ctx = self
            .realm
            .worlds
            .borrow()
            .get(world as usize)
            .map(|w| w.context.clone());
        let Some(ctx) = ctx else {
            return f(self);
        };
        let context = v8::Local::new(self.scope, &ctx);
        let scope = &mut v8::ContextScope::new(self.scope, context);
        let mut cx = Cx {
            scope,
            realm: self.realm.clone(),
            world,
        };
        f(&mut cx)
    }

    /// Queues a task of the document that calls `f` with `args`.
    pub(crate) fn task(
        &mut self,
        f: impl v8::MapFnTo<v8::FunctionCallback>,
        args: Vec<Value>,
    ) -> R<()> {
        let f: v8::Local<'_, v8::Value> = v8::Function::builder(f)
            .build(self.scope)
            .ok_or(Error::Terminated)?
            .into();
        let nesting = self.realm.shared.borrow().nesting;
        let t = crate::realm::Timer {
            id: 0,
            realm: self.realm.id,
            cb: v8::Global::new(self.scope, f),
            args,
            interval: None,
            frame: false,
            idle: false,
            caused: false,
            nesting,
        };
        // A task that asks for the next one is slowed down as a timer is.
        let delay = if nesting >= crate::realm::MAX_NESTING {
            4.0
        } else {
            0.0
        };
        self.realm.shared.borrow_mut().schedule(t, delay);
        Ok(())
    }

    /// The world a function or object was created in (0 if it is not a realm's).
    pub fn world_of(&mut self, v: &Value) -> u32 {
        let v = self.local(v);
        match v8::Local::<v8::Object>::try_from(v) {
            Ok(o) => self.world_of_object(o),
            Err(_) => self.world,
        }
    }

    /// The world an object was created in.
    pub fn world_of_object(&mut self, o: v8::Local<'_, v8::Object>) -> u32 {
        match o.get_creation_context(self.scope) {
            Some(c) => {
                let g = c.global(self.scope);
                crate::realm::world_of_global(self.scope, g)
            }
            None => self.world,
        }
    }

    pub(crate) fn instance(&mut self, iface: Iface, a: u32, b: u32) -> v8::Local<'s, v8::Object> {
        let t = v8::Local::new(self.scope, &self.realm.templates[iface as usize]);
        let inst = t.instance_template(self.scope);
        let o = inst
            .new_instance(self.scope)
            .unwrap_or_else(|| v8::Object::new(self.scope));
        let tag = v8::Integer::new(self.scope, i32::from(iface as u16));
        o.set_internal_field(0, tag.into());
        let ia = v8::Integer::new_from_unsigned(self.scope, a);
        o.set_internal_field(1, ia.into());
        let ib = v8::Integer::new_from_unsigned(self.scope, b);
        o.set_internal_field(2, ib.into());
        o
    }

    /// Adds a non-node object to the realm and returns its handle.
    pub fn alloc(&mut self, iface: Iface, slot: Slot) -> Obj {
        Obj::Slab(self.realm.st.borrow_mut().alloc(iface, slot))
    }

    /// Converts a returned value to JavaScript.
    pub fn js_value(&mut self, out: Out) -> v8::Local<'s, v8::Value> {
        match out {
            Out::Undefined => v8::undefined(self.scope).into(),
            Out::Null => v8::null(self.scope).into(),
            Out::Bool(b) => v8::Boolean::new(self.scope, b).into(),
            Out::Num(n) => v8::Number::new(self.scope, n).into(),
            Out::Str(s) => self.str(&s).into(),
            Out::Text(s) => self.text(&s).into(),
            Out::Obj(o) => self.wrap(o).into(),
            Out::Value(v) => self.local(&v),
            Out::List(items) => {
                let values: Vec<v8::Local<v8::Value>> =
                    items.into_iter().map(|i| self.js_value(i)).collect();
                v8::Array::new_with_elements(self.scope, &values).into()
            }
        }
    }

    /// Calls a callback interface: a function, or the object's `method`. An exception is thrown
    /// on into the page.
    pub(crate) fn call_interface(
        &mut self,
        f: &Value,
        method: &str,
        arg: v8::Local<'s, v8::Value>,
    ) -> R<Option<Value>> {
        let fv = self.local(f);
        let key = self.str(method);
        let scope = &mut *self.scope;
        v8::tc_scope!(let tc, scope);
        let call = if let Ok(func) = v8::Local::<v8::Function>::try_from(fv) {
            let undefined = v8::undefined(tc).into();
            func.call(tc, undefined, &[arg])
        } else {
            let object = v8::Local::<v8::Object>::try_from(fv).ok();
            let func = object
                .and_then(|o| o.get(tc, key.into()))
                .and_then(|m| v8::Local::<v8::Function>::try_from(m).ok());
            match (object, func) {
                (Some(o), Some(m)) => m.call(tc, o.into(), &[arg]),
                _ if tc.has_caught() => None,
                _ => {
                    return Err(Error::Type(
                        "The provided callback is no longer runnable.".into(),
                    ));
                }
            }
        };
        match call {
            Some(v) => Ok(Some(v8::Global::new(tc, v))),
            None if tc.has_terminated() || tc.is_execution_terminating() => Err(Error::Terminated),
            None => match tc.exception() {
                Some(ex) => Err(Error::Thrown(v8::Global::new(tc, ex))),
                None => Ok(None),
            },
        }
    }

    /// Calls a function value (or an object's `handleEvent`) with `this`; an exception is
    /// reported as a page error and the call returns `None`.
    pub fn invoke(
        &mut self,
        f: &Value,
        this: v8::Local<'s, v8::Value>,
        args: &[v8::Local<'s, v8::Value>],
    ) -> R<Option<Value>> {
        self.invoke_at(f, this, args, None)
    }

    pub(crate) fn invoke_at(
        &mut self,
        f: &Value,
        this: v8::Local<'s, v8::Value>,
        args: &[v8::Local<'s, v8::Value>],
        inline_node: Option<NodeId>,
    ) -> R<Option<Value>> {
        let fv = self.local(f);
        let Ok(object) = v8::Local::<v8::Object>::try_from(fv) else {
            return Ok(None);
        };
        let key = self.str("handleEvent");
        {
            let scope = &mut *self.scope;
            v8::tc_scope!(let tc, scope);
            let r = if let Ok(func) = v8::Local::<v8::Function>::try_from(fv) {
                func.call(tc, this, args)
            } else if let Some(h) = object.get(tc, key.into()) {
                match v8::Local::<v8::Function>::try_from(h) {
                    Ok(func) => func.call(tc, fv, args),
                    Err(_) => {
                        if let Some(text) = v8::String::new(tc, "'handleEvent' is not a function") {
                            let error = v8::Exception::type_error(tc, text);
                            tc.throw_exception(error);
                        }
                        None
                    }
                }
            } else {
                None
            };
            if tc.has_terminated() || tc.is_execution_terminating() {
                return Err(Error::Terminated);
            }
            let Some(ex) = tc.exception() else {
                return Ok(r.map(|v| v8::Global::new(tc, v)));
            };
            let msg = tc.message();
            let err = crate::engine::handler_error(tc, ex, msg, inline_node);
            self.realm.shared.borrow_mut().push_error(err);
        }
        crate::dom::deliver_page_errors(self)?;
        Ok(None)
    }
}

fn illegal() -> Error {
    Error::Type("Illegal invocation".into())
}

/// The object behind a wrapper, checked against an interface.
pub fn unwrap(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>, iface: Iface) -> R<Obj> {
    unwrap_obj(cx, v, iface)
}

/// What the first field of a wrapper says: its interface and, for an object that moved to
/// another document, the realm of that. Else it is in the realm that made it.
fn tagged(tag: u32) -> Option<(Iface, Option<usize>)> {
    let iface = Iface::from_index(u16::try_from(tag & 0xffff).ok()?)?;
    Some((iface, (tag >> 16).checked_sub(1).map(|r| r as usize)))
}

/// Points the wrapper `o` to the object (`a`, `b`) of realm `to`, where it moved.
pub(crate) fn point(
    scope: &mut v8::PinScope<'_, '_>,
    o: v8::Local<'_, v8::Object>,
    iface: Iface,
    to: usize,
    (a, b): (u32, u32),
) {
    let realm = u32::try_from(to + 1).unwrap_or(0) & 0xffff;
    for (i, v) in [(0, u32::from(iface as u16) | realm << 16), (1, a), (2, b)] {
        let v = v8::Integer::new_from_unsigned(scope, v);
        o.set_internal_field(i, v.into());
    }
}

/// The context to run a call on `o` in, when that is not the current one: the main world of
/// the document that `o` moved to, or of the one that made it.
pub(crate) fn home<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    o: v8::Local<'_, v8::Object>,
) -> Option<v8::Local<'s, v8::Context>> {
    let made = o.get_creation_context(scope);
    let current = scope.get_current_context();
    let elsewhere = made.filter(|c| *c != current);
    if o.internal_field_count() < FIELDS {
        return elsewhere;
    }
    let tag = v8::Local::<v8::Value>::try_from(o.get_internal_field(scope, 0)?)
        .ok()?
        .uint32_value(scope)?;
    let Some((_, Some(to))) = tagged(tag) else {
        return elsewhere;
    };
    let (realm, _) = crate::realm::current(scope)?;
    if realm.id == to {
        return None;
    }
    let to = realm.shared.borrow().realms.get(to)?.upgrade()?;
    let context = to.worlds.borrow().first()?.context.clone();
    Some(v8::Local::new(scope, &context))
}

/// The object behind any wrapper, with its interface.
pub fn unwrap_any(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Option<(Obj, Iface)> {
    let o = v8::Local::<v8::Object>::try_from(v).ok()?;
    if o.internal_field_count() < FIELDS {
        return None;
    }
    let d = o.get_internal_field(cx.scope, 0)?;
    let tag = v8::Local::<v8::Value>::try_from(d)
        .ok()?
        .uint32_value(cx.scope)?;
    let (iface, _) = tagged(tag)?;
    unwrap_obj(cx, v, iface).ok().map(|obj| (obj, iface))
}

pub(crate) fn unwrap_obj(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
    iface: Iface,
) -> R<Obj> {
    let Ok(o) = v8::Local::<v8::Object>::try_from(v) else {
        return Err(illegal());
    };
    if Iface::Window.is_a(iface) {
        let global = cx.scope.get_current_context().global(cx.scope);
        if o.strict_equals(global.into()) {
            return Ok(Obj::Window);
        }
        if iface == Iface::Window {
            return crate::frames::window_arg(cx, o).ok_or_else(illegal);
        }
    }
    if o.internal_field_count() < FIELDS {
        return Err(illegal());
    }
    let field = |i: usize| -> Option<u32> {
        let d = o.get_internal_field(cx.scope, i)?;
        let v = v8::Local::<v8::Value>::try_from(d).ok()?;
        v.uint32_value(cx.scope)
    };
    let (Some(tag), Some(a), Some(b)) = (field(0), field(1), field(2)) else {
        return Err(illegal());
    };
    let Some((actual, moved)) = tagged(tag) else {
        return Err(illegal());
    };
    if !actual.is_a(iface) {
        return Err(illegal());
    }
    // A wrapper of another document of this engine: its slot means nothing here.
    let other = moved.or_else(|| {
        let c = o.get_creation_context(cx.scope)?;
        (c != cx.scope.get_current_context())
            .then(|| crate::realm::of_global(cx.scope, c.global(cx.scope)))?
    });
    if let Some(other) = other.filter(|&r| r != cx.realm.id) {
        let other = u32::try_from(other).unwrap_or(u32::MAX);
        return Ok(if actual.is_a(Iface::Node) && actual != Iface::Attr {
            Obj::Foreign(other, NodeId::from_parts(a, b))
        } else {
            Obj::Away(other, a)
        });
    }
    // `Attr` is a `Node` in the IDL, but attributes are not nodes of pageon's document model.
    if actual.is_a(Iface::Node) && actual != Iface::Attr {
        Ok(Obj::Node(NodeId::from_parts(a, b)))
    } else {
        Ok(Obj::Slab(a))
    }
}

/// The realm and slot of a platform object of `iface` that another realm of this engine made
/// (a same-origin frame's `MessagePort`, say); `None` for anything else.
pub(crate) fn foreign_slab(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
    iface: Iface,
) -> Option<(usize, u32)> {
    let o = v8::Local::<v8::Object>::try_from(v).ok()?;
    if o.internal_field_count() < FIELDS {
        return None;
    }
    let field = |cx: &mut Cx<'_, '_, '_>, i: usize| -> Option<u32> {
        let d = o.get_internal_field(cx.scope, i)?;
        let v = v8::Local::<v8::Value>::try_from(d).ok()?;
        v.uint32_value(cx.scope)
    };
    let (actual, moved) = tagged(field(cx, 0)?)?;
    if !actual.is_a(iface) {
        return None;
    }
    let other = match moved {
        Some(r) => r,
        None => {
            let c = o.get_creation_context(cx.scope)?;
            crate::realm::of_global(cx.scope, c.global(cx.scope))?
        }
    };
    (other != cx.realm.id).then_some((other, field(cx, 1)?))
}

/// Throws a binding error into JavaScript.
pub fn throw(cx: &mut Cx<'_, '_, '_>, e: Error) {
    if let Some(ex) = error_value(cx, e) {
        cx.scope.throw_exception(ex);
    }
}

/// The JavaScript value of a binding error (to reject a promise with); `None` when execution
/// is terminating.
pub fn error_value<'s>(cx: &mut Cx<'_, 's, '_>, e: Error) -> Option<v8::Local<'s, v8::Value>> {
    Some(match e {
        Error::Terminated => return None,
        Error::Thrown(v) => cx.local(&v),
        Error::Type(m) => {
            let s = cx.str(&m);
            v8::Exception::type_error(cx.scope, s)
        }
        Error::Range(m) => {
            let s = cx.str(&m);
            v8::Exception::range_error(cx.scope, s)
        }
        Error::Dom(QUOTA, m) => {
            let o = cx.alloc(Iface::QuotaExceededError, Slot::Quota(m, [None; 2]));
            cx.wrap(o).into()
        }
        Error::Dom(name, m) => {
            let slot = Slot::Exception {
                name: name.to_string(),
                message: m,
            };
            let o = cx.alloc(Iface::DOMException, slot);
            cx.wrap(o).into()
        }
    })
}

/// The name of the `DOMException` that is an interface of its own.
pub(crate) const QUOTA: &str = "QuotaExceededError";

thread_local! {
    /// Host functions running (called from script): script is on the stack.
    static HOST_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// A task that is script of the engine runs ([`engine_script`]).
    static ENGINE_SCRIPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether script is on the stack (a host function called from it is running).
pub(crate) fn script_running() -> bool {
    HOST_DEPTH.with(|d| d.get() > 0)
}

/// HTML's "clean up after running script": with no script on the stack, the microtasks run
/// and mutation observers hear of changes (between the listeners of an event the engine
/// dispatches, as between a person's keystrokes).
pub(crate) fn clean_up(cx: &mut Cx<'_, '_, '_>) {
    if !script_running() {
        run_microtasks(cx);
    }
}

/// The same for a listener that script of the engine called, itself called by the engine: no
/// script of the page is on the stack.
pub(crate) fn clean_up_after_listener(cx: &mut Cx<'_, '_, '_>) {
    if HOST_DEPTH.with(|d| d.get() == 1) && ENGINE_SCRIPT.with(std::cell::Cell::get) {
        run_microtasks(cx);
    }
}

/// Runs a task that is script of the engine.
pub(crate) fn engine_script<T>(f: impl FnOnce() -> T) -> T {
    let before = ENGINE_SCRIPT.with(|e| e.replace(!script_running()));
    let result = f();
    ENGINE_SCRIPT.with(|e| e.set(before));
    result
}

fn run_microtasks(cx: &mut Cx<'_, '_, '_>) {
    if cx.scope.is_execution_terminating() {
        return;
    }
    cx.scope.perform_microtask_checkpoint();
    if matches!(crate::dom::observers::deliver(cx), Ok(true)) {
        cx.scope.perform_microtask_checkpoint();
    }
}

/// Runs a generated callback body: builds the context, converts the result or throws.
pub fn call<F>(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
    rv: &mut v8::ReturnValue,
    f: F,
) where
    F: FnOnce(&mut Cx<'_, '_, '_>, &v8::FunctionCallbackArguments) -> R<Out>,
{
    let Some((realm, world)) = crate::realm::current(scope) else {
        return;
    };
    // An object of another document, or one that moved there, is served in that document.
    let several = world == 0 && realm.shared.borrow().realms.len() > 1;
    if several && let Some(context) = home(scope, args.this()) {
        let failed = {
            let scope = &mut v8::ContextScope::new(scope, context);
            let Some((realm, world)) = crate::realm::current(scope) else {
                return;
            };
            let mut cx = Cx {
                scope,
                realm,
                world,
            };
            serve(&mut cx, args, rv, f)
        };
        if let Some(e) = failed {
            throw(
                &mut Cx {
                    scope,
                    realm,
                    world,
                },
                e,
            );
        }
        return;
    }
    let mut cx = Cx {
        scope,
        realm,
        world,
    };
    if let Some(e) = serve(&mut cx, args, rv, f) {
        throw(&mut cx, e);
    }
}

/// [`call`] in the document it is for; the error to throw.
fn serve<F>(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments,
    rv: &mut v8::ReturnValue,
    f: F,
) -> Option<Error>
where
    F: FnOnce(&mut Cx<'_, '_, '_>, &v8::FunctionCallbackArguments) -> R<Out>,
{
    // A bug in a binding must never unwind into V8 (that aborts the process): it becomes a
    // `TypeError` for the page and a recorded page error.
    HOST_DEPTH.with(|d| d.set(d.get() + 1));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(cx, args)));
    HOST_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    let result = result.unwrap_or_else(|p| {
        let why = p
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown".into());
        cx.realm.shared.borrow_mut().error(
            crate::PageErrorKind::Exception,
            format!("internal error in pageon: {why}"),
            "pageon",
        );
        Err(Error::Type(
            "Internal error in the engine (reported).".into(),
        ))
    });
    // Changes become records and custom element reactions before the call returns to script.
    if let Err(Error::Terminated) = crate::dom::observers::settle(cx) {
        return None;
    }
    match result {
        Ok(Out::Undefined) => None,
        Ok(out) => {
            let v = cx.js_value(out);
            rv.set(v);
            None
        }
        Err(e) => Some(e),
    }
}

/// The constructor of interfaces that have none.
pub fn illegal_constructor(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let msg =
        v8::String::new(scope, "Illegal constructor").unwrap_or_else(|| v8::String::empty(scope));
    let ex = v8::Exception::type_error(scope, msg);
    scope.throw_exception(ex);
}

/// A function template for an interface whose constructor needs `length` arguments.
pub fn interface<'s>(
    scope: &mut v8::PinScope<'s, '_, ()>,
    name: &str,
    ctor: impl v8::MapFnTo<v8::FunctionCallback>,
    length: i32,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let f = v8::FunctionTemplate::builder(ctor)
        .length(length)
        .build(scope);
    let n = v8::String::new(scope, name).unwrap_or_else(|| v8::String::empty(scope));
    f.set_class_name(n);
    // `Object.prototype.toString` names the interface (`[object Event]`), as WebIDL says.
    let tag = v8::Symbol::get_to_string_tag(scope);
    f.prototype_template(scope).set_with_attr(
        tag.into(),
        n.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    f
}

/// Adds a method.
pub fn method(
    scope: &mut v8::PinScope<'_, '_, ()>,
    target: v8::Local<'_, v8::Template>,
    name: &str,
    cb: impl v8::MapFnTo<v8::FunctionCallback>,
    length: usize,
) {
    let f = v8::FunctionTemplate::builder(cb)
        .length(i32::try_from(length).unwrap_or(0))
        .build(scope);
    let n = v8::String::new(scope, name).unwrap_or_else(|| v8::String::empty(scope));
    target.set(n.into(), f.into());
}

/// What an iterable's iterator yields.
#[derive(Debug, Clone, Copy)]
pub enum Iter {
    /// `[key, value]` pairs.
    Entries,
    /// Keys.
    Keys,
    /// Values.
    Values,
}

/// An iterator over a snapshot of `pairs` (an array iterator: `next`, and iterable itself).
pub fn iterator<T: IntoOut>(cx: &mut Cx<'_, '_, '_>, pairs: Vec<(T, T)>, kind: Iter) -> R<Value> {
    let items: Vec<v8::Local<v8::Value>> = pairs
        .into_iter()
        .map(|(k, v)| match kind {
            Iter::Entries => {
                let pair = [cx.js_value(k.into_out()), cx.js_value(v.into_out())];
                v8::Array::new_with_elements(cx.scope, &pair).into()
            }
            Iter::Keys => cx.js_value(k.into_out()),
            Iter::Values => cx.js_value(v.into_out()),
        })
        .collect();
    let arr = v8::Array::new_with_elements(cx.scope, &items);
    let key = cx.str("values");
    let f = arr
        .get(cx.scope, key.into())
        .and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
        .ok_or_else(|| Error::Type("no array iterator".into()))?;
    let it = f.call(cx.scope, arr.into(), &[]).ok_or(Error::Terminated)?;
    Ok(cx.keep(it))
}

/// `forEach(callback, thisArg)` over a snapshot of `pairs`: `callback(value, key, object)`.
pub fn for_each<T: IntoOut>(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments,
    pairs: Vec<(T, T)>,
) -> R<()> {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        return Err(Error::Type(
            "forEach: the callback is not a function".into(),
        ));
    };
    let this_arg = args.get(1);
    let obj: v8::Local<v8::Value> = args.this().into();
    for (k, v) in pairs {
        let a = [cx.js_value(v.into_out()), cx.js_value(k.into_out()), obj];
        // An exception propagates to the caller as is.
        f.call(cx.scope, this_arg, &a).ok_or(Error::Terminated)?;
    }
    Ok(())
}

/// The entry at `i` of an `iterable<K, V>` object, as it is now.
fn pair(cx: &mut Cx<'_, '_, '_>, this: Obj, i: usize) -> R<Option<(String, Out)>> {
    use crate::dom::{form_data, headers, url_search_params};
    let id = this.slab()?;
    let iface = cx.st().slab.get(id as usize).map(|e| e.iface);
    match iface {
        Some(Iface::FormData) => form_data::pair(cx, this, i),
        Some(Iface::Headers) => headers::pair(cx, this, i),
        Some(Iface::URLSearchParams) => url_search_params::pair(cx, this, i),
        _ => Err(illegal()),
    }
}

/// The iterator of an `iterable<K, V>`: it reads the object at each step, so it sees what a
/// loop's own body adds and removes (WebIDL's default iterator objects).
pub fn live_iterator(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments,
    name: &str,
    kind: Iter,
) -> R<Value> {
    let zero = v8::Integer::new(cx.scope, 0);
    let which = v8::Integer::new(cx.scope, kind as i32);
    let state =
        v8::Array::new_with_elements(cx.scope, &[args.this().into(), zero.into(), which.into()]);
    let next = v8::Function::builder(live_next)
        .data(state.into())
        .build(cx.scope)
        .ok_or(Error::Terminated)?;
    let it = v8::Object::new(cx.scope);
    if let Some(proto) = iterator_prototype(cx) {
        let _ = it.set_prototype(cx.scope, proto);
    }
    let key = cx.str("next");
    next.set_name(key);
    let _ = it.create_data_property(cx.scope, key.into(), next.into());
    let tag = v8::Symbol::get_to_string_tag(cx.scope);
    let label = cx.str(&format!("{name} Iterator"));
    let attrs = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM;
    let _ = it.define_own_property(cx.scope, tag.into(), label.into(), attrs);
    Ok(cx.keep(it.into()))
}

/// `%IteratorPrototype%`: an array iterator's prototype's prototype.
fn iterator_prototype<'s>(cx: &mut Cx<'_, 's, '_>) -> Option<v8::Local<'s, v8::Value>> {
    let arr = v8::Array::new(cx.scope, 0);
    let sym = v8::Symbol::get_iterator(cx.scope);
    let f = v8::Local::<v8::Function>::try_from(arr.get(cx.scope, sym.into())?).ok()?;
    let it = v8::Local::<v8::Object>::try_from(f.call(cx.scope, arr.into(), &[])?).ok()?;
    let own = v8::Local::<v8::Object>::try_from(it.get_prototype(cx.scope)?).ok()?;
    own.get_prototype(cx.scope)
}

fn live_next(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    call(scope, &args, &mut rv, |cx, args| {
        let state = v8::Local::<v8::Array>::try_from(args.data()).map_err(|_| illegal())?;
        let field = |i| state.get_index(cx.scope, i).ok_or_else(illegal);
        let (owner, at, kind) = (field(0)?, field(1)?, field(2)?);
        let (at, kind) = (
            at.uint32_value(cx.scope).unwrap_or(0),
            kind.uint32_value(cx.scope).unwrap_or(0),
        );
        let this = unwrap_any(cx, owner).map(|(o, _)| o).ok_or_else(illegal)?;
        let entry = pair(cx, this, at as usize)?;
        let done = entry.is_none();
        let value: v8::Local<v8::Value> = match entry {
            None => v8::undefined(cx.scope).into(),
            Some((k, v)) => {
                let next = v8::Integer::new_from_unsigned(cx.scope, at + 1);
                state.set_index(cx.scope, 1, next.into());
                match kind {
                    k_ if k_ == Iter::Keys as u32 => cx.str(&k).into(),
                    k_ if k_ == Iter::Values as u32 => cx.js_value(v),
                    _ => {
                        let pair = [cx.str(&k).into(), cx.js_value(v)];
                        v8::Array::new_with_elements(cx.scope, &pair).into()
                    }
                }
            }
        };
        let r = v8::Object::new(cx.scope);
        let (vk, dk) = (cx.str("value"), cx.str("done"));
        let done = v8::Boolean::new(cx.scope, done);
        r.create_data_property(cx.scope, vk.into(), value);
        r.create_data_property(cx.scope, dk.into(), done.into());
        let r = cx.keep(r.into());
        cx.ret(r)
    });
}

/// `forEach(callback, thisArg)` of an `iterable<K, V>`: `callback(value, key, object)`.
pub fn live_for_each(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments,
    this: Obj,
) -> R<()> {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        return Err(Error::Type(
            "forEach: the callback is not a function".into(),
        ));
    };
    let this_arg = args.get(1);
    let obj: v8::Local<v8::Value> = args.this().into();
    let mut i = 0;
    while let Some((k, v)) = pair(cx, this, i)? {
        let a = [cx.js_value(v), cx.str(&k).into(), obj];
        // An exception propagates to the caller as is.
        f.call(cx.scope, this_arg, &a).ok_or(Error::Terminated)?;
        i += 1;
    }
    Ok(())
}

/// Installs `entries`, `keys`, `values`, `forEach` and `@@iterator` on a prototype.
pub fn iterable(
    scope: &mut v8::PinScope<'_, '_, ()>,
    proto: v8::Local<'_, v8::ObjectTemplate>,
    entries: impl v8::MapFnTo<v8::FunctionCallback> + Copy,
    keys: impl v8::MapFnTo<v8::FunctionCallback>,
    values: impl v8::MapFnTo<v8::FunctionCallback>,
    for_each: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    method(scope, proto.into(), "entries", entries, 0);
    method(scope, proto.into(), "keys", keys, 0);
    method(scope, proto.into(), "values", values, 0);
    method(scope, proto.into(), "forEach", for_each, 1);
    let f = v8::FunctionTemplate::new(scope, entries);
    let sym = v8::Symbol::get_iterator(scope);
    proto.set(sym.into(), f.into());
}

/// Installs a set-like's `size`, `has`, `entries`, `keys` and `values` (the same function),
/// `forEach` and `@@iterator` (`values`) on a prototype.
pub fn setlike(
    scope: &mut v8::PinScope<'_, '_, ()>,
    proto: v8::Local<'_, v8::ObjectTemplate>,
    entries: impl v8::MapFnTo<v8::FunctionCallback>,
    values: impl v8::MapFnTo<v8::FunctionCallback> + Copy,
    for_each: impl v8::MapFnTo<v8::FunctionCallback>,
    size: impl v8::MapFnTo<v8::FunctionCallback>,
    has: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    method(scope, proto.into(), "entries", entries, 0);
    let f = v8::FunctionTemplate::new(scope, values);
    for name in ["keys", "values"] {
        let n = v8::String::new(scope, name).unwrap_or_else(|| v8::String::empty(scope));
        proto.set(n.into(), f.into());
    }
    let sym = v8::Symbol::get_iterator(scope);
    proto.set(sym.into(), f.into());
    method(scope, proto.into(), "forEach", for_each, 1);
    method(scope, proto.into(), "has", has, 1);
    accessor(scope, proto, "size", size, None);
}

/// Adds an accessor property.
pub fn accessor(
    scope: &mut v8::PinScope<'_, '_, ()>,
    target: v8::Local<'_, v8::ObjectTemplate>,
    name: &str,
    getter: impl v8::MapFnTo<v8::FunctionCallback>,
    setter: Option<v8::FunctionCallback>,
) {
    let g = v8::FunctionTemplate::new(scope, getter);
    let s = setter.map(|s| v8::FunctionTemplate::new_raw(scope, s));
    let n = v8::String::new(scope, name).unwrap_or_else(|| v8::String::empty(scope));
    target.set_accessor_property(n.into(), Some(g), s, v8::PropertyAttribute::NONE);
}

/// Adds a constant to the interface object and its prototype.
pub fn constant(
    scope: &mut v8::PinScope<'_, '_, ()>,
    f: v8::Local<'_, v8::FunctionTemplate>,
    proto: v8::Local<'_, v8::ObjectTemplate>,
    name: &str,
    value: f64,
) {
    let n = v8::String::new(scope, name).unwrap_or_else(|| v8::String::empty(scope));
    let v = v8::Number::new(scope, value);
    let attr = || v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE;
    f.set_with_attr(n.into(), v.into(), attr());
    proto.set_with_attr(n.into(), v.into(), attr());
}

/// Puts an interface object on the global.
pub fn expose(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
    t: &v8::Global<v8::FunctionTemplate>,
    name: &str,
) {
    let t = v8::Local::new(scope, t);
    if let (Some(f), Some(n)) = (t.get_function(scope), v8::String::new(scope, name)) {
        let _ =
            global.define_own_property(scope, n.into(), f.into(), v8::PropertyAttribute::DONT_ENUM);
    }
}

/// Puts a `[LegacyFactoryFunction]` (`Image`, `Option`) on the global: a constructor function
/// whose `prototype` is the interface's, as WebIDL specifies.
pub fn expose_factory(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
    iface: &str,
    name: &str,
    length: usize,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let (Some(iname), Some(n), Some(p)) = (
        v8::String::new(scope, iface),
        v8::String::new(scope, name),
        v8::String::new(scope, "prototype"),
    ) else {
        return;
    };
    let proto = global
        .get(scope, iname.into())
        .and_then(|c| c.to_object(scope))
        .and_then(|c| c.get(scope, p.into()));
    let Some(f) = v8::Function::builder(callback)
        .length(i32::try_from(length).unwrap_or(0))
        .build(scope)
    else {
        return;
    };
    f.set_name(n);
    if let Some(proto) = proto {
        let fixed = v8::PropertyAttribute::READ_ONLY
            | v8::PropertyAttribute::DONT_ENUM
            | v8::PropertyAttribute::DONT_DELETE;
        let _ = f.define_own_property(scope, p.into(), proto, fixed);
    }
    let _ = global.define_own_property(scope, n.into(), f.into(), v8::PropertyAttribute::DONT_ENUM);
}

/// Puts a namespace object (e.g. `console`) on the global.
pub fn expose_namespace(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
    t: &v8::Global<v8::FunctionTemplate>,
    name: &str,
) {
    let t = v8::Local::new(scope, t);
    let inst = t.instance_template(scope);
    if let (Some(o), Some(n)) = (inst.new_instance(scope), v8::String::new(scope, name)) {
        let _ =
            global.define_own_property(scope, n.into(), o.into(), v8::PropertyAttribute::DONT_ENUM);
    }
}

// ---- argument conversions -------------------------------------------------------------------

/// `DOMString` (ToString; symbols throw).
pub fn string(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<String> {
    if v.is_symbol() {
        return Err(Error::Type(
            "Cannot convert a Symbol value to a string".into(),
        ));
    }
    let scope = &mut *cx.scope;
    v8::tc_scope!(let tc, scope);
    match v.to_string(tc) {
        Some(s) => Ok(s.to_rust_string_lossy(tc)),
        None => Err(rethrow(tc)),
    }
}

/// A string with nothing lost, also where it is no Unicode.
pub fn text(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<Text> {
    let read = string(cx, v)?;
    // What is lost or could be taken for a half shows in the text that was read.
    if !read.contains(['\u{FFFD}', '\u{FDD0}']) {
        return Ok(Text(read));
    }
    let Some(s) = v.to_string(cx.scope) else {
        return Ok(Text(read));
    };
    let mut units = vec![0; s.length()];
    s.write_v2(cx.scope, 0, &mut units, v8::WriteFlags::empty());
    Ok(Text(crate::wide::encode(&units)))
}

pub(crate) fn rethrow(
    tc: &mut v8::PinnedRef<'_, v8::TryCatch<'_, '_, v8::HandleScope<'_>>>,
) -> Error {
    if tc.is_execution_terminating() {
        return Error::Terminated;
    }
    match tc.exception() {
        Some(e) => Error::Thrown(v8::Global::new(tc, e)),
        None => Error::Terminated,
    }
}

/// `[LegacyNullToEmptyString] DOMString`.
pub fn string_nte(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<String> {
    if v.is_null() {
        Ok(String::new())
    } else {
        string(cx, v)
    }
}

/// `boolean`.
pub fn boolean(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> bool {
    v.boolean_value(cx.scope)
}

fn number(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<f64> {
    if v.is_number() {
        return Ok(v.number_value(cx.scope).unwrap_or(f64::NAN));
    }
    let scope = &mut *cx.scope;
    v8::tc_scope!(let tc, scope);
    match v.to_number(tc) {
        Some(n) => Ok(n.value()),
        None => Err(rethrow(tc)),
    }
}

/// Integer types, converted with WebIDL's modulo rules.
pub trait IdlInt: Sized {
    /// From an already truncated finite number.
    fn wrap(x: f64) -> Self;
    /// The least and greatest value; 64-bit types stop at ±(2^53 − 1), as WebIDL's.
    fn range() -> (f64, f64);
}

macro_rules! idl_int {
    ($($t:ty),*) => {$(impl IdlInt for $t {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        fn wrap(x: f64) -> Self { (x as i128) as $t }
        #[allow(clippy::cast_precision_loss)]
        fn range() -> (f64, f64) {
            const SAFE: f64 = 9_007_199_254_740_991.0;
            ((<$t>::MIN as f64).max(-SAFE), (<$t>::MAX as f64).min(SAFE))
        }
    })*};
}
idl_int!(i8, u8, i16, u16, i32, u32, i64, u64);

/// `long`, `unsigned short`, … .
pub fn int<T: IdlInt>(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<T> {
    let n = number(cx, v)?;
    Ok(T::wrap(if n.is_finite() { n.trunc() } else { 0.0 }))
}

/// An `[EnforceRange]` integer: a value that is not finite, or outside the type's range once
/// truncated, throws a `TypeError` instead of wrapping around.
pub fn int_enforced<T: IdlInt>(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<T> {
    let n = number(cx, v)?;
    if !n.is_finite() {
        return Err(Error::Type("The provided value is non-finite.".into()));
    }
    let n = n.trunc();
    let (min, max) = T::range();
    if n < min || n > max {
        return Err(Error::Type(format!(
            "The provided value ({n}) is outside the range of its type ({min} to {max})."
        )));
    }
    Ok(T::wrap(n))
}

/// `double` (restricted: non-finite values throw) and `unrestricted double`.
pub fn float(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>, restricted: bool) -> R<f64> {
    let n = number(cx, v)?;
    if restricted && !n.is_finite() {
        return Err(Error::Type(
            "The provided double value is non-finite.".into(),
        ));
    }
    Ok(n)
}

/// `any`, `object`, callbacks.
pub fn value(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Value {
    v8::Global::new(cx.scope, v)
}

/// A nullable callback: `null`/`undefined` or a non-object become `None`.
pub fn opt_value(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Option<Value> {
    (v.is_function() || v.is_object()).then(|| v8::Global::new(cx.scope, v))
}

/// An interface-typed argument.
pub fn obj(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>, iface: Iface) -> R<Obj> {
    let o = unwrap_obj(cx, v, iface)
        .map_err(|_| Error::Type(format!("parameter is not of type '{}'.", iface.name())))?;
    if iface == Iface::Event {
        crate::dom::event_memory::hold(cx, v, o);
    }
    Ok(o)
}

/// Most items a sequence argument holds: past it the call throws instead of filling memory
/// (an iterator may never end).
const MAX_ITEMS: u32 = 1 << 22;

fn too_many() -> Error {
    Error::Range(format!("A sequence holds at most {MAX_ITEMS} items here."))
}

/// `sequence<T>`: any iterable, by its `@@iterator` (arrays are read directly).
pub fn seq<T>(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
    mut each: impl FnMut(&mut Cx<'_, '_, '_>, v8::Local<'_, v8::Value>) -> R<T>,
) -> R<Vec<T>> {
    let mut out = Vec::new();
    if let Ok(a) = v8::Local::<v8::Array>::try_from(v) {
        if a.length() > MAX_ITEMS {
            return Err(too_many());
        }
        let mut i = 0;
        // The length is read each time: a getter may change it.
        while i < a.length() {
            let item = {
                let scope = &mut *cx.scope;
                v8::tc_scope!(let tc, scope);
                match a.get_index(tc, i) {
                    Some(x) => v8::Global::new(tc, x),
                    None => return Err(rethrow(tc)),
                }
            };
            let item = cx.local(&item);
            out.push(each(cx, item)?);
            i += 1;
        }
        return Ok(out);
    }
    let Some(method) = iterator_method(cx, v)? else {
        return Err(Error::Type(
            "The provided value cannot be converted to a sequence.".into(),
        ));
    };
    let it = call_method(cx, method, v)?;
    let Ok(it) = v8::Local::<v8::Object>::try_from(it) else {
        return Err(Error::Type("The iterator is not an object.".into()));
    };
    let next = get(cx, it, "next")?;
    let Ok(next) = v8::Local::<v8::Function>::try_from(next) else {
        return Err(Error::Type("The iterator has no 'next' function.".into()));
    };
    for _ in 0..=MAX_ITEMS {
        let step = call_method(cx, next, it.into())?;
        let Ok(step) = v8::Local::<v8::Object>::try_from(step) else {
            return Err(Error::Type("The iterator result is not an object.".into()));
        };
        if get(cx, step, "done")?.boolean_value(cx.scope) {
            return Ok(out);
        }
        let item = get(cx, step, "value")?;
        out.push(each(cx, item)?);
    }
    Err(too_many())
}

/// An object's `@@iterator` method; `None` when it has none.
fn iterator_method<'s>(
    cx: &mut Cx<'_, 's, '_>,
    v: v8::Local<'_, v8::Value>,
) -> R<Option<v8::Local<'s, v8::Function>>> {
    let Ok(o) = v8::Local::<v8::Object>::try_from(v) else {
        return Ok(None);
    };
    let sym = v8::Symbol::get_iterator(cx.scope);
    let f = {
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        match o.get(tc, sym.into()) {
            Some(f) => v8::Global::new(tc, f),
            None => return Err(rethrow(tc)),
        }
    };
    let f = cx.local(&f);
    if f.is_null_or_undefined() {
        return Ok(None);
    }
    v8::Local::<v8::Function>::try_from(f)
        .map(Some)
        .map_err(|_| Error::Type("The object's @@iterator is not a function.".into()))
}

/// Calls `f` on `this` without arguments; what it throws is an error to pass on.
fn call_method<'s>(
    cx: &mut Cx<'_, 's, '_>,
    f: v8::Local<'_, v8::Function>,
    this: v8::Local<'_, v8::Value>,
) -> R<v8::Local<'s, v8::Value>> {
    let r = {
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        match f.call(tc, this, &[]) {
            Some(r) => v8::Global::new(tc, r),
            None => return Err(rethrow(tc)),
        }
    };
    Ok(cx.local(&r))
}

/// `(sequence<sequence<USVString>> or record<USVString, USVString>)`: the pairs of `Headers` and
/// `URLSearchParams`.
pub fn string_pairs(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
    what: &str,
) -> R<Vec<(String, String)>> {
    let Ok(obj) = v8::Local::<v8::Object>::try_from(v) else {
        return Err(Error::Type(format!(
            "The provided value is not a sequence or record of {what} pairs."
        )));
    };
    if v.is_array() || iterator_method(cx, v)?.is_some() {
        return seq(cx, v, |cx, p| seq(cx, p, string))?
            .into_iter()
            .map(|p| {
                <[String; 2]>::try_from(p)
                    .map(|[k, v]| (k, v))
                    .map_err(|_| Error::Type(format!("Each {what} pair must have two items.")))
            })
            .collect();
    }
    let keys = obj
        .get_own_property_names(cx.scope, v8::GetPropertyNamesArgs::default())
        .ok_or(Error::Terminated)?;
    let mut out = Vec::new();
    for i in 0..keys.length() {
        let k = keys.get_index(cx.scope, i).ok_or(Error::Terminated)?;
        let name = string(cx, k)?;
        let value = get(cx, obj, &name)?;
        out.push((name, string(cx, value)?));
    }
    Ok(out)
}

/// `(Node or DOMString)`.
pub fn node_or_string(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<NodeOrString> {
    match unwrap_obj(cx, v, Iface::Node) {
        Ok(o) => Ok(NodeOrString::Node(o)),
        Err(_) => Ok(NodeOrString::Str(string(cx, v)?)),
    }
}

/// An object argument (dictionaries).
pub fn object<'s>(
    cx: &mut Cx<'_, 's, '_>,
    v: v8::Local<'_, v8::Value>,
    what: &str,
) -> R<v8::Local<'s, v8::Object>> {
    let v = v8::Local::new(&*cx.scope, v);
    v8::Local::<v8::Object>::try_from(v)
        .map_err(|_| Error::Type(format!("The provided value is not of type '{what}'.")))
}

/// A property of an object (getters may throw).
pub fn get<'s>(
    cx: &mut Cx<'_, 's, '_>,
    o: v8::Local<'_, v8::Object>,
    key: &str,
) -> R<v8::Local<'s, v8::Value>> {
    let o = v8::Local::new(&*cx.scope, o);
    let k = cx.str(key);
    let scope = &mut *cx.scope;
    v8::tc_scope!(let tc, scope);
    match o.get(tc, k.into()) {
        Some(v) => Ok(v8::Local::new(tc, v)),
        None => Err(rethrow(tc)),
    }
}

// ---- generated attribute families ---------------------------------------------------------

/// Reads a `[Reflect]` attribute.
pub fn reflect_get(cx: &mut Cx<'_, '_, '_>, this: Obj, name: &str, kind: Reflect) -> R<Out> {
    let id = this.node()?;
    let value = cx
        .dom()
        .get(id)
        .and_then(|n| n.attr(name).map(str::to_string));
    Ok(match kind {
        Reflect::Str => Out::Str(value.unwrap_or_default()),
        Reflect::NullableStr => value.map_or(Out::Null, Out::Str),
        Reflect::Bool => Out::Bool(value.is_some()),
        Reflect::Url => Out::Str(match value {
            Some(v) => crate::dom::resolve_url(cx, &v).unwrap_or(v),
            None => String::new(),
        }),
        Reflect::Keyword {
            known,
            missing,
            invalid,
        } => match value {
            Some(v) => {
                let word = known.iter().find(|k| k.eq_ignore_ascii_case(&v));
                Out::Str((*word.unwrap_or(&invalid)).to_owned())
            }
            None => missing.map_or(Out::Null, |m| Out::Str(m.to_owned())),
        },
        Reflect::Long(d) => Out::Num(
            value
                .and_then(|v| pageon_dom::parse_integer(&v))
                .unwrap_or(d) as f64,
        ),
        Reflect::NonNegative => Out::Num(
            value
                .and_then(|v| pageon_dom::parse_integer(&v))
                .filter(|n| (0..=i64::from(i32::MAX)).contains(n))
                .unwrap_or(-1) as f64,
        ),
        Reflect::Unsigned(d) => Out::Num(
            value
                .and_then(|v| pageon_dom::parse_integer(&v))
                .filter(|n| *n >= 0 && *n <= i64::from(i32::MAX))
                .map_or(d as f64, |n| n as f64),
        ),
        Reflect::Double(d) => Out::Num(
            value
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(d),
        ),
    })
}

/// Writes a `[Reflect]` attribute.
pub fn reflect_set(
    cx: &mut Cx<'_, '_, '_>,
    this: Obj,
    name: &str,
    v: v8::Local<'_, v8::Value>,
    kind: Reflect,
) -> R<()> {
    let id = this.node()?;
    let value = match kind {
        Reflect::Bool => {
            let on = boolean(cx, v);
            let mut dom = cx.dom_mut();
            let r = if on {
                dom.set_attr(id, name, "")
            } else {
                dom.remove_attr(id, name)
            };
            return r.map_err(|e| Error::dom("NotFoundError", e.to_string()));
        }
        Reflect::NullableStr | Reflect::Keyword { missing: None, .. } if v.is_null() => {
            return cx
                .dom_mut()
                .remove_attr(id, name)
                .map_err(|e| Error::dom("NotFoundError", e.to_string()));
        }
        Reflect::Long(_) => int::<i32>(cx, v)?.to_string(),
        Reflect::NonNegative => {
            let n = int::<i32>(cx, v)?;
            if n < 0 {
                return Err(Error::dom(
                    "IndexSizeError",
                    format!("The value provided ({n}) is not non-negative."),
                ));
            }
            n.to_string()
        }
        Reflect::Unsigned(_) => {
            let n = int::<u32>(cx, v)?;
            if n > i32::MAX as u32 {
                "0".to_string()
            } else {
                n.to_string()
            }
        }
        Reflect::Double(_) => {
            let n = float(cx, v, true)?;
            crate::dom::number_to_string(n)
        }
        _ => string(cx, v)?,
    };
    cx.dom_mut()
        .set_attr(id, name, &value)
        .map_err(|e| Error::dom("NotFoundError", e.to_string()))
}

fn target(this: Obj) -> R<Target> {
    Ok(match this {
        Obj::Window => Target::Window,
        Obj::Node(n) => Target::Node(n),
        Obj::Slab(i) => Target::Object(i),
        Obj::Frame(..) | Obj::Foreign(..) | Obj::Away(..) => {
            return Err(Error::dom("NotSupportedError", crate::cv::FOREIGN));
        }
    })
}

/// Reads an event handler IDL attribute (`onclick`).
pub fn handler_get(cx: &mut Cx<'_, '_, '_>, this: Obj, event: &str) -> R<Option<Value>> {
    let t = crate::dom::event_target::handler_target(cx, target(this)?, event);
    Ok(crate::dom::event_target::handler_of(cx, t, event).and_then(|h| h.callback))
}

/// Writes an event handler IDL attribute.
pub fn handler_set(cx: &mut Cx<'_, '_, '_>, this: Obj, event: &str, v: Option<Value>) -> R<()> {
    let t = crate::dom::event_target::handler_target(cx, target(this)?, event);
    let w = cx.world;
    let attr = crate::dom::event_target::handler_attr(cx, t, event).map(|(_, text)| text);
    if v.is_some() {
        crate::dom::broadcast::listens(cx, t, event);
    }
    let mut st = cx.st();
    match v {
        Some(f) => {
            crate::dom::animations::listens(&mut st, event);
            // Its place among the listeners is where it is first set.
            let list = st.listeners.entry(t).or_default();
            if !list.iter().any(|l| l.handler == Some(w) && l.ty == event) {
                list.push(crate::realm::Listener {
                    ty: event.to_string(),
                    cb: f.clone(),
                    capture: false,
                    once: false,
                    passive: false,
                    removed: std::rc::Rc::new(std::cell::Cell::new(false)),
                    handler: Some(w),
                });
            }
            st.handlers.insert(
                (w, t, event.to_string()),
                crate::realm::Handler {
                    callback: Some(f),
                    attr,
                    inline_node: None,
                },
            );
        }
        None => {
            let key = (w, t, event.to_string());
            // `null` beside a content attribute hides it.
            if attr.is_some() {
                st.handlers.insert(
                    key,
                    crate::realm::Handler {
                        callback: None,
                        attr,
                        inline_node: None,
                    },
                );
            } else {
                st.handlers.remove(&key);
            }
            if let Some(list) = st.listeners.get_mut(&t) {
                list.retain(|l| {
                    let place = l.handler == Some(w) && l.ty == event;
                    if place {
                        l.removed.set(true);
                    }
                    !place
                });
            }
        }
    }
    Ok(())
}

/// Assigning to a `[Replaceable]` attribute (`screenX = 5`): a plain property takes its place.
pub fn replace(cx: &mut Cx<'_, '_, '_>, args: &v8::FunctionCallbackArguments, name: &str) {
    let key = cx.str(name);
    let _ = args
        .this()
        .create_data_property(cx.scope, key.into(), args.get(0));
}

/// `[PutForwards]`: `el.classList = "a b"` sets `el.classList.value`.
pub fn put_forwards(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments,
    attr: &str,
    forward: &str,
) -> R<()> {
    let this = args.this();
    let target = get(cx, this, attr)?;
    let Ok(o) = v8::Local::<v8::Object>::try_from(target) else {
        return Ok(());
    };
    let key = cx.str(forward);
    let v = args.get(0);
    let scope = &mut *cx.scope;
    v8::tc_scope!(let tc, scope);
    if o.set(tc, key.into(), v).is_none() {
        return Err(rethrow(tc));
    }
    Ok(())
}

/// `null` as a kept value.
pub fn null(cx: &mut Cx<'_, '_, '_>) -> Value {
    let n = v8::null(cx.scope);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(n))
}

/// `{}` as a kept value.
#[allow(dead_code)] // emitted by the generator for IDL defaults
pub fn empty_object(cx: &mut Cx<'_, '_, '_>) -> Value {
    let o = v8::Object::new(cx.scope);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(o))
}

/// `[]` as a kept value.
#[allow(dead_code)] // emitted by the generator for IDL defaults
pub fn empty_array(cx: &mut Cx<'_, '_, '_>) -> Value {
    let a = v8::Array::new(cx.scope, 0);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(a))
}

/// A boolean as a kept value.
#[allow(dead_code)] // emitted by the generator for IDL defaults
pub fn boolean_value(cx: &mut Cx<'_, '_, '_>, b: bool) -> Value {
    let v = v8::Boolean::new(cx.scope, b);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(v))
}

/// A string as a kept value.
#[allow(dead_code)] // emitted by the generator for IDL defaults
pub fn number_value(cx: &mut Cx<'_, '_, '_>, n: f64) -> Value {
    let v = v8::Number::new(cx.scope, n);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(v))
}

/// `undefined`, kept.
pub fn undefined(cx: &mut Cx<'_, '_, '_>) -> Value {
    let v = v8::undefined(cx.scope);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(v))
}

/// A string, kept.
pub fn string_value(cx: &mut Cx<'_, '_, '_>, s: &str) -> Value {
    let v = cx.str(s);
    v8::Global::new(cx.scope, v8::Local::<v8::Value>::from(v))
}

impl<D: Default> Default for OrBool<D> {
    fn default() -> Self {
        OrBool::Dict(D::default())
    }
}
