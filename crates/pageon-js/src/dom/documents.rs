//! Document, DocumentType and the document mixins.

use html5ever::ns;
use pageon_dom::{NodeData, NodeId};

use super::{create_element, element_children, gone, insert, text_content};
use crate::cv::{Cx, Error, Obj, R};
use crate::generated::Iface;
use crate::realm::{Coll, EventData, Slot};

fn root_element(cx: &Cx<'_, '_, '_>) -> Option<NodeId> {
    let root = cx.dom().root();
    root_element_of(cx, root)
}

fn html_child(cx: &Cx<'_, '_, '_>, tag: &str) -> Option<NodeId> {
    let root = cx.dom().root();
    html_child_of(cx, root, tag)
}

/// The document `this` is: a document `DOMParser` made, else the realm's own.
pub(crate) fn doc_of(cx: &Cx<'_, '_, '_>, this: Obj) -> NodeId {
    let dom = cx.dom();
    match this {
        Obj::Node(id) if matches!(dom.get(id).map(|n| &n.data), Some(NodeData::Document)) => id,
        _ => dom.root(),
    }
}

fn root_element_of(cx: &Cx<'_, '_, '_>, doc: NodeId) -> Option<NodeId> {
    let dom = cx.dom();
    element_children(&dom, doc).first().copied()
}

pub(crate) fn html_child_of(cx: &Cx<'_, '_, '_>, doc: NodeId, tag: &str) -> Option<NodeId> {
    let root = root_element_of(cx, doc)?;
    let dom = cx.dom();
    element_children(&dom, root)
        .into_iter()
        .find(|&c| dom.get(c).is_some_and(|n| n.is_html(tag)))
}

fn valid_name(name: &str) -> R<()> {
    let mut chars = name.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == ':')
        && name
            .chars()
            .all(|c| !c.is_whitespace() && !matches!(c, '<' | '>' | '"' | '\'' | '/' | '=' | '\0'));
    if ok {
        Ok(())
    } else {
        Err(Error::dom(
            "InvalidCharacterError",
            format!("The tag name provided ('{name}') is not a valid name."),
        ))
    }
}

/// The name `createElementNS` gives an element.
pub(crate) fn qualified(ns: Option<&str>, qname: &str) -> html5ever::QualName {
    let (prefix, local) = match qname.split_once(':') {
        Some((p, l)) => (Some(p.into()), l),
        None => (None, qname),
    };
    let ns = html5ever::Namespace::from(ns.unwrap_or_default());
    html5ever::QualName::new(prefix, ns, local.into())
}

/// `Document`.
pub mod document {
    /// A document no browser shows, with the shadow roots written in it.
    pub fn parse_html_unsafe(
        cx: &mut Cx<'_, '_, '_>,
        html: String,
        _options: crate::cv::Value,
    ) -> R<Obj> {
        let doc = crate::dom::basics::inert_document(cx, &html);
        crate::dom::shadow::attach_written(cx, doc)?;
        Ok(Obj::Node(doc))
    }

    pub fn create_range(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let doc = doc_of(cx, this);
        let p = pageon_dom::Boundary::new(doc, 0);
        Ok(crate::dom::ranges::new_range(cx, p, p))
    }

    pub fn get_selection(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let doc = doc_of(cx, this);
        Ok(crate::dom::selecting::object(cx, doc))
    }

    pub fn caret_position_from_point(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
        _options: crate::generated::CaretPositionFromPointOptions,
    ) -> R<Option<Obj>> {
        let _c = crate::realm::cause("caretPositionFromPoint");
        if doc_of(cx, this) != cx.dom().root() {
            return Ok(None);
        }
        let hit = cx.realm.layout().caret_at(x as f32, y as f32);
        Ok(hit.map(|(n, o)| {
            Obj::Slab(cx.st().alloc(
                crate::generated::Iface::CaretPosition,
                crate::realm::Slot::CaretPosition(n, o),
            ))
        }))
    }

    pub fn exec_command(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        command: String,
        _show_ui: bool,
        value: String,
    ) -> R<bool> {
        crate::dom::editing::exec(cx, &command, &value)
    }

