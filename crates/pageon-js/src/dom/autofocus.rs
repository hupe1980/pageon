//! `autofocus`: when a document is shown, the first element that asks for the focus gets it,
//! once for the document of a tab. Documents of its own site in frames may ask too.

use crate::cv::Cx;
use pageon_dom::{Dom, Edge, NodeId, Pointed};
use pageon_layout::{Layout, Visibility};
use std::rc::Rc;

/// What asks for the focus in a document.
#[derive(Debug, Default)]
pub struct Autofocus {
    /// Whether to look at the next rendering update.
    due: bool,
    /// The focus was given, or was somewhere already (in the document of a tab).
    pub done: bool,
    /// The elements that scripts put in: they come after those the parser made.
    late: Vec<NodeId>,
}

impl Autofocus {
    /// Elements to look at.
    pub(crate) fn waiting(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.late.iter().copied()
    }
}

fn asks(dom: &Dom, id: NodeId) -> bool {
    dom.get(id).is_some_and(|n| n.attr("autofocus").is_some())
}

fn asking(dom: &Dom) -> impl Iterator<Item = NodeId> + '_ {
    dom.traverse(dom.root()).filter_map(|e| match e {
        Edge::Enter(id) if asks(dom, id) => Some(id),
        _ => None,
    })
}

/// The first of the elements with `autofocus` that can take the focus; `late`: those that
/// come after the others.
pub fn first(dom: &Dom, late: &[NodeId], layout: impl FnOnce() -> Rc<Layout>) -> Option<NodeId> {
    let mut found: Vec<NodeId> = asking(dom).filter(|id| !late.contains(id)).collect();
    found.extend(
        late.iter()
            .copied()
            .filter(|&id| dom.is_connected(id) && asks(dom, id)),
    );
    found.retain(|&id| super::html_or_svg_or_math_ml_element::takes_focus(dom, id));
    if found.is_empty() {
        return None;
    }
    let layout = layout();
    found
        .into_iter()
        // The areas of an image map have no box.
        .find(|&id| {
            layout.visibility(id) != Visibility::NotRendered
                || dom.get(id).is_some_and(|n| n.is_html("area"))
        })
}

/// The document is parsed: if elements ask for the focus, one gets it when the document is
/// rendered next.
pub(crate) fn parsed(cx: &Cx<'_, '_, '_>) {
    let any = asking(&cx.dom()).next().is_some();
    if any {
        look(cx);
    }
}

fn look(cx: &Cx<'_, '_, '_>) {
    cx.st().autofocus.due = true;
    super::intersection::defer(cx);
}

/// A script put elements that ask for the focus into the document.
pub(crate) fn inserted(cx: &Cx<'_, '_, '_>, found: Vec<NodeId>) {
    if found.is_empty() {
        return;
    }
    cx.st().autofocus.late.extend(found);
    look(cx);
}

/// Gives the focus, in a rendering update.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>) {
    let late = {
        let mut st = cx.st();
        if !std::mem::take(&mut st.autofocus.due) {
            return;
        }
        std::mem::take(&mut st.autofocus.late)
    };
    let Some(around) = own_site(cx) else {
        return;
    };
    // The last one is the document of the tab.
    let top = around.last().unwrap_or(&around[0]);
    if top.st.borrow().autofocus.done {
        return;
    }
    let in_frame = cx
        .st()
        .frame
        .as_ref()
        .is_some_and(|(f, _)| f.borrow().focused.is_some_and(|c| c != 0));
    if in_frame || top.dom.borrow().focused().is_some() {
        top.st.borrow_mut().autofocus.done = true;
        return;
    }
    // The address names an element: the reader looks there.
    if around
        .iter()
        .any(|r| r.dom.borrow().pointed(Pointed::Target).is_some())
    {
        return;
    }
    let found = {
        let dom = cx.dom();
        first(&dom, &late, || cx.realm.styles())
    };
    if let Some(id) = found {
        top.st.borrow_mut().autofocus.done = true;
        let _ = super::html_or_svg_or_math_ml_element::take_focus(cx, id);
    }
}

/// This document and those around it, up to that of the tab. `None` if one of them is of
/// another origin, or may not run scripts: then this one may not take the focus.
fn own_site(cx: &Cx<'_, '_, '_>) -> Option<Vec<Rc<crate::realm::Realm>>> {
    if cx.st().scripting_disabled() {
        return None;
    }
    let mut out = vec![cx.realm.clone()];
    let Some((frames, mut at)) = cx.st().frame.clone() else {
        return Some(out);
    };
    let frames = frames.borrow();
    let engine = frames.entries.get(at as usize)?.engine;
    while let Some(up) = frames.entries.get(at as usize)?.parent {
        let entry = frames.entries.get(up as usize)?;
        // An engine runs the documents of one origin.
        if entry.engine != engine {
            return None;
        }
        let realm = cx
            .realm
            .shared
            .borrow()
            .realms
            .get(entry.realm?)?
            .upgrade()?;
        out.push(realm);
        at = up;
    }
    Some(out)
}
