//! Interceptors the IDL describes in prose: indexed access on lists and collections, CSS
//! properties on `style` objects (`el.style.display`), and `dataset` (`el.dataset.fooBar`).

use crate::cv::{self, Cx, Obj, Out};
use crate::generated::Iface;
use crate::realm::{Coll, Slot};

/// Adds the interceptors of an interface to its template.
/// The callbacks [`template`] installs, for the startup snapshot's external references
/// (kept beside `template`: a callback added there without an entry here fails the snapshot
/// test).
pub(crate) fn external_refs(out: &mut Vec<v8::ExternalReference>) {
    use v8::{ExternalReference as R, MapFnTo};
    out.extend([
        R {
            indexed_getter: indexed_get.map_fn_to(),
        },
        v8::ExternalReference {
            indexed_setter: options_put.map_fn_to(),
        },
        R {
            indexed_getter: form_indexed.map_fn_to(),
        },
        R {
            indexed_getter: crate::frames::window::indexed.map_fn_to(),
        },
        R {
            named_getter: collection_named.map_fn_to(),
        },
        R {
            named_getter: attr_get.map_fn_to(),
        },
        R {
            named_getter: window_named.map_fn_to(),
        },
        R {
            named_getter: document_named.map_fn_to(),
        },
        R {
            named_getter: style_get.map_fn_to(),
        },
        R {
            named_setter: style_set.map_fn_to(),
        },
        R {
            named_query: style_query.map_fn_to(),
        },
        R {
            named_getter: storage_get.map_fn_to(),
        },
        R {
            named_setter: storage_set.map_fn_to(),
        },
        R {
            named_query: storage_query.map_fn_to(),
        },
        R {
            named_deleter: storage_delete.map_fn_to(),
        },
        R {
            enumerator: storage_keys.map_fn_to(),
        },
        R {
            indexed_getter: storage_get_at.map_fn_to(),
        },
        R {
            indexed_setter: storage_set_at.map_fn_to(),
        },
        R {
            indexed_query: storage_query_at.map_fn_to(),
        },
        R {
            indexed_deleter: storage_delete_at.map_fn_to(),
        },
        R {
            enumerator: storage_indices.map_fn_to(),
        },
        R {
            enumerator: indexed_keys.map_fn_to(),
        },
        R {
            named_getter: data_get.map_fn_to(),
        },
        R {
            named_setter: data_set.map_fn_to(),
        },
        R {
            named_query: data_query.map_fn_to(),
        },
        R {
            named_deleter: data_delete.map_fn_to(),
        },
        R {
            enumerator: data_keys.map_fn_to(),
        },
        R {
            function: notification_permission.map_fn_to(),
        },
        R {
            function: crate::dom::workers::worker_post_message.map_fn_to(),
        },
        R {
            function: crate::dom::workers::global_post_message.map_fn_to(),
        },
        R {
            function: crate::dom::message_port::post_message_any.map_fn_to(),
        },
        R {
            function: crate::dom::document_write::open_any.map_fn_to(),
        },
        R {
            function: crate::dom::document_write::write_any.map_fn_to(),
        },
        R {
            function: crate::dom::document_write::writeln_any.map_fn_to(),
        },
        R {
            function: crate::dom::document_write::close_any.map_fn_to(),
        },
        R {
            function: crate::dom::popover::toggle_popover_any.map_fn_to(),
        },
        R {
            function: crate::dom::editing::set_range_text_any.map_fn_to(),
        },
        R {
            function: crate::dom::timing::measure_any.map_fn_to(),
        },
        R {
            function: crate::dom::data_transfer_item_list::add_any.map_fn_to(),
        },
        R {
            function: crate::frames::window_post_any.map_fn_to(),
        },
        R {
            function: crate::dom::html::select_options::add_any.map_fn_to(),
        },
        R {
            function: crate::dom::html::select_options::remove_any.map_fn_to(),
        },
        R {
            function: cv::illegal_constructor.map_fn_to(),
        },
    ]);
}