    pub fn query_command_enabled(cx: &mut Cx<'_, '_, '_>, _this: Obj, command: String) -> R<bool> {
        Ok(crate::dom::editing::enabled(cx, &command))
    }

    pub fn query_command_supported(
        _cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        command: String,
    ) -> R<bool> {
        Ok(crate::dom::editing::supported(&command))
    }

    pub fn query_command_state(cx: &mut Cx<'_, '_, '_>, _this: Obj, command: String) -> R<bool> {
        Ok(crate::dom::editing::state(cx, &command))
    }

    pub fn query_command_indeterm(
        _cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        _command: String,
    ) -> R<bool> {
        Ok(false)
    }

    pub fn query_command_value(
        _cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        _command: String,
    ) -> R<String> {
        Ok(String::new())
    }

    use super::*;

    /// `hidden`: an agent's tab is the visible one, until it is left.
    pub fn get_hidden(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(cx.st().hidden)
    }

    /// `visibilityState` (see `hidden`).
    pub fn get_visibility_state(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(if cx.st().hidden { "hidden" } else { "visible" }.into())
    }

    pub fn get_scrolling_element(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<Obj>> {
        Ok(root_element(cx).map(Obj::Node))
    }

    /// `document.createTreeWalker(root, whatToShow, filter)`.
    pub fn create_tree_walker(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        root: Obj,
        what_to_show: u32,
        filter: Option<crate::cv::Value>,
    ) -> R<Obj> {
        if let Obj::Foreign(realm, n) = root {
            return crate::dom::adopt::there(cx, realm, |cx| {
                crate::dom::traversal::create(cx, Obj::Node(n), what_to_show, filter)
            });
        }
        crate::dom::traversal::create(cx, root, what_to_show, filter)
    }

    pub fn create_node_iterator(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        root: Obj,
        what_to_show: u32,
        filter: Option<crate::cv::Value>,
    ) -> R<Obj> {
        if let Obj::Foreign(realm, n) = root {
            return crate::dom::adopt::there(cx, realm, |cx| {
                crate::dom::traversal::create_iterator(cx, Obj::Node(n), what_to_show, filter)
            });
        }
        crate::dom::traversal::create_iterator(cx, root, what_to_show, filter)
    }

    /// `document.cookie`: the cookies of the document's URL that script may see (not
    /// `HttpOnly`), at the virtual time.
    pub fn get_cookie(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        crate::dom::opaque_storage(cx, "cookie")?;
        let now = cx.realm.shared.borrow().now as u64;
        let st = cx.realm.st.borrow();
        let r = st.net.borrow().document_cookie(&st.client, now);
        Ok(r)
    }

    /// `document.cookie = "…"`: stored as if from a response, but never `HttpOnly`.
    pub fn set_cookie(cx: &mut Cx<'_, '_, '_>, _this: Obj, v: String) -> R<()> {
        crate::dom::opaque_storage(cx, "cookie")?;
        let now = cx.realm.shared.borrow().now as u64;
        let st = cx.realm.st.borrow();
        st.net.borrow_mut().set_document_cookie(&st.client, &v, now);
        drop(st);
        crate::dom::services::look_at_cookies(&cx.realm);
        Ok(())
    }

    pub fn get_url(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(cx.st().url.clone())
    }

    pub fn get_document_uri(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get_url(cx, this)
    }

    pub fn get_compat_mode(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(if cx.dom().quirks_mode == pageon_dom::QuirksMode::Quirks {
            "BackCompat"
        } else {
            "CSS1Compat"
        }
        .into())
    }

    pub fn get_character_set(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok("UTF-8".into())
    }

    pub fn get_charset(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get_character_set(cx, this)
    }

    pub fn get_input_encoding(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get_character_set(cx, this)
    }

    pub fn get_content_type(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let doc = doc_of(cx, this);
        Ok(cx.dom().content_type(doc).unwrap_or("text/html").into())
    }

    pub fn get_doctype(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let doc = doc_of(cx, this);
        let dom = cx.dom();
        Ok(dom
            .children(doc)
            .find(|&c| matches!(dom.get(c).map(|n| &n.data), Some(NodeData::Doctype { .. })))
            .map(Obj::Node))
    }

    pub fn get_document_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let doc = doc_of(cx, this);
        Ok(root_element_of(cx, doc).map(Obj::Node))
    }

