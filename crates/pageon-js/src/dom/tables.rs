//! Tables built by script (HTML §4.9): rows, cells, sections and captions.

use html5ever::ns;
use pageon_dom::NodeId;

use super::{collect, create_element, element_children, node, same};
use crate::cv::{Cx, Error, Obj, R};
use crate::generated::Iface;
use crate::realm::{Coll, Slot};

fn is(cx: &Cx<'_, '_, '_>, id: NodeId, tags: &[&str]) -> bool {
    cx.dom()
        .get(id)
        .is_some_and(|n| tags.iter().any(|t| n.is_html(t)))
}

/// The element children of `parent` with one of these names.
fn children(cx: &Cx<'_, '_, '_>, parent: NodeId, tags: &[&str]) -> Vec<NodeId> {
    let mut all = element_children(&cx.dom(), parent);
    all.retain(|&c| is(cx, c, tags));
    all
}

fn make(cx: &mut Cx<'_, '_, '_>, tag: &str) -> NodeId {
    create_element(&mut cx.dom_mut(), ns!(html), tag)
}

fn put(cx: &mut Cx<'_, '_, '_>, parent: NodeId, new: NodeId, before: Option<NodeId>) -> R<Obj> {
    node::insert_before(cx, Obj::Node(parent), Obj::Node(new), before.map(Obj::Node))
}

fn drop_child(cx: &mut Cx<'_, '_, '_>, child: NodeId) -> R<()> {
    let parent = cx.dom().parent(child);
    match parent {
        Some(p) => node::remove_child(cx, Obj::Node(p), Obj::Node(child)).map(|_| ()),
        None => Ok(()),
    }
}

fn out_of_range(index: i32, len: usize) -> Error {
    Error::dom(
        "IndexSizeError",
        format!("The index provided ({index}) is not in the range [-1, {len}]."),
    )
}

/// Where `insertRow(index)` and `insertCell(index)` put the new element among `items`.
fn slot_for(items: &[NodeId], index: i32) -> R<Option<NodeId>> {
    match usize::try_from(index) {
        Ok(i) if i <= items.len() => Ok(items.get(i).copied()),
        Err(_) if index == -1 => Ok(None),
        _ => Err(out_of_range(index, items.len())),
    }
}

/// Deletes the item at `index`; -1 is the last.
fn delete(cx: &mut Cx<'_, '_, '_>, items: &[NodeId], index: i32) -> R<()> {
    let at = match usize::try_from(index) {
        Ok(i) if i < items.len() => items.get(i),
        Err(_) if index == -1 => items.last(),
        _ => return Err(out_of_range(index, items.len())),
    };
    at.map_or(Ok(()), |&n| drop_child(cx, n))
}

/// `HTMLTableElement`.
pub mod html_table_element {
    use super::*;

    fn list(cx: &mut Cx<'_, '_, '_>, this: Obj, key: &'static str, of: Coll) -> R<Obj> {
        let slot = Slot::Collection(of);
        Ok(same(cx, this.node()?, key, Iface::HTMLCollection, slot))
    }

    pub fn get_rows(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        list(cx, this, "rows", Coll::TableRows(id))
    }

    pub fn get_t_bodies(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        list(cx, this, "tBodies", Coll::TableBodies(id))
    }

    fn part(cx: &Cx<'_, '_, '_>, this: Obj, tag: &str) -> R<Option<NodeId>> {
        Ok(children(cx, this.node()?, &[tag]).first().copied())
    }

    /// Where the head goes: after the captions and column groups.
    fn after_columns(cx: &Cx<'_, '_, '_>, table: NodeId) -> Option<NodeId> {
        element_children(&cx.dom(), table)
            .into_iter()
            .find(|&c| !is(cx, c, &["caption", "colgroup"]))
    }

    fn put_part(cx: &mut Cx<'_, '_, '_>, this: Obj, tag: &str, new: NodeId) -> R<Obj> {
        let table = this.node()?;
        let before = match tag {
            "caption" => cx.dom().children(table).next(),
            "thead" => after_columns(cx, table),
            _ => None,
        };
        put(cx, table, new, before)
    }

    fn create(cx: &mut Cx<'_, '_, '_>, this: Obj, tag: &str) -> R<Obj> {
        if let Some(found) = part(cx, this, tag)? {
            return Ok(Obj::Node(found));
        }
        let new = make(cx, tag);
        put_part(cx, this, tag, new)
    }

    fn remove(cx: &mut Cx<'_, '_, '_>, this: Obj, tag: &str) -> R<()> {
        part(cx, this, tag)?.map_or(Ok(()), |n| drop_child(cx, n))
    }

    fn replace(cx: &mut Cx<'_, '_, '_>, this: Obj, tag: &str, new: Option<Obj>) -> R<()> {
        let new = new.map(Obj::node).transpose()?;
        if new.is_some_and(|n| !is(cx, n, &[tag])) {
            return Err(Error::dom(
                "HierarchyRequestError",
                format!("The element is not a <{tag}>."),
            ));
        }
        if new.is_some() && part(cx, this, tag)? == new {
            return Ok(());
        }
        remove(cx, this, tag)?;
        match new {
            Some(n) => put_part(cx, this, tag, n).map(|_| ()),
            None => Ok(()),
        }
    }

