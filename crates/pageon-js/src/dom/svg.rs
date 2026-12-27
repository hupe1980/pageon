//! What scripts ask of SVG elements: where a shape is, how long its outline is, what is inside.
//! The layout answers from the tree that is painted. The animated attributes (`width.baseVal`)
//! are script (see `platform.js`).

use pageon_dom::{Dom, Edge, Namespace, NodeId};
use pageon_layout::Outline;

use crate::cv::{self, Cx, Error, Obj, R, Value};
use crate::generated::{DOMPointInit, Iface};
use crate::realm::Slot;

/// A new `DOMMatrix` or `DOMPoint` of the page's realm.
fn geometry<const N: usize>(
    cx: &mut Cx<'_, '_, '_>,
    name: &str,
    numbers: [f64; N],
    list: bool,
) -> R<Value> {
    let global = cx.scope.get_current_context().global(cx.scope);
    let class = cv::get(cx, global, name)?;
    let class = v8::Local::<v8::Function>::try_from(class)
        .map_err(|_| Error::Type(format!("{name} is not a constructor")))?;
    let numbers = numbers.map(|v| v8::Number::new(cx.scope, v).into());
    let made = if list {
        let list = v8::Array::new_with_elements(cx.scope, &numbers);
        class.new_instance(cx.scope, &[list.into()])
    } else {
        class.new_instance(cx.scope, &numbers)
    };
    let made = made.ok_or(Error::Terminated)?;
    Ok(cx.keep(made.into()))
}

/// A new `DOMMatrix` from `a` to `f`.
pub(crate) fn matrix(cx: &mut Cx<'_, '_, '_>, m: [f64; 6]) -> R<Value> {
    geometry(cx, "DOMMatrix", m, true)
}

fn owner(dom: &Dom, id: NodeId) -> Option<NodeId> {
    let mut up = dom.parent(id);
    while let Some(n) = up {
        let node = dom.get(n)?;
        if node.namespace() != Some(Namespace::Svg) {
            return None;
        }
        if node.local_name() == Some("svg") {
            return Some(n);
        }
        up = dom.parent(n);
    }
    None
}

/// `SVGElement`.
pub mod svg_element {
    use super::*;

    /// The nearest `<svg>` around it.
    pub fn get_owner_svg_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let id = this.node()?;
        Ok(owner(&cx.dom(), id).map(Obj::Node))
    }

    pub fn get_viewport_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        get_owner_svg_element(cx, this)
    }
}

/// `SVGGraphicsElement`.
pub mod svg_graphics_element {
    use super::*;

    pub fn get_b_box(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        _o: crate::generated::SVGBoundingBoxOptions,
    ) -> R<Obj> {
        let _c = crate::realm::cause("getBBox");
        let id = this.node()?;
        let r = cx.realm.layout().svg_bounds(id).unwrap_or_default();
        Ok(cx.alloc(Iface::DOMRect, Slot::Rect(r)))
    }

    /// An element that is not rendered answers the identity, not `null`: Chromium has a matrix
    /// for it too, and charts invert it unasked.
    fn transform(cx: &mut Cx<'_, '_, '_>, this: Obj, screen: bool) -> R<Option<Value>> {
        let id = this.node()?;
        let m = cx.realm.layout().svg_matrix(id, screen);
        matrix(cx, m.unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])).map(Some)
    }

    pub fn get_ctm(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let _c = crate::realm::cause("getCTM");
        transform(cx, this, false)
    }

    pub fn get_screen_ctm(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let _c = crate::realm::cause("getScreenCTM");
        transform(cx, this, true)
    }
}

/// `SVGGeometryElement`.
pub mod svg_geometry_element {
    use super::*;

    /// The outline of a shape. A `<path>` has one before it is rendered: scripts make paths
    /// only to measure them.
    fn outline(cx: &mut Cx<'_, '_, '_>, id: NodeId, painted: bool) -> Option<Outline> {
        let d = cx.dom().get(id).and_then(|n| {
            let d = (n.local_name() == Some("path")).then(|| n.attr("d"));
            d.map(|d| d.unwrap_or_default().to_string())
        });
        match d {
            Some(d) if painted => {
                let shown = cx.realm.layout().svg_outline(id);
                shown.or_else(|| Outline::of_path(&d))
            }
            Some(d) => Outline::of_path(&d),
            None => cx.realm.layout().svg_outline(id),
        }
    }

    pub fn get_total_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let _c = crate::realm::cause("getTotalLength");
        let id = this.node()?;
        Ok(outline(cx, id, false).map_or(0.0, |o| f64::from(o.length() as f32)))
    }

    pub fn get_point_at_length(cx: &mut Cx<'_, '_, '_>, this: Obj, distance: f64) -> R<Value> {
        let _c = crate::realm::cause("getPointAtLength");
        let id = this.node()?;
        let at = outline(cx, id, false).and_then(|o| o.at_length(distance));
        let Some((x, y)) = at else {
            return Err(Error::dom(
                "InvalidStateError",
                "The element's path is empty.",
            ));
        };
        geometry(cx, "DOMPoint", [x, y], false)
    }

    pub fn is_point_in_fill(cx: &mut Cx<'_, '_, '_>, this: Obj, p: DOMPointInit) -> R<bool> {
        let _c = crate::realm::cause("isPointInFill");
        let id = this.node()?;
        Ok(outline(cx, id, true).is_some_and(|o| o.fills(p.x, p.y)))
    }

    pub fn is_point_in_stroke(cx: &mut Cx<'_, '_, '_>, this: Obj, p: DOMPointInit) -> R<bool> {
        let _c = crate::realm::cause("isPointInStroke");
        let id = this.node()?;
        Ok(outline(cx, id, true).is_some_and(|o| o.strokes(p.x, p.y)))
    }
}

/// `SVGSVGElement`.
pub mod svgsvg_element {
    use super::*;

    pub fn create_svg_point(cx: &mut Cx<'_, '_, '_>, _: Obj) -> R<Value> {
        geometry(cx, "DOMPoint", [], false)
    }

    pub fn create_svg_matrix(cx: &mut Cx<'_, '_, '_>, _: Obj) -> R<Value> {
        geometry(cx, "DOMMatrix", [], false)
    }

    pub fn create_svg_rect(cx: &mut Cx<'_, '_, '_>, _: Obj) -> R<Obj> {
        Ok(cx.alloc(Iface::DOMRect, Slot::Rect([0.0; 4])))
    }

    pub fn get_element_by_id(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Option<Obj>> {
        let id = this.node()?;
        let dom = cx.dom();
        let found = dom.traverse(id).find_map(|e| match e {
            Edge::Enter(n) if n != id && dom.get(n)?.attr("id") == Some(&name) => Some(n),
            _ => None,
        });
        Ok(found.map(Obj::Node))
    }
}