    pub fn get_elements_by_tag_name(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Obj> {
        Ok(cx.alloc(
            Iface::HTMLCollection,
            Slot::Collection(Coll::Tag(this.node()?, name)),
        ))
    }

    pub fn get_elements_by_tag_name_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        local: String,
    ) -> R<Obj> {
        Ok(cx.alloc(
            Iface::HTMLCollection,
            Slot::Collection(Coll::TagNs(this.node()?, ns, local)),
        ))
    }

    pub fn get_elements_by_class_name(cx: &mut Cx<'_, '_, '_>, this: Obj, names: String) -> R<Obj> {
        let classes = names.split_ascii_whitespace().map(str::to_string).collect();
        Ok(cx.alloc(
            Iface::HTMLCollection,
            Slot::Collection(Coll::Class(this.node()?, classes)),
        ))
    }

    pub fn create_element(cx: &mut Cx<'_, '_, '_>, this: Obj, local: String, is: String) -> R<Obj> {
        valid_name(&local)?;
        // An XML document keeps the case; only XHTML makes HTML elements.
        let doc = doc_of(cx, this);
        let xml = cx
            .dom()
            .content_type(doc)
            .map(|t| t == "application/xhtml+xml");
        if let Some(xhtml) = xml {
            let ns = if xhtml { ns!(html) } else { ns!() };
            return Ok(Obj::Node(super::create_element(
                &mut cx.dom_mut(),
                ns,
                &local,
            )));
        }
        let local = local.to_ascii_lowercase();
        let el = super::create_element(&mut cx.dom_mut(), ns!(html), &local);
        if local == "script" {
            cx.st().force_async.insert(el);
        }
        if !is.is_empty() {
            let _ = cx.dom_mut().set_attr(el, "is", &is);
        }
        // A defined custom element is constructed now.
        Ok(Obj::Node(crate::dom::custom_elements::created(cx, el)?))
    }

    pub fn create_element_ns(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        ns: Option<String>,
        qname: String,
        is: String,
    ) -> R<Obj> {
        valid_name(&qname)?;
        let name = qualified(ns.as_deref(), &qname);
        let html = name.ns == ns!(html);
        let el = crate::dom::create_named(&mut cx.dom_mut(), name, Vec::new());
        if !html {
            return Ok(Obj::Node(el));
        }
        if !is.is_empty() {
            let _ = cx.dom_mut().set_attr(el, "is", &is);
        }
        Ok(Obj::Node(crate::dom::custom_elements::created(cx, el)?))
    }

    pub fn create_attribute(cx: &mut Cx<'_, '_, '_>, this: Obj, local: String) -> R<Obj> {
        valid_name(&local)?;
        let doc = doc_of(cx, this);
        let html = cx.dom().content_type(doc).is_none();
        let local = if html {
            local.to_ascii_lowercase()
        } else {
            local
        };
        let name = html5ever::QualName::new(None, ns!(), local.into());
        Ok(crate::dom::attrs::create(cx, name))
    }

    pub fn create_attribute_ns(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        ns: Option<String>,
        qname: String,
    ) -> R<Obj> {
        valid_name(&qname)?;
        let name = qualified(ns.as_deref(), &qname);
        Ok(crate::dom::attrs::create(cx, name))
    }

    pub fn create_document_fragment(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(Obj::Node(cx.dom_mut().create(NodeData::DocumentFragment)))
    }

    pub fn create_text_node(cx: &mut Cx<'_, '_, '_>, _this: Obj, data: String) -> R<Obj> {
        Ok(Obj::Node(cx.dom_mut().create(NodeData::Text(data))))
    }

    /// Only XML documents hold CDATA sections; pageon keeps them as the text they are.
    pub fn create_cdata_section(cx: &mut Cx<'_, '_, '_>, this: Obj, data: String) -> R<Obj> {
        let doc = doc_of(cx, this);
        if cx.dom().content_type(doc).is_none() {
            return Err(Error::dom(
                "NotSupportedError",
                "Failed to execute 'createCDATASection' on 'Document': This operation is not supported for HTML documents.",
            ));
        }
        create_text_node(cx, this, data)
    }