pub fn template(
    scope: &mut v8::PinScope<'_, '_, ()>,
    iface: Iface,
    f: v8::Local<'_, v8::FunctionTemplate>,
) {
    let inst = f.instance_template(scope);
    // Web IDL: a value iterator (`iterable<Node>`) takes `entries`, `keys`, `values`, `forEach`
    // and `@@iterator` from %Array.prototype%; any interface with an indexed getter and a
    // `length` gets `@@iterator` = %Array.prototype.values%.
    let proto = f.prototype_template(scope);
    let iterator = v8::Symbol::get_iterator(scope);
    match iface {
        Iface::NodeList | Iface::DOMTokenList => {
            for (name, intrinsic) in [
                ("entries", v8::Intrinsic::ArrayProtoEntries),
                ("keys", v8::Intrinsic::ArrayProtoKeys),
                ("values", v8::Intrinsic::ArrayProtoValues),
                ("forEach", v8::Intrinsic::ArrayProtoForEach),
            ] {
                let key = v8::String::new(scope, name).unwrap_or_else(|| v8::String::empty(scope));
                proto.set_intrinsic_data_property(
                    key.into(),
                    intrinsic,
                    v8::PropertyAttribute::DONT_ENUM,
                );
            }
            proto.set_intrinsic_data_property(
                iterator.into(),
                v8::Intrinsic::ArrayProtoValues,
                v8::PropertyAttribute::DONT_ENUM,
            );
        }
        Iface::HTMLCollection
        | Iface::HTMLFormControlsCollection
        | Iface::HTMLOptionsCollection
        | Iface::DOMRectList
        | Iface::CSSStyleDeclaration
        | Iface::FileList
        | Iface::DataTransferItemList
        | Iface::NamedNodeMap
        | Iface::PluginArray
        | Iface::MimeTypeArray
        | Iface::Plugin
        | Iface::CSSRuleList
        | Iface::StyleSheetList => {
            proto.set_intrinsic_data_property(
                iterator.into(),
                v8::Intrinsic::ArrayProtoValues,
                v8::PropertyAttribute::DONT_ENUM,
            );
        }
        _ => {}
    }
    match iface {
        Iface::NodeList
        | Iface::HTMLCollection
        | Iface::HTMLFormControlsCollection
        | Iface::HTMLOptionsCollection
        | Iface::DOMTokenList
        | Iface::DOMRectList
        | Iface::FileList
        | Iface::CSSStyleDeclaration
        | Iface::PluginArray
        | Iface::MimeTypeArray
        | Iface::Plugin
        | Iface::CSSRuleList
        | Iface::StyleSheetList
        | Iface::RadioNodeList => {
            let mut handler = v8::IndexedPropertyHandlerConfiguration::new()
                .getter(indexed_get)
                .enumerator(indexed_keys);
            if iface == Iface::HTMLOptionsCollection {
                select_methods(scope, proto);
                handler = handler.setter(options_put);
            }
            inst.set_indexed_property_handler(handler);
            if matches!(
                iface,
                Iface::HTMLCollection | Iface::HTMLFormControlsCollection
            ) {
                // `collection.name`, `form.elements.email`: only where no real property has
                // that name.
                inst.set_named_property_handler(
                    v8::NamedPropertyHandlerConfiguration::new()
                        .getter(collection_named)
                        .flags(
                            v8::PropertyHandlerFlags::NON_MASKING
                                | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
                        ),
                );
            }
        }
        Iface::Notification => {
            // `Notification.permission`, a static attribute.
            let g = v8::FunctionTemplate::new(scope, notification_permission);
            let n =
                v8::String::new(scope, "permission").unwrap_or_else(|| v8::String::empty(scope));
            f.set_accessor_property(n.into(), Some(g), None, v8::PropertyAttribute::NONE);
        }
        Iface::Worker => {
            // `postMessage(message, transfer)` and `postMessage(message, options)`.
            cv::method(
                scope,
                proto.into(),
                "postMessage",
                crate::dom::workers::worker_post_message,
                1,
            );
        }
        Iface::DedicatedWorkerGlobalScope => {
            cv::method(
                scope,
                inst.into(),
                "postMessage",
                crate::dom::workers::global_post_message,
                1,
            );
        }
        Iface::MessagePort => {
            // `postMessage(message, transfer)` and `postMessage(message, options)`.
            cv::method(
                scope,
                proto.into(),
                "postMessage",
                crate::dom::message_port::post_message_any,
                1,
            );
        }
        Iface::Document => {
            // `open` has two forms, `write` and `writeln` take any number of texts.
            use crate::dom::document_write as w;
            cv::method(scope, proto.into(), "open", w::open_any, 0);
            cv::method(scope, proto.into(), "write", w::write_any, 0);
            cv::method(scope, proto.into(), "writeln", w::writeln_any, 0);
            cv::method(scope, proto.into(), "close", w::close_any, 0);
        }
        Iface::HTMLDocument => {
            // `document.login` for `<form name=login>`. Real properties win: in Chrome a name
            // hides them, but asking for each access costs more than such pages are worth.
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(document_named)
                    .flags(
                        v8::PropertyHandlerFlags::NON_MASKING
                            | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
                    ),
            );
        }
        Iface::HTMLElement => {
            // `togglePopover(force)` or `togglePopover({force, source})`: one method reads both.
            cv::method(
                scope,
                proto.into(),
                "togglePopover",
                crate::dom::popover::toggle_popover_any,
                0,
            );
        }
        Iface::HTMLInputElement | Iface::HTMLTextAreaElement => {
            cv::method(
                scope,
                proto.into(),
                "setRangeText",
                crate::dom::editing::set_range_text_any,
                1,
            );
        }
        Iface::Performance => {
            // `measure` takes a mark name or an options object: one method reads both.
            cv::method(
                scope,
                proto.into(),
                "measure",
                crate::dom::timing::measure_any,
                1,
            );
        }
        Iface::HTMLSelectElement => {
            select_methods(scope, proto);
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(indexed_get)
                    .enumerator(indexed_keys)
                    .setter(options_put),
            );
        }
        Iface::DataTransferItemList => {
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(indexed_get)
                    .enumerator(indexed_keys),
            );
            // `add` has overloads of different lengths: one method takes both.
            cv::method(
                scope,
                proto.into(),
                "add",
                crate::dom::data_transfer_item_list::add_any,
                1,
            );
        }
        Iface::CSSStyleProperties => {
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(indexed_get)
                    .enumerator(indexed_keys),
            );
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(style_get)
                    .setter(style_set)
                    .query(style_query),
            );
        }
        Iface::NamedNodeMap => {
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(indexed_get)
                    .enumerator(indexed_keys),
            );
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new().getter(attr_get),
            );
        }
        Iface::HTMLFormElement => {
            // `form.email` and `form[i]`. Forms are `[LegacyOverrideBuiltIns]`: a control named
            // `submit` or `action` hides the member of that name, as in every browser.
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(collection_named)
                    .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
            );
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new().getter(form_indexed),
            );
        }
        Iface::Window => {
            // `postMessage(message, targetOrigin, transfer)` and `postMessage(message, options)`.
            cv::method(
                scope,
                inst.into(),
                "postMessage",
                crate::frames::window_post_any,
                1,
            );
            // `window[i]`: the child frames' windows.
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(crate::frames::window::indexed),
            );
            // Named access on the window (`window.out` for `<div id=out>`), only when no real
            // property of that name exists.
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(window_named)
                    .flags(
                        v8::PropertyHandlerFlags::NON_MASKING
                            | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
                    ),
            );
        }
        Iface::Storage => {
            // `localStorage.key`: items as properties, never shadowing the methods.
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(storage_get)
                    .setter(storage_set)
                    .query(storage_query)
                    .deleter(storage_delete)
                    .enumerator(storage_keys)
                    .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
            );
            inst.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(storage_get_at)
                    .setter(storage_set_at)
                    .query(storage_query_at)
                    .deleter(storage_delete_at)
                    .enumerator(storage_indices),
            );
        }
        Iface::DOMStringMap => {
            inst.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(data_get)
                    .setter(data_set)
                    .query(data_query)
                    .deleter(data_delete)
                    .enumerator(data_keys),
            );
        }
        _ => {}
    }
}

