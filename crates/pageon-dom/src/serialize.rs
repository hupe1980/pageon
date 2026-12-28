//! HTML fragment serialization (HTML standard), driven by html5ever's serializer over an
//! iterative walk. `<template>` elements serialize their template contents.

use std::io;

use html5ever::serialize::{Serialize, SerializeOpts, Serializer, TraversalScope, serialize};
use html5ever::{LocalName, QualName, local_name, ns};

use crate::dom::{Dom, Namespace, NodeData, NodeId};

struct View<'a> {
    dom: &'a Dom,
    id: NodeId,
    /// The shadow trees to write, as `<template shadowrootmode>`.
    shadow: &'a dyn Fn(NodeId) -> bool,
}

enum Op {
    Open(NodeId),
    Close(QualName),
}

impl Dom {
    /// The children a serializer visits: template contents for `<template>`, else children.
    fn serialized_children(&self, id: NodeId) -> Vec<NodeId> {
        match self.get(id).map(|n| &n.data) {
            Some(NodeData::Element {
                template_contents: Some(t),
                ..
            }) => self.children(*t).collect(),
            _ => self.children(id).collect(),
        }
    }

    /// Serializes a node as HTML: documents and fragments serialize their children; other
    /// nodes serialize themselves (outerHTML).
    pub fn to_html(&self, id: NodeId) -> String {
        let scope = match self.get(id).map(|n| &n.data) {
            Some(NodeData::Document | NodeData::DocumentFragment) => {
                TraversalScope::ChildrenOnly(None)
            }
            Some(_) => TraversalScope::IncludeNode,
            None => return String::new(),
        };
        self.serialized(id, scope)
    }

    /// Serializes what is in a node (`innerHTML`). The text of a `<script>`, `<style>` or
    /// another element whose text is raw stays as it is: templates are kept there.
    pub fn inner_html(&self, id: NodeId) -> String {
        self.serialized(id, self.inner_scope(id))
    }

    fn inner_scope(&self, id: NodeId) -> TraversalScope {
        let name = match self.get(id) {
            // An SVG `<style>` is none of them.
            Some(n) if n.namespace() == Some(Namespace::Html) => match &n.data {
                NodeData::Element { name, .. } => Some(name.clone()),
                _ => None,
            },
            _ => None,
        };
        TraversalScope::ChildrenOnly(name)
    }

    /// [`Dom::inner_html`] with the shadow trees whose root `shadow` takes, each as a
    /// `<template shadowrootmode>` in its host.
    pub fn inner_html_with(&self, id: NodeId, shadow: impl Fn(NodeId) -> bool) -> String {
        self.serialized_with(id, self.inner_scope(id), &shadow)
    }

    fn serialized(&self, id: NodeId, scope: TraversalScope) -> String {
        self.serialized_with(id, scope, &|_| false)
    }

    fn serialized_with(
        &self,
        id: NodeId,
        scope: TraversalScope,
        shadow: &dyn Fn(NodeId) -> bool,
    ) -> String {
        let mut out = Vec::new();
        let opts = SerializeOpts {
            traversal_scope: scope,
            ..SerializeOpts::default()
        };
        // Writing into a Vec cannot fail.
        let _ = serialize(
            &mut out,
            &View {
                dom: self,
                id,
                shadow,
            },
            opts,
        );
        String::from_utf8(out).unwrap_or_default()
    }
}

impl View<'_> {
    /// Begins the `<template>` of the shadow tree of `host`, if it is wanted: its nodes come
    /// before the children of the host.
    fn open_shadow<S: Serializer>(
        &self,
        host: NodeId,
        serializer: &mut S,
        ops: &mut Vec<Op>,
    ) -> io::Result<()> {
        let Some(root) = self.dom.shadow_root(host).filter(|&r| (self.shadow)(r)) else {
            return Ok(());
        };
        let Some(NodeData::ShadowRoot {
            mode,
            delegates_focus,
            clonable,
            serializable,
            ..
        }) = self.dom.get(root).map(|n| &n.data)
        else {
            return Ok(());
        };
        let mode = match mode {
            crate::ShadowMode::Open => "open",
            crate::ShadowMode::Closed => "closed",
        };
        let attrs: Vec<(QualName, &str)> = [
            (true, "shadowrootmode", mode),
            (*delegates_focus, "shadowrootdelegatesfocus", ""),
            (*serializable, "shadowrootserializable", ""),
            (*clonable, "shadowrootclonable", ""),
        ]
        .into_iter()
        .filter(|(on, ..)| *on)
        .map(|(_, name, v)| (QualName::new(None, ns!(), LocalName::from(name)), v))
        .collect();
        let template = QualName::new(None, ns!(html), local_name!("template"));
        serializer.start_elem(template.clone(), attrs.iter().map(|(n, v)| (n, *v)))?;
        ops.push(Op::Close(template));
        let kids: Vec<NodeId> = self.dom.children(root).collect();
        ops.extend(kids.into_iter().rev().map(Op::Open));
        Ok(())
    }
}

impl Serialize for View<'_> {
    fn serialize<S: Serializer>(
        &self,
        serializer: &mut S,
        scope: TraversalScope,
    ) -> io::Result<()> {
        let mut ops: Vec<Op> = match scope {
            TraversalScope::IncludeNode => vec![Op::Open(self.id)],
            TraversalScope::ChildrenOnly(_) => self
                .dom
                .serialized_children(self.id)
                .into_iter()
                .rev()
                .map(Op::Open)
                .collect(),
        };
        if matches!(scope, TraversalScope::ChildrenOnly(_)) {
            self.open_shadow(self.id, serializer, &mut ops)?;
        }
        while let Some(op) = ops.pop() {
            match op {
                Op::Close(name) => serializer.end_elem(name)?,
                Op::Open(id) => {
                    let Some(node) = self.dom.get(id) else {
                        continue;
                    };
                    match &node.data {
                        NodeData::Element { name, attrs, .. } => {
                            serializer.start_elem(
                                name.clone(),
                                attrs.iter().map(|a| (&a.name, a.value.as_str())),
                            )?;
                            ops.push(Op::Close(name.clone()));
                            ops.extend(
                                self.dom
                                    .serialized_children(id)
                                    .into_iter()
                                    .rev()
                                    .map(Op::Open),
                            );
                            self.open_shadow(id, serializer, &mut ops)?;
                        }
                        NodeData::Doctype { name, .. } => serializer.write_doctype(name)?,
                        NodeData::Text(t) => serializer.write_text(t)?,
                        NodeData::Comment(t) => serializer.write_comment(t)?,
                        NodeData::ProcessingInstruction { target, data } => {
                            serializer.write_processing_instruction(target, data)?;
                        }
                        NodeData::Document
                        | NodeData::DocumentFragment
                        | NodeData::ShadowRoot { .. } => {
                            ops.extend(
                                self.dom
                                    .children(id)
                                    .collect::<Vec<_>>()
                                    .into_iter()
                                    .rev()
                                    .map(Op::Open),
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