    pub fn create_processing_instruction(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        target: String,
        data: String,
    ) -> R<Obj> {
        valid_name(&target)?;
        if data.contains("?>") {
            return Err(Error::dom(
                "InvalidCharacterError",
                "Failed to execute 'createProcessingInstruction' on 'Document': The data provided contains '?>'.",
            ));
        }
        let data = NodeData::ProcessingInstruction { target, data };
        Ok(Obj::Node(cx.dom_mut().create(data)))
    }

    pub fn create_comment(cx: &mut Cx<'_, '_, '_>, _this: Obj, data: String) -> R<Obj> {
        Ok(Obj::Node(cx.dom_mut().create(NodeData::Comment(data))))
    }

    /// A copy of `node` for this document (`deep`: with its subtree). pageon's documents share
    /// one arena per realm, so this is `cloneNode`.
    pub fn import_node(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        node: Obj,
        deep: crate::cv::OrBool<crate::generated::ImportNodeOptions>,
    ) -> R<Obj> {
        if let Obj::Foreign(realm, id) = node {
            // A node of another document of this engine (a same-origin frame): copied in.
            let deep = match deep {
                crate::cv::OrBool::Bool(b) => b,
                crate::cv::OrBool::Dict(_) => true,
            };
            let src = crate::frames::foreign(cx, realm)?;
            let src = src.dom.borrow();
            if matches!(
                src.get(id).map(|n| &n.data),
                None | Some(NodeData::Document | NodeData::ShadowRoot { .. })
            ) {
                return Err(Error::dom(
                    "NotSupportedError",
                    "The node provided is a document or a shadow root, which may not be imported.",
                ));
            }
            let copy = cx.dom_mut().copy(Some(&src), id, deep);
            let copy = copy.ok_or_else(|| Error::dom("NotFoundError", "the node is gone"))?;
            crate::dom::custom_elements::candidates(cx, copy);
            return Ok(Obj::Node(copy));
        }
        let id = node.node()?;
        if matches!(
            cx.dom().get(id).map(|n| &n.data),
            Some(NodeData::Document | NodeData::ShadowRoot { .. })
        ) {
            return Err(Error::dom(
                "NotSupportedError",
                "The node provided is a document or a shadow root, which may not be imported.",
            ));
        }
        let deep = match deep {
            crate::cv::OrBool::Bool(b) => b,
            crate::cv::OrBool::Dict(_) => true,
        };
        let copy = crate::dom::copy_of(cx, id, deep)?;
        crate::dom::custom_elements::candidates(cx, copy);
        Ok(Obj::Node(copy))
    }

    pub fn adopt_node(cx: &mut Cx<'_, '_, '_>, _this: Obj, node: Obj) -> R<Obj> {
        if let Obj::Foreign(realm, id) = node {
            let other = crate::frames::foreign(cx, realm)?;
            let kept = matches!(
                other.dom.borrow().get(id).map(|n| &n.data),
                Some(NodeData::Document)
            );
            if !kept {
                return crate::dom::adopt::node(cx, node).map(Obj::Node);
            }
        }
        let id = node.node()?;
        if matches!(cx.dom().get(id).map(|n| &n.data), Some(NodeData::Document)) {
            return Err(Error::dom(
                "NotSupportedError",
                "The node provided is a document, which may not be adopted.",
            ));
        }
        super::super::detach(cx, id)?;
        Ok(node)
    }

