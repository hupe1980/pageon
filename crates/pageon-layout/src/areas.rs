//! Image maps: the `<area>`s of a `<map>` have no boxes; they lie on the image that uses it.

use pageon_dom::{Dom, Edge, NodeId};

use crate::{Layout, Rect, boxes};

/// An area on the first image that uses its map.
pub(crate) struct Area {
    id: NodeId,
    image: NodeId,
    shape: Shape,
}

/// A shape in CSS px from the image's content box.
enum Shape {
    /// The whole image.
    Default,
    Rect([f32; 4]),
    Circle {
        x: f32,
        y: f32,
        r: f32,
    },
    Polygon(Vec<(f32, f32)>),
}

impl Shape {
    /// `None` for coordinates that make no shape.
    fn of(kind: Option<&str>, coords: Option<&str>) -> Option<Self> {
        let c: Vec<f32> = coords
            .unwrap_or_default()
            .split(|c: char| c == ',' || c == ';' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .unwrap_or(0.0)
            })
            .collect();
        let kind = kind.unwrap_or("rect").trim().to_ascii_lowercase();
        match kind.as_str() {
            "default" => Some(Self::Default),
            "circle" | "circ" => match c[..] {
                [x, y, r, ..] if r > 0.0 => Some(Self::Circle { x, y, r }),
                _ => None,
            },
            "poly" | "polygon" => {
                let points: Vec<_> = c.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).collect();
                (points.len() >= 3).then_some(Self::Polygon(points))
            }
            _ => match c[..] {
                [a, b, c, d, ..] => Some(Self::Rect([a.min(c), b.min(d), a.max(c), b.max(d)])),
                _ => None,
            },
        }
    }

    /// Left, top, right and bottom on an image of this size.
    fn bounds(&self, (width, height): (f32, f32)) -> [f32; 4] {
        let [l, t, r, b] = match self {
            Self::Default => [0.0, 0.0, width, height],
            Self::Rect(r) => *r,
            Self::Circle { x, y, r } => [x - r, y - r, x + r, y + r],
            Self::Polygon(points) => {
                let start = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                points.iter().fold(start, |[l, t, r, b], &(x, y)| {
                    [l.min(x), t.min(y), r.max(x), b.max(y)]
                })
            }
        };
        [l.max(0.0), t.max(0.0), r.min(width), b.min(height)]
    }

    fn holds(&self, x: f32, y: f32) -> bool {
        match self {
            Self::Default => true,
            Self::Rect([l, t, r, b]) => (*l..*r).contains(&x) && (*t..*b).contains(&y),
            Self::Circle { x: cx, y: cy, r } => (x - cx).hypot(y - cy) <= *r,
            Self::Polygon(points) => {
                let last = points.last().copied();
                let before = last.into_iter().chain(points.iter().copied());
                let crossed = before.zip(points).filter(|&((ax, ay), &(bx, by))| {
                    (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax
                });
                crossed.count() % 2 == 1
            }
        }
    }
}

/// The areas of the image maps in use, in tree order.
pub(crate) fn find(dom: &Dom) -> Vec<Area> {
    let elements = || {
        dom.traverse(dom.root()).filter_map(|e| match e {
            Edge::Enter(id) => dom.get(id).map(|n| (id, n)),
            Edge::Leave(_) => None,
        })
    };
    let mut images = foldhash::HashMap::<&str, NodeId>::default();
    for (id, n) in elements().filter(|(_, n)| n.is_html("img")) {
        if let Some(name) = n.attr("usemap").and_then(|u| u.trim().strip_prefix('#')) {
            images.entry(name).or_insert(id);
        }
    }
    let mut out = Vec::new();
    for (map, n) in elements().filter(|(_, n)| n.is_html("map")) {
        let named = n.attr("name").and_then(|m| images.remove(m));
        let Some(image) = named.or_else(|| n.attr("id").and_then(|m| images.remove(m))) else {
            continue;
        };
        out.extend(dom.traverse(map).filter_map(|e| {
            let Edge::Enter(id) = e else { return None };
            let n = dom.get(id).filter(|n| n.is_html("area"))?;
            let shape = Shape::of(n.attr("shape"), n.attr("coords"))?;
            Some(Area { id, image, shape })
        }));
    }
    out
}

impl Layout {
    fn area(&self, id: NodeId) -> Option<&Area> {
        self.areas.iter().find(|a| a.id == id)
    }

    /// The image an `<area>` lies on; another element itself.
    pub fn on_image(&self, id: NodeId) -> NodeId {
        self.area(id).map_or(id, |a| a.image)
    }

    /// The content box of an image in the document.
    fn image_box(&self, image: NodeId) -> Option<Rect> {
        let r = self.box_of(image)?;
        let own = boxes::content_box(&self.tree[self.tree.by_dom.get(image)?]);
        Some(Rect {
            x: r.x + own.x0 as f32,
            y: r.y + own.y0 as f32,
            width: own.width() as f32,
            height: own.height() as f32,
        })
    }

    /// The box of an area in the document.
    pub(crate) fn area_box(&self, id: NodeId) -> Option<Rect> {
        let area = self.area(id)?;
        let at = self.image_box(area.image)?;
        let [l, t, r, b] = area.shape.bounds((at.width, at.height));
        Some(Rect {
            x: at.x + l,
            y: at.y + t,
            width: (r - l).max(0.0),
            height: (b - t).max(0.0),
        })
    }

    /// The area of `image` at a point of the document.
    pub(crate) fn area_at(&self, image: NodeId, x: f32, y: f32) -> Option<NodeId> {
        let mut own = self.areas.iter().filter(|a| a.image == image).peekable();
        own.peek()?;
        let at = self.image_box(image)?;
        own.find(|a| a.shape.holds(x - at.x, y - at.y))
            .map(|a| a.id)
    }
}