    pub fn get_caption(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(part(cx, this, "caption")?.map(Obj::Node))
    }

    pub fn set_caption(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Obj>) -> R<()> {
        replace(cx, this, "caption", v)
    }

    pub fn create_caption(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        create(cx, this, "caption")
    }

    pub fn delete_caption(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        remove(cx, this, "caption")
    }

    pub fn get_t_head(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(part(cx, this, "thead")?.map(Obj::Node))
    }

    pub fn set_t_head(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Obj>) -> R<()> {
        replace(cx, this, "thead", v)
    }

    pub fn create_t_head(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        create(cx, this, "thead")
    }

    pub fn delete_t_head(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        remove(cx, this, "thead")
    }

    pub fn get_t_foot(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(part(cx, this, "tfoot")?.map(Obj::Node))
    }

    pub fn set_t_foot(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Obj>) -> R<()> {
        replace(cx, this, "tfoot", v)
    }

    pub fn create_t_foot(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        create(cx, this, "tfoot")
    }

    pub fn delete_t_foot(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        remove(cx, this, "tfoot")
    }

    /// A new body, after the last one.
    pub fn create_t_body(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let table = this.node()?;
        let last = children(cx, table, &["tbody"]).last().copied();
        let before = last.and_then(|l| cx.dom().next_sibling(l));
        let new = make(cx, "tbody");
        put(cx, table, new, before)
    }

    pub fn insert_row(cx: &mut Cx<'_, '_, '_>, this: Obj, index: i32) -> R<Obj> {
        let table = this.node()?;
        let rows = collect(&cx.dom(), &Coll::TableRows(table));
        let before = slot_for(&rows, index)?;
        // Beside the row at that place, else at the end of the last row's section or body.
        let beside = before.or(rows.last().copied());
        let parent = match beside.and_then(|r| cx.dom().parent(r)) {
            Some(p) => p,
            None => match children(cx, table, &["tbody"]).last() {
                Some(&b) => b,
                None => {
                    let body = make(cx, "tbody");
                    put(cx, table, body, None)?;
                    body
                }
            },
        };
        let row = make(cx, "tr");
        put(cx, parent, row, before)
    }

    pub fn delete_row(cx: &mut Cx<'_, '_, '_>, this: Obj, index: i32) -> R<()> {
        let rows = collect(&cx.dom(), &Coll::TableRows(this.node()?));
        delete(cx, &rows, index)
    }
}

/// `HTMLTableSectionElement`.
pub mod html_table_section_element {
    use super::*;

    pub fn get_rows(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        let slot = Slot::Collection(Coll::SectionRows(id));
        Ok(same(cx, id, "rows", Iface::HTMLCollection, slot))
    }

    pub fn insert_row(cx: &mut Cx<'_, '_, '_>, this: Obj, index: i32) -> R<Obj> {
        let id = this.node()?;
        let before = slot_for(&children(cx, id, &["tr"]), index)?;
        let row = make(cx, "tr");
        put(cx, id, row, before)
    }

    pub fn delete_row(cx: &mut Cx<'_, '_, '_>, this: Obj, index: i32) -> R<()> {
        let rows = children(cx, this.node()?, &["tr"]);
        delete(cx, &rows, index)
    }
}

fn position(items: &[NodeId], of: NodeId) -> i32 {
    let at = items.iter().position(|&n| n == of);
    at.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)
}

/// `HTMLTableRowElement`.
pub mod html_table_row_element {
    use super::*;

    pub fn get_row_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let row = this.node()?;
        let dom = cx.dom();
        let table = std::iter::successors(dom.parent(row), |&p| dom.parent(p))
            .take(2)
            .find(|&p| dom.get(p).is_some_and(|n| n.is_html("table")));
        Ok(table.map_or(-1, |t| position(&collect(&dom, &Coll::TableRows(t)), row)))
    }

    pub fn get_section_row_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let row = this.node()?;
        let Some(parent) = cx.dom().parent(row) else {
            return Ok(-1);
        };
        if is(cx, parent, &["table"]) {
            return get_row_index(cx, this);
        }
        Ok(position(&children(cx, parent, &["tr"]), row))
    }

    pub fn get_cells(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        let slot = Slot::Collection(Coll::RowCells(id));
        Ok(same(cx, id, "cells", Iface::HTMLCollection, slot))
    }

    pub fn insert_cell(cx: &mut Cx<'_, '_, '_>, this: Obj, index: i32) -> R<Obj> {
        let id = this.node()?;
        let before = slot_for(&children(cx, id, &["td", "th"]), index)?;
        let cell = make(cx, "td");
        put(cx, id, cell, before)
    }

    pub fn delete_cell(cx: &mut Cx<'_, '_, '_>, this: Obj, index: i32) -> R<()> {
        let cells = children(cx, this.node()?, &["td", "th"]);
        delete(cx, &cells, index)
    }
}

/// `HTMLTableCellElement`.
pub mod html_table_cell_element {
    use super::*;

    pub fn get_cell_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let cell = this.node()?;
        let Some(row) = cx.dom().parent(cell).filter(|&p| is(cx, p, &["tr"])) else {
            return Ok(-1);
        };
        Ok(position(&children(cx, row, &["td", "th"]), cell))
    }
}