    pub fn create_event(cx: &mut Cx<'_, '_, '_>, _this: Obj, interface: String) -> R<Obj> {
        let iface = match interface.to_ascii_lowercase().as_str() {
            "event" | "events" | "htmlevents" | "svgevents" => Iface::Event,
            "customevent" => Iface::CustomEvent,
            "uievent" | "uievents" => Iface::UIEvent,
            "mouseevent" | "mouseevents" => Iface::MouseEvent,
            "keyboardevent" => Iface::KeyboardEvent,
            "focusevent" => Iface::FocusEvent,
            "compositionevent" => Iface::CompositionEvent,
            "dragevent" => Iface::DragEvent,
            "hashchangeevent" => Iface::HashChangeEvent,
            "messageevent" => Iface::MessageEvent,
            "beforeunloadevent" => Iface::BeforeUnloadEvent,
            "storageevent" => Iface::StorageEvent,
            _ => {
                return Err(Error::dom(
                    "NotSupportedError",
                    format!("The provided event type ('{interface}') is invalid."),
                ));
            }
        };
        let time = {
            let sh = cx.realm.shared.borrow();
            sh.now - sh.origin
        };
        Ok(cx.alloc(
            iface,
            Slot::Event(Box::new(EventData {
                time,
                ..EventData::default()
            })),
        ))
    }