fn with_cx<T>(
    scope: &mut v8::PinScope<'_, '_>,
    this: v8::Local<'_, v8::Object>,
    iface: Iface,
    f: impl FnOnce(&mut Cx<'_, '_, '_>, Obj) -> Option<T>,
) -> Option<T> {
    in_context_of(scope, this, |cx| {
        let obj = cv::unwrap(cx, this.into(), iface).ok()?;
        f(cx, obj)
    })
}

/// Runs `f` in the context of the document `holder` belongs to. V8 calls an interceptor in its caller's: a
/// page that reads `list[0]` in a frame of its origin is in its own there.
pub(crate) fn in_context_of<T>(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>) -> Option<T>,
) -> Option<T> {
    let Some(context) = cv::home(scope, holder) else {
        let (realm, world) = crate::realm::current(scope)?;
        return f(&mut Cx {
            scope,
            realm,
            world,
        });
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let (realm, world) = crate::realm::current(scope)?;
    f(&mut Cx {
        scope,
        realm,
        world,
    })
}

/// Ends a write through an interceptor as every other call ends: what it changed is told, and
/// what went wrong is thrown.
fn finish(cx: &mut Cx<'_, '_, '_>, done: cv::R<()>) {
    if let Err(e) = done.and_then(|()| super::observers::settle(cx)) {
        cv::throw(cx, e);
    }
}

fn notification_permission(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        Ok(Out::Str(
            crate::dom::notification::permission(cx).to_string(),
        ))
    });
}