    pub fn get_location(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<Obj>> {
        Ok(Some(super::super::window::get_location(cx, Obj::Window)?))
    }

    pub fn get_domain(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        // An `about:` document has the origin of the one that made it.
        let origin = cx.st().origin.clone();
        Ok(url::Url::parse(&origin)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default())
    }

    /// Pages are origin-keyed, as in Chrome: a valid value (the host or a registrable suffix of
    /// it) is accepted and changes nothing; anything else is a SecurityError.
    pub fn set_domain(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let host = get_domain(cx, this)?;
        let v = v.to_ascii_lowercase();
        let suffix = host == v
            || (host.ends_with(&format!(".{v}"))
                && host.parse::<std::net::IpAddr>().is_err()
                && !pageon_net::site::is_public_suffix(&v));
        if host.is_empty() || !suffix {
            return Err(Error::dom(
                "SecurityError",
                format!("'{v}' is not a suffix of '{host}'."),
            ));
        }
        Ok(())
    }

    pub fn get_referrer(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(cx.st().client.referrer.to_string())
    }

    pub fn get_last_modified(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        let now = cx.realm.shared.borrow().origin;
        Ok(format_date(now))
    }

    pub fn get_ready_state(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(cx.st().ready_state.to_string())
    }

    pub fn get_title(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let doc = doc_of(cx, this);
        let dom = cx.dom();
        let title = dom.traverse(doc).find_map(|e| match e {
            pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("title")) => Some(n),
            _ => None,
        });
        Ok(title
            .map(|t| {
                text_content(&dom, t)
                    .split_ascii_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default())
    }

    pub fn set_title(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let doc = doc_of(cx, this);
        let existing = {
            let dom = cx.dom();
            dom.traverse(doc).find_map(|e| match e {
                pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("title")) => {
                    Some(n)
                }
                _ => None,
            })
        };
        let title = match existing {
            Some(t) => t,
            None => {
                let Some(head) = html_child_of(cx, doc, "head") else {
                    return Ok(());
                };
                let t = super::create_element(&mut cx.dom_mut(), ns!(html), "title");
                insert(cx, head, t, None)?;
                t
            }
        };
        super::super::node::replace_with_text(cx, title, &v)
    }

    pub fn get_dir(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let doc = doc_of(cx, this);
        Ok(root_element_of(cx, doc)
            .and_then(|r| {
                cx.dom()
                    .get(r)
                    .and_then(|n| n.attr("dir"))
                    .map(str::to_string)
            })
            .unwrap_or_default())
    }

    pub fn set_dir(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let doc = doc_of(cx, this);
        if let Some(r) = root_element_of(cx, doc) {
            cx.dom_mut().set_attr(r, "dir", &v).map_err(|_| gone())?;
        }
        Ok(())
    }

    pub fn get_body(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let doc = doc_of(cx, this);
        Ok(html_child_of(cx, doc, "body")
            .or_else(|| html_child_of(cx, doc, "frameset"))
            .map(Obj::Node))
    }

    pub fn set_body(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Obj>) -> R<()> {
        let Some(new) = v else {
            return Err(Error::dom(
                "HierarchyRequestError",
                "The new body must not be null.",
            ));
        };
        let new = crate::dom::adopt::node(cx, new)?;
        let doc = doc_of(cx, this);
        let Some(root) = root_element_of(cx, doc) else {
            return Ok(());
        };
        if let Some(Obj::Node(old)) = get_body(cx, this)? {
            super::super::node::replace_child(cx, Obj::Node(root), Obj::Node(new), Obj::Node(old))?;
        } else {
            insert(cx, root, new, None)?;
        }
        Ok(())
    }

    pub fn get_head(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let doc = doc_of(cx, this);
        Ok(html_child_of(cx, doc, "head").map(Obj::Node))
    }

    pub fn get_images(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(super::super::window_same(
            cx,
            "images",
            Iface::HTMLCollection,
            Slot::Collection(Coll::Doc("images")),
        ))
    }

    pub fn get_links(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(super::super::window_same(
            cx,
            "links",
            Iface::HTMLCollection,
            Slot::Collection(Coll::Doc("links")),
        ))
    }

    pub fn get_forms(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(super::super::window_same(
            cx,
            "forms",
            Iface::HTMLCollection,
            Slot::Collection(Coll::Doc("forms")),
        ))
    }

    pub fn get_scripts(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(super::super::window_same(
            cx,
            "scripts",
            Iface::HTMLCollection,
            Slot::Collection(Coll::Doc("scripts")),
        ))
    }

    pub fn get_elements_by_name(cx: &mut Cx<'_, '_, '_>, _this: Obj, name: String) -> R<Obj> {
        Ok(cx.alloc(Iface::NodeList, Slot::Collection(Coll::Name(name))))
    }

    pub fn get_model_context(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(crate::dom::webmcp::model_context_of(cx))
    }

    pub fn get_current_script(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<Obj>> {
        Ok(cx.st().current_script.map(Obj::Node))
    }

    pub fn get_default_view(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<Obj>> {
        Ok(Some(Obj::Window))
    }

    pub fn has_focus(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(true)
    }

    pub fn get_implementation(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        Ok(super::super::window_same(
            cx,
            "implementation",
            Iface::DOMImplementation,
            Slot::Implementation,
        ))
    }

    /// An HTTP date (`MM/DD/YYYY hh:mm:ss`, as `lastModified` formats it).
    fn format_date(ms: f64) -> String {
        let secs = (ms / 1000.0).floor() as i64;
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        // Civil from days (Howard Hinnant).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        format!(
            "{m:02}/{d:02}/{y:04} {:02}:{:02}:{:02}",
            rem / 3600,
            rem % 3600 / 60,
            rem % 60
        )
    }
}

/// The `DocumentOrShadowRoot` mixin.
pub mod document_or_shadow_root {
    use super::*;

    /// A hit can cross shadow boundaries. Expose only what the calling root can see.
    pub fn element_from_point(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
    ) -> R<Option<Obj>> {
        let _c = crate::realm::cause("elementFromPoint");
        let root = this.node()?;
        let hit = cx.realm.layout().element_at(x as f32, y as f32);
        Ok(hit.map(|id| Obj::Node(crate::dom::shadow::retarget(&cx.dom(), id, root))))
    }

    /// Approximate the paint stack by the hit and its flattened ancestors.
    /// Overlapping siblings underneath the hit are not included.
    pub fn elements_from_point(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<Vec<Obj>> {
        let _c = crate::realm::cause("elementsFromPoint");
        let root = this.node()?;
        let mut hit = cx.realm.layout().element_at(x as f32, y as f32);
        let dom = cx.dom();
        let mut out = Vec::new();
        while let Some(id) = hit {
            let visible = crate::dom::shadow::retarget(&dom, id, root);
            if dom.get(visible).is_some_and(|n| n.local_name().is_some())
                && out.last() != Some(&Obj::Node(visible))
            {
                out.push(Obj::Node(visible));
            }
            hit = dom.flat_parent(visible);
        }
        Ok(out)
    }

    pub fn get_style_sheets(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        crate::dom::sheets::get_style_sheets(cx, this.node()?)
    }

    pub fn get_adopted_style_sheets(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<crate::cv::Value> {
        crate::dom::sheets::get_adopted(cx, this.node()?)
    }

    pub fn set_adopted_style_sheets(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Vec<Obj>) -> R<()> {
        crate::dom::sheets::set_adopted(cx, this.node()?, v)
    }

    /// The focused element, retargeted: the host for focus inside a shadow tree; on a shadow
    /// root, the focused element in its tree (or a host within it).
    pub fn get_active_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let me = this.node()?;
        let focused = crate::frames::focused_frame(cx).or_else(|| cx.dom().focused());
        let dom = cx.dom();
        if dom.root() == me {
            return Ok(focused
                .map(|f| crate::dom::shadow::retarget(&dom, f, me))
                .or_else(|| {
                    drop(dom);
                    html_child(cx, "body")
                })
                .map(Obj::Node));
        }
        Ok(focused
            .filter(|&f| crate::dom::shadow::includes(&dom, me, f) && f != me)
            .map(|f| crate::dom::shadow::retarget(&dom, f, me))
            .filter(|&r| dom.root_of(r) == me)
            .map(Obj::Node))
    }
}

/// `DocumentType`.
pub mod document_type {
    use super::*;

    fn field(cx: &Cx<'_, '_, '_>, this: Obj, which: u8) -> R<String> {
        match cx.dom().get(this.node()?).map(|n| &n.data) {
            Some(NodeData::Doctype {
                name,
                public_id,
                system_id,
            }) => Ok(match which {
                0 => name.clone(),
                1 => public_id.clone(),
                _ => system_id.clone(),
            }),
            _ => Err(gone()),
        }
    }

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        field(cx, this, 0)
    }

    pub fn get_public_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        field(cx, this, 1)
    }

    pub fn get_system_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        field(cx, this, 2)
    }
}