/// `add(element, before)` and `remove(index)` of a select and its options (on a select,
/// `remove()` is also `ChildNode.remove`).
fn select_methods(scope: &mut v8::PinScope<'_, '_, ()>, proto: v8::Local<v8::ObjectTemplate>) {
    cv::method(
        scope,
        proto.into(),
        "add",
        crate::dom::html::select_options::add_any,
        1,
    );
    cv::method(
        scope,
        proto.into(),
        "remove",
        crate::dom::html::select_options::remove_any,
        0,
    );
}

/// `select[i] = option` and `select.options[i] = option` (`null` removes it).
fn options_put<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let r = with_cx_any(scope, args.holder(), |cx, obj, _| {
        let sel = super::html::select_options::of(cx, obj).ok()?;
        let option = if value.is_null_or_undefined() {
            None
        } else {
            let n = cv::unwrap_any(cx, value).and_then(|(o, _)| o.node().ok());
            let is_option = n.is_some_and(|n| cx.dom().get(n).is_some_and(|x| x.is_html("option")));
            if !is_option {
                cv::throw(
                    cx,
                    cv::Error::Type(
                        "Failed to set an indexed property: parameter 2 is not of type 'HTMLOptionElement'.".into(),
                    ),
                );
                return Some(());
            }
            n
        };
        let put = super::html::select_options::put(cx, sel, index, option);
        finish(cx, put);
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn indexed_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let r = with_cx_any(scope, args.holder(), |cx, obj, iface| {
        let i = index as usize;
        match iface {
            Iface::DOMTokenList => crate::dom::dom_token_list::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Str),
            Iface::DOMRectList => crate::dom::dom_rect_list::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::CSSRuleList => crate::dom::css_rule_list::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::StyleSheetList => crate::dom::style_sheet_list::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::FileList => crate::dom::file_list::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::DataTransferItemList => {
                crate::dom::data_transfer_item_list::item(cx, obj, index)
                    .ok()
                    .flatten()
                    .map(Out::Obj)
            }
            Iface::PluginArray => crate::dom::plugin_array::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::MimeTypeArray => crate::dom::mime_type_array::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::Plugin => crate::dom::plugin::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::NamedNodeMap => crate::dom::named_node_map::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            Iface::CSSStyleDeclaration | Iface::CSSStyleProperties => {
                crate::dom::css_style_declaration::item(cx, obj, index)
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(Out::Str)
            }
            Iface::HTMLSelectElement => crate::dom::html_select_element::item(cx, obj, index)
                .ok()
                .flatten()
                .map(Out::Obj),
            _ => super::collections::items(cx, obj)
                .ok()
                .and_then(|v| v.get(i).copied())
                .map(|n| Out::Obj(Obj::Node(n))),
        }
        .map(|o| cx.js_value(o))
        .map(|v| {
            rv.set(v8::Local::new(&*cx.scope, v));
        })
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

/// The indexes of a collection: `Object.keys(list)` and `for (i in list)` go over them.
fn indexed_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    use crate::dom;
    let _ = with_cx_any(scope, args.holder(), |cx, obj, iface| {
        let len = match iface {
            Iface::DOMTokenList => dom::dom_token_list::get_length(cx, obj),
            Iface::DOMRectList => dom::dom_rect_list::get_length(cx, obj),
            Iface::CSSRuleList => dom::css_rule_list::get_length(cx, obj),
            Iface::StyleSheetList => dom::style_sheet_list::get_length(cx, obj),
            Iface::FileList => dom::file_list::get_length(cx, obj),
            Iface::DataTransferItemList => dom::data_transfer_item_list::get_length(cx, obj),
            Iface::PluginArray => dom::plugin_array::get_length(cx, obj),
            Iface::MimeTypeArray => dom::mime_type_array::get_length(cx, obj),
            Iface::Plugin => dom::plugin::get_length(cx, obj),
            Iface::NamedNodeMap => dom::named_node_map::get_length(cx, obj),
            Iface::CSSStyleDeclaration | Iface::CSSStyleProperties => {
                dom::css_style_declaration::get_length(cx, obj)
            }
            Iface::HTMLSelectElement => dom::html_select_element::get_length(cx, obj),
            _ => super::collections::items(cx, obj)
                .map(|v| u32::try_from(v.len()).unwrap_or(u32::MAX)),
        }
        .ok()?;
        let indexes: Vec<v8::Local<v8::Value>> = (0..len)
            .map(|i| v8::Integer::new_from_unsigned(cx.scope, i).into())
            .collect();
        let arr = v8::Array::new_with_elements(cx.scope, &indexes);
        rv.set(v8::Local::new(&*cx.scope, arr));
        Some(())
    });
}

fn with_cx_any<T>(
    scope: &mut v8::PinScope<'_, '_>,
    this: v8::Local<'_, v8::Object>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>, Obj, Iface) -> Option<T>,
) -> Option<T> {
    in_context_of(scope, this, |cx| {
        let (obj, iface) = cv::unwrap_any(cx, this.into())?;
        f(cx, obj, iface)
    })
}

fn key_string(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>) -> Option<String> {
    if key.is_symbol() {
        return None;
    }
    Some(key.to_rust_string_lossy(scope))
}

/// The property `style[name]` stands for: `backgroundImage` or `background-image`. Custom
/// properties have methods only (`style['--x']` is a plain property of the object).
fn css_property(name: &str) -> Option<String> {
    if name.starts_with("--") {
        return None;
    }
    super::collections::css_name(name)
}

fn style_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key) else {
        return v8::Intercepted::kNo;
    };
    let css = css_property(&name);
    // One pageon does not lay out: only a computed style has it.
    let Some((css, computed)) = css
        .map(|n| (n, false))
        .or_else(|| super::collections::initial(&name).map(|p| (p.0.to_owned(), true)))
    else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(
        scope,
        args.holder(),
        Iface::CSSStyleDeclaration,
        |cx, obj| {
            let d = super::collections::decl(cx, obj).ok()?;
            if computed && !matches!(d, super::collections::Decl::Computed(..)) {
                return None;
            }
            let v = super::collections::property(cx, d, &css);
            let s = cx.str(&v);
            rv.set(v8::Local::new(&*cx.scope, s).into());
            Some(())
        },
    );
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn style_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key) else {
        return v8::Intercepted::kNo;
    };
    let Some(css) = css_property(&name) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(
        scope,
        args.holder(),
        Iface::CSSStyleDeclaration,
        |cx, obj| {
            let v = if value.is_null() {
                String::new()
            } else {
                cv::string(cx, value).ok()?
            };
            let d = super::collections::decl(cx, obj).ok()?;
            let set = super::collections::set_property_value(cx, d, &css, &v, false);
            finish(cx, set);
            Some(())
        },
    );
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn style_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key) else {
        return v8::Intercepted::kNo;
    };
    let computed = |cx: &mut Cx<'_, '_, '_>, obj| {
        let d = super::collections::decl(cx, obj).ok()?;
        matches!(d, super::collections::Decl::Computed(..)).then_some(())
    };
    if css_property(&name).is_some()
        || super::collections::initial(&name).is_some()
            && with_cx(scope, args.holder(), Iface::CSSStyleDeclaration, computed).is_some()
    {
        rv.set_int32(0);
        return v8::Intercepted::kYes;
    }
    v8::Intercepted::kNo
}