/// The `NonElementParentNode` mixin.
pub mod non_element_parent_node {
    use super::*;

    pub fn get_element_by_id(cx: &mut Cx<'_, '_, '_>, this: Obj, id: String) -> R<Option<Obj>> {
        if id.is_empty() {
            return Ok(None);
        }
        let root = this.node()?;
        let dom = cx.dom();
        Ok(dom.find_by_id(root, &id).map(Obj::Node))
    }
}

/// `DOMImplementation`.
pub mod dom_implementation {
    use super::*;

    /// `createHTMLDocument(title)`: an inert document (as `DOMParser` makes) with a doctype,
    /// `<html>`, `<head>` with the title when given, and `<body>`.
    pub fn create_html_document(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        title: Option<String>,
    ) -> R<Obj> {
        let t = title
            .map(|t| {
                let t = t.replace('&', "&amp;").replace('<', "&lt;");
                format!("<title>{t}</title>")
            })
            .unwrap_or_default();
        let html = format!("<!DOCTYPE html><html><head>{t}</head><body></body></html>");
        Ok(Obj::Node(crate::dom::basics::inert_document(cx, &html)))
    }

    pub fn create_document_type(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        name: String,
        public_id: String,
        system_id: String,
    ) -> R<Obj> {
        let data = NodeData::Doctype {
            name,
            public_id,
            system_id,
        };
        Ok(Obj::Node(cx.dom_mut().create(data)))
    }

    /// `createDocument(namespace, name, doctype)`: an XML document with a root element when
    /// it is given a name.
    pub fn create_document(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        ns: Option<String>,
        name: String,
        doctype: Option<Obj>,
    ) -> R<Obj> {
        if !name.is_empty() {
            valid_name(&name)?;
        }
        let ty = match ns.as_deref() {
            Some("http://www.w3.org/1999/xhtml") => "application/xhtml+xml",
            Some("http://www.w3.org/2000/svg") => "image/svg+xml",
            _ => "application/xml",
        };
        let doctype = doctype.map(|d| d.node()).transpose()?;
        let mut dom = cx.dom_mut();
        let doc = dom.create_xml_document(ty);
        if let Some(d) = doctype {
            let _ = dom.detach(d);
            let _ = dom.append(doc, d);
        }
        if !name.is_empty() {
            let q = qualified(ns.as_deref(), &name);
            let root = crate::dom::create_named(&mut dom, q, Vec::new());
            let _ = dom.append(doc, root);
        }
        Ok(Obj::Node(doc))
    }

    /// Historical; always `true`, as the DOM standard says.
    pub fn has_feature(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(true)
    }
}