/// `fooBar` → `data-foo-bar` (`None` if the name is not a valid dataset key).
fn data_attr(name: &str) -> Option<String> {
    if name
        .chars()
        .zip(name.chars().skip(1))
        .any(|(a, b)| a == '-' && b.is_ascii_lowercase())
    {
        return None;
    }
    let mut s = String::from("data-");
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            s.push('-');
            s.push(c.to_ascii_lowercase());
        } else {
            s.push(c);
        }
    }
    Some(s)
}

fn data_key(attr: &str) -> Option<String> {
    let rest = attr.strip_prefix("data-")?;
    let mut out = String::new();
    let mut upper = false;
    for c in rest.chars() {
        if c == '-' {
            upper = true;
        } else if upper && c.is_ascii_lowercase() {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            if upper {
                out.push('-');
            }
            out.push(c);
            upper = false;
        }
    }
    Some(out)
}

fn dataset_node(cx: &Cx<'_, '_, '_>, obj: Obj) -> Option<pageon_dom::NodeId> {
    match cx.realm.st.borrow().slot(obj.slab().ok()?) {
        Some(Slot::DataSet(n)) => Some(*n),
        _ => None,
    }
}

fn data_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(attr) = key_string(scope, key).and_then(|k| data_attr(&k)) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(scope, args.holder(), Iface::DOMStringMap, |cx, obj| {
        let n = dataset_node(cx, obj)?;
        let v = cx
            .dom()
            .get(n)
            .and_then(|x| x.attr(&attr).map(str::to_string))?;
        let s = cx.str(&v);
        rv.set(v8::Local::new(&*cx.scope, s).into());
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn data_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(scope, args.holder(), Iface::DOMStringMap, |cx, obj| {
        let n = dataset_node(cx, obj)?;
        let set = cv::string(cx, value).and_then(|v| {
            let attr = data_attr(&name).ok_or_else(|| {
                let why = format!("Failed to set a named property '{name}' on 'DOMStringMap': '{name}' is not a valid property name.");
                cv::Error::dom("SyntaxError", why)
            })?;
            super::elements::valid_name(&attr)?;
            cx.dom_mut().set_attr(n, &attr, &v).map_err(|_| super::gone())
        });
        finish(cx, set);
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn data_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(attr) = key_string(scope, key).and_then(|k| data_attr(&k)) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(scope, args.holder(), Iface::DOMStringMap, |cx, obj| {
        let n = dataset_node(cx, obj)?;
        cx.dom().get(n).and_then(|x| x.attr(&attr)).map(|_| ())
    });
    if r.is_some() {
        rv.set_int32(0);
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn data_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let Some(attr) = key_string(scope, key).and_then(|k| data_attr(&k)) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(scope, args.holder(), Iface::DOMStringMap, |cx, obj| {
        let n = dataset_node(cx, obj)?;
        let removed = cx
            .dom_mut()
            .remove_attr(n, &attr)
            .map_err(|_| super::gone());
        finish(cx, removed);
        Some(())
    });
    if r.is_some() {
        rv.set_bool(true);
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn data_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let _ = with_cx(scope, args.holder(), Iface::DOMStringMap, |cx, obj| {
        let n = dataset_node(cx, obj)?;
        let keys: Vec<String> = cx
            .dom()
            .get(n)
            .map(|x| {
                x.attrs()
                    .iter()
                    .filter_map(|a| data_key(&a.qualified_name()))
                    .collect()
            })
            .unwrap_or_default();
        let values: Vec<v8::Local<v8::Value>> = keys.iter().map(|k| cx.str(k).into()).collect();
        let arr = v8::Array::new_with_elements(cx.scope, &values);
        rv.set(v8::Local::new(&*cx.scope, arr));
        Some(())
    });
}

fn attr_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx(scope, args.holder(), Iface::NamedNodeMap, |cx, obj| {
        let attr = crate::dom::named_node_map::get_named_item(cx, obj, name)
            .ok()
            .flatten()?;
        let w = cx.wrap(attr);
        rv.set(v8::Local::new(&*cx.scope, w).into());
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

/// Named access on collections and forms: `form.email`, `form.elements.size` (a
/// `RadioNodeList` for a radio group), `document.forms.login`.
fn collection_named<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key).filter(|n| !n.is_empty()) else {
        return v8::Intercepted::kNo;
    };
    let r = with_cx_any(scope, args.holder(), |cx, obj, iface| {
        let found = match iface {
            Iface::HTMLFormElement => {
                crate::dom::html_form_element::named(cx, obj.node().ok()?, &name)
            }
            Iface::HTMLFormControlsCollection => match super::collections::slot(cx, obj).ok()? {
                Slot::Collection(Coll::FormElements(form)) => {
                    crate::dom::html_form_element::named(cx, form, &name)
                }
                _ => None,
            },
            _ => crate::dom::html_collection::named_item(cx, obj, name.clone()).ok()?,
        }?;
        let v = cx.js_value(Out::Obj(found));
        rv.set(v8::Local::new(&*cx.scope, v));
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

/// `form[i]`: the form's i-th listed control.
fn form_indexed<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let r = with_cx_any(scope, args.holder(), |cx, obj, _| {
        let form = obj.node().ok()?;
        let n = *super::collections::collected(cx, Coll::FormElements(form)).get(index as usize)?;
        let v = cx.js_value(Out::Obj(Obj::Node(n)));
        rv.set(v8::Local::new(&*cx.scope, v));
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

/// `window[name]`: the first element with that `id`, or a named `a`/`embed`/`form`/`iframe`/
/// `img`/`object` element.
fn window_named<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key).filter(|n| !n.is_empty()) else {
        return v8::Intercepted::kNo;
    };
    let r = in_context_of(scope, args.holder(), |cx| {
        // A child frame's name comes before elements, and gives its window.
        if crate::frames::window::named(cx, &name, &mut rv) {
            return Some(());
        }
        let found = {
            let dom = cx.realm.dom.borrow();
            let named = |n: &pageon_dom::Node| {
                ["a", "embed", "form", "iframe", "img", "object"]
                    .iter()
                    .any(|t| n.is_html(t))
            };
            dom.find_by_id(dom.root(), &name)
                .or_else(|| dom.find_by_name(dom.root(), &name, named))
        }?;
        let w = cx.wrap(Obj::Node(found));
        rv.set(v8::Local::new(&*cx.scope, w).into());
        Some(())
    });
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

/// `document[name]`: the element with that name (a frame gives its window), or all of them.
fn document_named<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_string(scope, key).filter(|n| !n.is_empty()) else {
        return v8::Intercepted::kNo;
    };
    intercepted(with_cx_any(scope, args.holder(), |cx, obj, _| {
        // Not a document a script made: its nodes are not below this one's root.
        let hits: Vec<pageon_dom::NodeId> = {
            let dom = cx.dom();
            if obj.node().ok()? != dom.root() {
                return None;
            }
            let ok = |n: &pageon_dom::Node| super::names(n, &name);
            dom.find_by_name(dom.root(), &name, ok)
                .or_else(|| dom.find_by_id(dom.root(), &name))?;
            let mut hits = super::collect(&dom, &Coll::Named(name.clone()));
            hits.truncate(2);
            hits
        };
        let found = match hits[..] {
            [] => return None,
            [one] if cx.dom().get(one).is_some_and(|n| n.is_html("iframe")) => {
                crate::dom::htmli_frame_element::get_content_window(cx, Obj::Node(one)).ok()??
            }
            [one] => Obj::Node(one),
            _ => cx.alloc(
                Iface::HTMLCollection,
                Slot::Collection(Coll::Named(name.clone())),
            ),
        };
        let v = cx.js_value(Out::Obj(found));
        rv.set(v8::Local::new(&*cx.scope, v));
        Some(())
    }))
}

/// A key of a `Storage`, as the store holds it.
fn storage_key(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>) -> Option<String> {
    if key.is_symbol() {
        return None;
    }
    let (realm, world) = crate::realm::current(scope)?;
    let mut cx = Cx {
        scope,
        realm,
        world,
    };
    cv::text(&mut cx, key.into()).ok().map(|t| t.0)
}

fn intercepted(r: Option<()>) -> v8::Intercepted {
    if r.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

/// The item `key`, if there is one and it shows as a property: what the prototypes have hides
/// it (`localStorage.key` stays the method).
fn storage_item(
    cx: &mut Cx<'_, '_, '_>,
    obj: Obj,
    holder: v8::Local<'_, v8::Object>,
    key: &str,
) -> Option<String> {
    let v = super::webstorage::area(cx, obj, |a| a.get(key).map(str::to_string)).ok()??;
    let name = cx.text(key);
    let proto = holder.get_prototype(cx.scope)?;
    let proto = v8::Local::<v8::Object>::try_from(proto).ok()?;
    (proto.has(cx.scope, name.into()) == Some(false)).then_some(v)
}

fn storage_read(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
    key: &str,
    rv: &mut v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    intercepted(with_cx(scope, holder, Iface::Storage, |cx, obj| {
        let v = storage_item(cx, obj, holder, key)?;
        let s = cx.text(&v);
        rv.set(v8::Local::new(&*cx.scope, s).into());
        Some(())
    }))
}

fn storage_write(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
    key: &str,
    value: v8::Local<'_, v8::Value>,
) -> v8::Intercepted {
    intercepted(with_cx(scope, holder, Iface::Storage, |cx, obj| {
        let set = cv::text(cx, value).and_then(|v| super::webstorage::set(cx, obj, key, &v.0));
        finish(cx, set);
        Some(())
    }))
}

fn storage_ask(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
    key: &str,
    rv: &mut v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    intercepted(with_cx(scope, holder, Iface::Storage, |cx, obj| {
        storage_item(cx, obj, holder, key)?;
        rv.set_int32(0);
        Some(())
    }))
}

fn storage_drop(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
    key: &str,
    rv: &mut v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    intercepted(with_cx(scope, holder, Iface::Storage, |cx, obj| {
        storage_item(cx, obj, holder, key)?;
        super::webstorage::remove(cx, obj, key).ok()?;
        rv.set_bool(true);
        Some(())
    }))
}

fn storage_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    match storage_key(scope, key) {
        Some(k) => storage_read(scope, args.holder(), &k, &mut rv),
        None => v8::Intercepted::kNo,
    }
}

fn storage_get_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    storage_read(scope, args.holder(), &index.to_string(), &mut rv)
}

fn storage_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    match storage_key(scope, key) {
        Some(k) => storage_write(scope, args.holder(), &k, value),
        None => v8::Intercepted::kNo,
    }
}

fn storage_set_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    storage_write(scope, args.holder(), &index.to_string(), value)
}

fn storage_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    match storage_key(scope, key) {
        Some(k) => storage_ask(scope, args.holder(), &k, &mut rv),
        None => v8::Intercepted::kNo,
    }
}

fn storage_query_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    storage_ask(scope, args.holder(), &index.to_string(), &mut rv)
}

fn storage_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    match storage_key(scope, key) {
        Some(k) => storage_drop(scope, args.holder(), &k, &mut rv),
        None => v8::Intercepted::kNo,
    }
}

fn storage_delete_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    storage_drop(scope, args.holder(), &index.to_string(), &mut rv)
}

/// The number a key stands for, if it is an array index: V8 asks for those apart.
fn index_of(key: &str) -> Option<u32> {
    let n: u32 = key.parse().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

fn storage_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let holder = args.holder();
    let _ = with_cx(scope, holder, Iface::Storage, |cx, obj| {
        let mut keys: Vec<String> =
            super::webstorage::area(cx, obj, |a| a.keys().map(str::to_string).collect()).ok()?;
        keys.retain(|k| index_of(k).is_none() && storage_item(cx, obj, holder, k).is_some());
        let values: Vec<v8::Local<v8::Value>> = keys.iter().map(|k| cx.text(k).into()).collect();
        let arr = v8::Array::new_with_elements(cx.scope, &values);
        rv.set(v8::Local::new(&*cx.scope, arr));
        Some(())
    });
}

fn storage_indices<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let _ = with_cx(scope, args.holder(), Iface::Storage, |cx, obj| {
        let found: Vec<u32> =
            super::webstorage::area(cx, obj, |a| a.keys().filter_map(index_of).collect()).ok()?;
        let values = found
            .iter()
            .map(|&n| v8::Integer::new_from_unsigned(cx.scope, n).into());
        let values: Vec<v8::Local<v8::Value>> = values.collect();
        let arr = v8::Array::new_with_elements(cx.scope, &values);
        rv.set(v8::Local::new(&*cx.scope, arr));
        Some(())
    });
}
