//! Draws parsed SVGs into the page's scene, as shapes at the resolution of the output.
//!
//! Layers and clips go to the rasterizer. What it cannot do (luminance masks, filters, and the
//! tiles of patterns) is drawn to bitmaps of the visible part first; a [`Picture`] counts what
//! they cost, so that an SVG cannot make a page's painter hold or do more than a fixed amount.
//!
//! Adapted from anyrender_svg (`src/render.rs`, `src/util.rs`; MIT OR Apache-2.0).

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use anyrender::{AntiAliasing, ImageRenderer as _, MaskMode, Paint, PaintScene};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use foldhash::HashMap;
use kurbo::{Affine, BezPath, Rect, Stroke};
use peniko::color::{ColorSpaceTag, DynamicColor};
use peniko::{
    BlendMode, Color, ColorStop, Compose, Extend, Fill, Gradient, ImageBrush, ImageData,
    ImageQuality, InterpolationAlphaSpace, Mix,
};
use usvg::filter::Filter;
use usvg::tiny_skia_path::PathSegment;
use usvg::{Group, Node};

use crate::images::{Decoded, MAX_SIDE};
use crate::near::Near;

/// Bytes of bitmaps the SVGs of one picture may cost, filters counted by their work.
const MAX_BITMAPS: f64 = (256 << 20) as f64;
/// Nodes drawn for one picture: masks and clips that use each other grow without a bound.
const MAX_NODES: usize = 2_000_000;
/// What a layer costs, in nodes.
const LAYER: usize = 50;
/// How far outside the picture a filter still sees its source, in pixels.
const FILTER_REACH: f64 = 1000.0;
/// Pixels of a pattern's tile.
const MAX_TILE: f64 = 4096.0 * 4096.0;
/// A layer with this opacity is kept apart from what is below, one with 1.0 is not.
const ALMOST_OPAQUE: f32 = 1.0 - f32::EPSILON;

/// One painted picture, for all SVGs on it.
pub(crate) struct Picture {
    size: (u32, u32),
    /// Pixels of the output per unit of the scene.
    scale: f64,
    spent: Cell<f64>,
    nodes: Cell<usize>,
    /// Parts of the current SVG left out.
    parts: Cell<usize>,
    lost: Cell<usize>,
    /// Pattern tiles, nested images and repeated SVGs, by address and size. All live as long as
    /// the boxes that are painted.
    bitmaps: RefCell<HashMap<(usize, u32, u32), Option<ImageData>>>,
}

impl Picture {
    pub(crate) fn new(size: (u32, u32), scale: f64) -> Self {
        Self {
            size,
            scale,
            spent: Cell::new(0.0),
            nodes: Cell::new(0),
            parts: Cell::new(0),
            lost: Cell::new(0),
            bitmaps: RefCell::default(),
        }
    }

    /// SVGs of which something was left out.
    pub(crate) fn lost(&self) -> usize {
        self.lost.get()
    }

    /// Counts an SVG that could not be drawn at all.
    pub(crate) fn lose(&self) {
        self.lost.set(self.lost.get() + 1);
    }

    fn whole(&self) -> Rect {
        Rect::new(0.0, 0.0, f64::from(self.size.0), f64::from(self.size.1))
    }

    /// Whether any of an area is on the picture.
    pub(crate) fn sees(&self, t: Affine, area: Rect) -> bool {
        overlap(t.transform_rect_bbox(area), self.whole())
    }

    /// Ends an SVG, which counts when parts of it are missing.
    fn close(&self) {
        if self.parts.get() > 0 {
            self.lose();
        }
    }

    /// Whether there is room for a bitmap whose making costs `work` times its size.
    fn take(&self, (width, height): (u32, u32), work: f64) -> bool {
        let spent = self.spent.get() + f64::from(width) * f64::from(height) * 4.0 * work;
        let fits = spent <= MAX_BITMAPS;
        if fits {
            self.spent.set(spent);
        } else {
            self.leave_out();
        }
        fits
    }

    /// The box of a node. Finding it out panics for some strokes with the largest numbers.
    fn measured<T>(&self, find: impl FnOnce() -> Option<T>) -> Option<T> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(find)).unwrap_or_else(|_| {
            self.leave_out();
            None
        })
    }

    fn leave_out(&self) {
        self.parts.set(self.parts.get() + 1);
    }

    fn kept(
        &self,
        key: (usize, u32, u32),
        make: impl FnOnce() -> Option<ImageData>,
    ) -> Option<ImageData> {
        if let Some(found) = self.bitmaps.borrow().get(&key) {
            return found.clone();
        }
        let made = make();
        self.bitmaps.borrow_mut().insert(key, made.clone());
        made
    }

    /// Draws an SVG; `t` maps its units to the scene, and `area` (in the scene, turned by
    /// `area_t`) is all it may cover.
    pub(crate) fn draw(
        &self,
        scene: &mut impl PaintScene,
        tree: &usvg::Tree,
        t: Affine,
        area_t: Affine,
        area: Rect,
    ) {
        if !self.sees(area_t, area) {
            return;
        }
        self.parts.set(0);
        let Some(bounds) = self.measured(|| tree.root().layer_bounding_box()) else {
            return self.close();
        };
        // Where the drawing is, seen from the area.
        let on_area = (area_t.inverse() * t).transform_rect_bbox(rect(bounds));
        let clip = !area.inflate(0.01, 0.01).contains_rect(on_area);
        if clip {
            scene.push_clip_layer(Fill::NonZero, area_t, &area);
        }
        let mut walker = Walker {
            scene,
            picture: self,
            scale: self.scale,
            visible: self.whole(),
        };
        walker.children(tree.root(), t);
        if clip {
            scene.pop_layer();
        }
        self.close();
    }

    /// An SVG as a picture of `width`×`height` scene units, in pixels of the output.
    pub(crate) fn tile(&self, tree: &usvg::Tree, width: f64, height: f64) -> Option<ImageData> {
        let (w, h) = tile_size(width * self.scale, height * self.scale)?;
        self.parts.set(0);
        let made = self.kept((std::ptr::from_ref(tree).addr(), w, h), || {
            self.take((w, h), 2.0).then(|| {
                let size = tree.size();
                let t = Affine::scale_non_uniform(
                    f64::from(w) / f64::from(size.width()),
                    f64::from(h) / f64::from(size.height()),
                );
                self.bitmap((w, h), |walker| walker.children(tree.root(), t))
            })
        });
        self.close();
        made
    }

    /// Draws something to a bitmap of its own.
    fn bitmap(
        &self,
        size: (u32, u32),
        draw: impl FnOnce(&mut Walker<'_, Near<'_, anyrender_vello_cpu::VelloCpuScenePainter>>),
    ) -> ImageData {
        let mut data = Vec::new();
        VelloCpuImageRenderer::new(size.0, size.1).render_to_vec(
            |scene| {
                draw(&mut Walker {
                    scene: &mut Near::new(scene, size),
                    picture: self,
                    scale: 1.0,
                    visible: Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
                });
            },
            &mut data,
        );
        premultiplied(size, data)
    }
}

/// An SVG drawn to `width`×`height` pixels (premultiplied RGBA).
pub(crate) fn raster(tree: &usvg::Tree, width: u32, height: u32) -> Option<Vec<u8>> {
    let picture = Picture::new((width, height), 1.0);
    let image = picture.tile(tree, f64::from(width), f64::from(height))?;
    Some(image.data.data().to_vec())
}

fn premultiplied((width, height): (u32, u32), data: Vec<u8>) -> ImageData {
    let alpha = peniko::ImageAlphaType::AlphaPremultiplied;
    crate::images::pixels(width, height, data, alpha)
}

/// Whole pixels for a tile of that size, fewer for one that is too big.
fn tile_size(width: f64, height: f64) -> Option<(u32, u32)> {
    let (w, h) = (width.round().max(1.0), height.round().max(1.0));
    let k = (f64::from(MAX_SIDE) / w.max(h))
        .min((MAX_TILE / (w * h)).sqrt())
        .min(1.0);
    (width > 0.0 && height > 0.0 && w.is_finite() && h.is_finite())
        .then(|| (((w * k) as u32).max(1), ((h * k) as u32).max(1)))
}

/// Whether two areas meet; an area that is no number meets none.
fn overlap(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

/// Draws the nodes of a tree. All transforms map a node's units to the scene.
struct Walker<'a, S> {
    scene: &'a mut S,
    picture: &'a Picture,
    /// Pixels per unit of the scene.
    scale: f64,
    /// The part of the scene that is seen.
    visible: Rect,
}

impl<S: PaintScene> Walker<'_, S> {
    fn children(&mut self, group: &Group, t: Affine) {
        for node in group.children() {
            self.node(node, t);
        }
    }

    /// Counts work; false when there was too much of it.
    fn count(&self, nodes: usize) -> bool {
        let before = self.picture.nodes.get();
        let total = before + nodes;
        if total > MAX_NODES {
            self.picture.leave_out();
            return false;
        }
        self.picture.nodes.set(total);
        true
    }

    fn sees(&self, t: Affine, b: Rect) -> bool {
        overlap(
            t.transform_rect_bbox(b),
            self.visible.inflate(2.0 / self.scale, 2.0 / self.scale),
        )
    }

    fn node(&mut self, node: &Node, t: Affine) {
        if !self.count(1) {
            return;
        }
        match node {
            Node::Group(g) => self.group(g, t),
            Node::Path(path) => {
                let b = self.picture.measured(|| path.stroke_bounding_box());
                if path.is_visible() && b.is_some_and(|b| self.sees(t, bounds(b))) {
                    self.path(path, t);
                }
            }
            Node::Image(image) => {
                if image.is_visible() && self.sees(t, bounds(image.bounding_box())) {
                    self.image(image, t);
                }
            }
            Node::Text(text) => {
                let glyphs = text.flattened();
                self.children(glyphs, t * affine(glyphs.transform()));
            }
        }
    }

    fn group(&mut self, g: &Group, t: Affine) {
        let t = t * affine(g.transform());
        // A group without this box has nothing to draw.
        let Some(b) = self.picture.measured(|| g.layer_bounding_box()) else {
            return;
        };
        if !self.sees(t, rect(b)) {
            return;
        }
        let blend = blend_mode(g.blend_mode());
        let alone = g.isolate()
            || g.clip_path().is_some()
            || g.mask().is_some()
            || g.opacity().get() < 1.0
            || blend != BlendMode::default();
        if !alone {
            return self.content(g, t);
        }
        if !self.count(LAYER) {
            return;
        }
        // Two pixels more, for the soft edges; what is not seen does not count.
        let margin = 2.0 / self.scale;
        let area = t
            .transform_rect_bbox(rect(b))
            .inflate(margin, margin)
            .intersect(self.visible.inflate(margin, margin));
        let shape = g.clip_path().and_then(single_shape);
        let cut_after = g.clip_path().filter(|_| shape.is_none());
        let opacity = if g.mask().is_some() || cut_after.is_some() {
            g.opacity().get().min(ALMOST_OPAQUE)
        } else {
            g.opacity().get()
        };
        match shape {
            Some((path, own)) => self.scene.push_layer(
                clip_rule(path),
                blend,
                opacity,
                t * own,
                &outline(path),
                None,
                None,
            ),
            None => self.scene.push_layer(
                Fill::NonZero,
                blend,
                opacity,
                Affine::IDENTITY,
                &area,
                None,
                None,
            ),
        }
        self.content(g, t);
        for mask in std::iter::successors(g.mask(), |m| m.mask()) {
            self.mask(mask, t);
        }
        if let Some(clip) = cut_after {
            self.clip(clip, t, area);
        }
        self.scene.pop_layer();
    }

    fn content(&mut self, g: &Group, t: Affine) {
        if g.filters().is_empty() {
            self.children(g, t);
        } else {
            self.filtered(g, t);
        }
    }

    /// Cuts what the layer holds to a clip path of several shapes.
    fn clip(&mut self, clip: &usvg::ClipPath, t: Affine, area: Rect) {
        // Its own clip path is in the same units and cuts as well.
        for clip in std::iter::successors(Some(clip), |c| c.clip_path()) {
            if !self.count(LAYER) {
                return;
            }
            let one = Affine::IDENTITY;
            self.scene
                .push_mask_layer(Fill::NonZero, MaskMode::Alpha, one, &area);
            self.clip_shapes(clip.root(), t * affine(clip.transform()), area);
            self.scene.pop_layer();
        }
    }

    fn clip_shapes(&mut self, group: &Group, t: Affine, area: Rect) {
        for node in group.children() {
            if !self.count(1) {
                return;
            }
            match node {
                Node::Path(path) if path.is_visible() => {
                    let (rule, aa) = (clip_rule(path), smooth(path));
                    self.scene
                        .fill(rule, t, Color::BLACK, None, &outline(path), aa);
                }
                Node::Group(g) => {
                    let t = t * affine(g.transform());
                    match g.clip_path() {
                        Some(clip) if self.count(LAYER) => {
                            self.scene.push_layer(
                                Fill::NonZero,
                                BlendMode::default(),
                                ALMOST_OPAQUE,
                                Affine::IDENTITY,
                                &area,
                                None,
                                None,
                            );
                            self.clip_shapes(g, t, area);
                            self.clip(clip, t, area);
                            self.scene.pop_layer();
                        }
                        Some(_) => {}
                        None => self.clip_shapes(g, t, area),
                    }
                }
                Node::Text(text) => {
                    let glyphs = text.flattened();
                    self.clip_shapes(glyphs, t * affine(glyphs.transform()), area);
                }
                Node::Path(_) | Node::Image(_) => {}
            }
        }
    }

    /// Lets through of what the layer holds what the mask does.
    fn mask(&mut self, mask: &usvg::Mask, t: Affine) {
        let area = rect(mask.rect());
        let one = Affine::IDENTITY;
        if mask.kind() == usvg::MaskType::Alpha || is_white(mask.root()) {
            self.scene
                .push_mask_layer(Fill::NonZero, MaskMode::Alpha, t, &area);
            self.children(mask.root(), t);
            self.scene.pop_layer();
            return;
        }
        // Drawn on the pixels of the output, then its brightness becomes its alpha.
        let on_pixels = Affine::scale(self.scale);
        let pixels = (on_pixels * t)
            .transform_rect_bbox(area)
            .intersect(on_pixels.transform_rect_bbox(self.visible))
            .expand();
        let size = (pixels.width() as u32, pixels.height() as u32);
        let image = (size.0 > 0 && size.1 > 0 && self.picture.take(size, 2.0)).then(|| {
            let t = Affine::translate(-pixels.origin().to_vec2()) * on_pixels * t;
            let image = self.picture.bitmap(size, |walker| {
                walker.scene.push_clip_layer(Fill::NonZero, t, &area);
                walker.children(mask.root(), t);
                walker.scene.pop_layer();
            });
            let linear = mask.color_interpolation() == usvg::ColorInterpolation::LinearRGB;
            premultiplied(size, brightness(image.data.data(), linear))
        });
        let back = on_pixels.inverse();
        let seen = back.transform_rect_bbox(pixels);
        self.scene
            .push_mask_layer(Fill::NonZero, MaskMode::Alpha, one, &seen);
        if let Some(image) = image {
            let t = back * Affine::translate(pixels.origin().to_vec2());
            self.scene
                .draw_image(brush(image, ImageQuality::Low).as_ref(), t);
        }
        self.scene.pop_layer();
    }

    /// Draws a group to a bitmap of the filters' area, applies them, and draws that.
    fn filtered(&mut self, g: &Group, t: Affine) {
        let Some(region) = g.filters_bounding_box().map(rect) else {
            return;
        };
        // Filters work along the axes of the group: on the pixels of the output when it is
        // upright, else on a grid of its own.
        let on_output = Affine::scale(self.scale) * t;
        let [a, b, c, d, ..] = on_output.as_coeffs();
        let grid = if b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0 {
            on_output
        } else {
            Affine::scale_non_uniform(a.hypot(b), c.hypot(d))
        };
        let to_output = on_output * grid.inverse();
        let seen = Affine::scale(self.scale)
            .transform_rect_bbox(self.visible)
            .inflate(FILTER_REACH, FILTER_REACH);
        let pixels = grid
            .transform_rect_bbox(region)
            .intersect(to_output.inverse().transform_rect_bbox(seen))
            .expand();
        let size = (pixels.width() as u32, pixels.height() as u32);
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let work: f64 = g.filters().iter().map(|f| work(f)).sum();
        if !self.picture.take(size, 2.0 + work) {
            return;
        }
        let grid = Affine::translate(-pixels.origin().to_vec2()) * grid;
        let source = self.picture.bitmap(size, |walker| walker.children(g, grid));
        let mut data = source.data.data().to_vec();
        drop(source);
        for filter in g.filters() {
            self.picture.filter(filter, &mut data, size, grid);
        }
        let quality = if to_output == Affine::IDENTITY {
            ImageQuality::Low
        } else {
            ImageQuality::Medium
        };
        let t = Affine::scale(1.0 / self.scale)
            * to_output
            * Affine::translate(pixels.origin().to_vec2());
        self.scene
            .draw_image(brush(premultiplied(size, data), quality).as_ref(), t);
    }

    fn path(&mut self, path: &usvg::Path, t: Affine) {
        let shape = outline(path);
        let strokes_first = path.paint_order() == usvg::PaintOrder::StrokeAndFill;
        for stroke in [strokes_first, !strokes_first] {
            if stroke {
                let Some(s) = path.stroke() else { continue };
                if let Some((paint, own)) = self.paint(s.paint(), s.opacity(), t) {
                    let paint = paint.as_ref();
                    self.scene
                        .stroke(&pen(s), t, paint, Some(own), &shape, smooth(path));
                }
            } else {
                let Some(f) = path.fill() else { continue };
                if let Some((paint, own)) = self.paint(f.paint(), f.opacity(), t) {
                    let (rule, paint) = (fill_rule(f.rule()), paint.as_ref());
                    self.scene
                        .fill(rule, t, paint, Some(own), &shape, smooth(path));
                }
            }
        }
    }

    fn image(&mut self, image: &usvg::Image, t: Affine) {
        let bytes = match image.kind() {
            usvg::ImageKind::SVG(tree) => return self.children(tree.root(), t),
            usvg::ImageKind::JPEG(b)
            | usvg::ImageKind::PNG(b)
            | usvg::ImageKind::GIF(b)
            | usvg::ImageKind::WEBP(b) => b,
        };
        let key = (Arc::as_ptr(bytes).addr(), 0, 0);
        let found = self.picture.kept(key, || {
            let Decoded::Raster(image) = crate::images::decode(bytes) else {
                self.picture.leave_out();
                return None;
            };
            let size = (image.width, image.height);
            self.picture.take(size, 2.0).then_some(image)
        });
        let Some(data) = found else { return };
        let quality = match image.rendering_mode() {
            usvg::ImageRendering::OptimizeSpeed
            | usvg::ImageRendering::CrispEdges
            | usvg::ImageRendering::Pixelated => ImageQuality::Low,
            usvg::ImageRendering::OptimizeQuality
            | usvg::ImageRendering::HighQuality
            | usvg::ImageRendering::Smooth => ImageQuality::Medium,
        };
        let t = t * Affine::scale_non_uniform(
            f64::from(image.size().width()) / f64::from(data.width),
            f64::from(image.size().height()) / f64::from(data.height),
        );
        self.scene.draw_image(brush(data, quality).as_ref(), t);
    }

    /// The paint and what maps its units to those of the shape.
    fn paint(
        &self,
        paint: &usvg::Paint,
        opacity: usvg::Opacity,
        t: Affine,
    ) -> Option<(Paint, Affine)> {
        Some(match paint {
            usvg::Paint::Color(c) => (Paint::Solid(color(*c, opacity)), Affine::IDENTITY),
            usvg::Paint::LinearGradient(g) => {
                let (from, to) = ((g.x1(), g.y1()), (g.x2(), g.y2()));
                let line = Gradient::new_linear(point(from), point(to));
                (gradient(line, g, opacity), affine(g.transform()))
            }
            usvg::Paint::RadialGradient(g) => {
                let circles = Gradient::new_two_point_radial(
                    point((g.fx(), g.fy())),
                    g.fr().get(),
                    point((g.cx(), g.cy())),
                    g.r().get(),
                );
                (gradient(circles, g, opacity), affine(g.transform()))
            }
            usvg::Paint::Pattern(p) => {
                let area = rect(p.rect());
                let own = affine(p.transform()) * Affine::translate(area.origin().to_vec2());
                let [a, b, c, d, ..] = (Affine::scale(self.scale) * t * own).as_coeffs();
                let size = tile_size(area.width() * a.hypot(b), area.height() * c.hypot(d))?;
                let scale = Affine::scale_non_uniform(
                    f64::from(size.0) / area.width(),
                    f64::from(size.1) / area.height(),
                );
                let key = (Arc::as_ptr(p).addr(), size.0, size.1);
                let picture = self.picture;
                let tile = picture.kept(key, || {
                    picture
                        .take(size, 2.0)
                        .then(|| picture.bitmap(size, |walker| walker.children(p.root(), scale)))
                })?;
                let brush = brush(tile, ImageQuality::Medium)
                    .with_extend(Extend::Repeat)
                    .with_alpha(opacity.get());
                (Paint::Image(brush), own * scale.inverse())
            }
        })
    }
}

impl Picture {
    /// Applies a filter to a bitmap; `t` maps its units to the pixels.
    fn filter(&self, filter: &Filter, data: &mut [u8], size: (u32, u32), t: Affine) {
        let [sx, _, _, sy, tx, ty] = t.as_coeffs().map(|v| v as f32);
        filtra::apply(
            filter,
            filtra::cpu::PixmapMut::from_data(data, size.0, size.1),
            &mut filtra::cpu::BufferPool::new(0),
            filtra::Transform::new(sx, sy, tx, ty),
            |root: &Group, part, pixels, out| {
                // An `<feImage>`, whose content starts at its part of the filter's area.
                let t = Affine::new([
                    f64::from(sx),
                    0.0,
                    0.0,
                    f64::from(sy),
                    f64::from(part.x * sx + tx) - f64::from(pixels.x0),
                    f64::from(part.y * sy + ty) - f64::from(pixels.y0),
                ]);
                let size = (pixels.width(), pixels.height());
                if size.0 > 0 && size.1 > 0 && self.take(size, 1.0) {
                    let image = self.bitmap(size, |walker| walker.children(root, t));
                    out.copy_from_slice(image.data.data());
                }
            },
        );
    }
}

/// What a filter costs, in passes over the bitmap.
fn work(filter: &Filter) -> f64 {
    use filtra::types::Primitive as P;
    filter
        .nodes()
        .iter()
        .map(|n| match &n.primitive {
            P::ConvolveMatrix(m) => 1.0 + f64::from(m.order_x) * f64::from(m.order_y) / 4.0,
            P::Turbulence(t) => 4.0 * f64::from(t.num_octaves.clamp(1, 9)),
            P::GaussianBlur(_) | P::DropShadow(_) | P::Morphology(_) => 3.0,
            _ => 1.0,
        })
        .sum()
}

/// Whether all a mask draws is white: then its brightness is its alpha.
fn is_white(group: &Group) -> bool {
    let white = |p: &usvg::Paint| matches!(p, usvg::Paint::Color(c) if *c == usvg::Color::white());
    group.filters().is_empty()
        && group.blend_mode() == usvg::BlendMode::Normal
        && group.children().iter().all(|node| match node {
            Node::Group(g) => is_white(g),
            Node::Path(p) => {
                p.fill().is_none_or(|f| white(f.paint()))
                    && p.stroke().is_none_or(|s| white(s.paint()))
            }
            Node::Text(t) => is_white(t.flattened()),
            Node::Image(_) => false,
        })
}

/// A bitmap whose alpha is the brightness of the given one (premultiplied RGBA).
fn brightness(rgba: &[u8], linear: bool) -> Vec<u8> {
    let table: Option<Vec<f32>> = linear.then(|| {
        (0..=255_u8)
            .map(|v| {
                let v = f32::from(v) / 255.0;
                let v = if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
                v * 255.0
            })
            .collect()
    });
    let mut out = Vec::with_capacity(rgba.len());
    for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
        let part = |c: u8| match &table {
            Some(table) if a > 0 => {
                let opaque = (u32::from(c) * 255 / u32::from(a)).min(255);
                table[opaque as usize] * f32::from(a) / 255.0
            }
            _ => f32::from(c),
        };
        let sum = 0.2125 * part(r) + 0.7154 * part(g) + 0.0721 * part(b);
        out.extend_from_slice(&[0, 0, 0, (sum + 0.5) as u8]);
    }
    out
}

/// The only visible shape of a clip path without further clip paths, and what maps its units
/// to those of the clipped group: the rasterizer clips with it directly.
fn single_shape(clip: &usvg::ClipPath) -> Option<(&usvg::Path, Affine)> {
    /// More than one shape, or one that is clipped itself.
    struct Many;
    fn find(group: &Group, t: Affine) -> Result<Option<(&usvg::Path, Affine)>, Many> {
        let mut shape = None;
        for node in group.children() {
            let found = match node {
                Node::Path(p) => p.is_visible().then_some((&**p, t)),
                Node::Group(g) if g.clip_path().is_some() => return Err(Many),
                Node::Group(g) => find(g, t * affine(g.transform()))?,
                Node::Text(text) => {
                    let glyphs = text.flattened();
                    find(glyphs, t * affine(glyphs.transform()))?
                }
                Node::Image(_) => None,
            };
            if found.is_some() && std::mem::replace(&mut shape, found).is_some() {
                return Err(Many);
            }
        }
        Ok(shape)
    }
    if clip.clip_path().is_some() {
        return None;
    }
    find(clip.root(), affine(clip.transform()))
        .ok()
        .flatten()
        .filter(|(path, _)| smooth(path).is_enabled())
}

fn clip_rule(path: &usvg::Path) -> Fill {
    path.fill().map_or(Fill::NonZero, |f| fill_rule(f.rule()))
}

fn fill_rule(rule: usvg::FillRule) -> Fill {
    match rule {
        usvg::FillRule::NonZero => Fill::NonZero,
        usvg::FillRule::EvenOdd => Fill::EvenOdd,
    }
}

fn smooth(path: &usvg::Path) -> AntiAliasing {
    if path.rendering_mode().use_shape_antialiasing() {
        AntiAliasing::Enabled
    } else {
        AntiAliasing::Disabled
    }
}

pub(crate) fn affine(t: usvg::Transform) -> Affine {
    Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from))
}

fn point((x, y): (f32, f32)) -> kurbo::Point {
    kurbo::Point::new(f64::from(x), f64::from(y))
}

fn rect(r: usvg::NonZeroRect) -> Rect {
    bounds(r.to_rect())
}

pub(crate) fn bounds(r: usvg::Rect) -> Rect {
    let (from, to) = (point((r.left(), r.top())), point((r.right(), r.bottom())));
    Rect::from_points(from, to)
}

fn brush(image: ImageData, quality: ImageQuality) -> ImageBrush {
    ImageBrush::new(image).with_quality(quality)
}

fn color(c: usvg::Color, opacity: usvg::Opacity) -> Color {
    Color::from_rgba8(c.red, c.green, c.blue, opacity.to_u8())
}

fn gradient(shape: Gradient, g: &usvg::BaseGradient, opacity: usvg::Opacity) -> Paint {
    let stops: Vec<ColorStop> = g
        .stops()
        .iter()
        .map(|s| ColorStop {
            offset: s.offset().get(),
            color: DynamicColor::from_alpha_color(color(s.color(), s.opacity() * opacity)),
        })
        .collect();
    let space = match g.color_interpolation() {
        usvg::ColorInterpolation::SRGB => ColorSpaceTag::Srgb,
        usvg::ColorInterpolation::LinearRGB => ColorSpaceTag::LinearSrgb,
    };
    Paint::Gradient(
        shape
            .with_stops(stops.as_slice())
            .with_extend(match g.spread_method() {
                usvg::SpreadMethod::Pad => Extend::Pad,
                usvg::SpreadMethod::Reflect => Extend::Reflect,
                usvg::SpreadMethod::Repeat => Extend::Repeat,
            })
            .with_interpolation_cs(space)
            .with_interpolation_alpha_space(InterpolationAlphaSpace::Unpremultiplied),
    )
}

pub(crate) fn pen(s: &usvg::Stroke) -> Stroke {
    let pen = Stroke::new(f64::from(s.width().get()))
        .with_caps(match s.linecap() {
            usvg::LineCap::Butt => kurbo::Cap::Butt,
            usvg::LineCap::Round => kurbo::Cap::Round,
            usvg::LineCap::Square => kurbo::Cap::Square,
        })
        .with_join(match s.linejoin() {
            usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => kurbo::Join::Miter,
            usvg::LineJoin::Round => kurbo::Join::Round,
            usvg::LineJoin::Bevel => kurbo::Join::Bevel,
        })
        .with_miter_limit(f64::from(s.miterlimit().get()));
    match s.dasharray() {
        Some(dashes) => pen.with_dashes(
            f64::from(s.dashoffset()),
            dashes.iter().map(|d| f64::from(*d)),
        ),
        None => pen,
    }
}

fn blend_mode(mode: usvg::BlendMode) -> BlendMode {
    use usvg::BlendMode as B;
    let mix = match mode {
        B::PlusLighter => return BlendMode::new(Mix::Normal, Compose::PlusLighter),
        B::Normal => Mix::Normal,
        B::Multiply => Mix::Multiply,
        B::Screen => Mix::Screen,
        B::Overlay => Mix::Overlay,
        B::Darken => Mix::Darken,
        B::Lighten => Mix::Lighten,
        B::ColorDodge => Mix::ColorDodge,
        B::ColorBurn => Mix::ColorBurn,
        B::HardLight => Mix::HardLight,
        B::SoftLight => Mix::SoftLight,
        B::Difference => Mix::Difference,
        B::Exclusion => Mix::Exclusion,
        B::Hue => Mix::Hue,
        B::Saturation => Mix::Saturation,
        B::Color => Mix::Color,
        B::Luminosity => Mix::Luminosity,
    };
    BlendMode::new(mix, Compose::SrcOver)
}

/// The path as the rasterizer takes it. After a part is closed, the next starts where that one
/// did, which has to be said.
pub(crate) fn outline(path: &usvg::Path) -> BezPath {
    let mut out = BezPath::with_capacity(path.data().len());
    let (mut closed, mut start) = (false, kurbo::Point::ZERO);
    for segment in path.data().segments() {
        if closed && !matches!(segment, PathSegment::MoveTo(_) | PathSegment::Close) {
            out.move_to(start);
        }
        closed = false;
        let p = |p: usvg::tiny_skia_path::Point| point((p.x, p.y));
        match segment {
            PathSegment::MoveTo(a) => {
                start = p(a);
                out.move_to(start);
            }
            PathSegment::LineTo(a) => out.line_to(p(a)),
            PathSegment::QuadTo(a, b) => out.quad_to(p(a), p(b)),
            PathSegment::CubicTo(a, b, c) => out.curve_to(p(a), p(b), p(c)),
            PathSegment::Close => {
                out.close_path();
                closed = true;
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)] // the time limits
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// An SVG of 40×40 units on 40×40 pixels, and whether it was drawn in full.
    fn draw(content: &str) -> (impl Fn(u32, u32) -> [u8; 4] + use<>, bool) {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">{content}</svg>"#
        );
        let tree = crate::images::parse_svg(svg.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        let picture = Picture::new((40, 40), 1.0);
        let mut out = Vec::new();
        VelloCpuImageRenderer::new(40, 40).render_to_vec(
            |scene| {
                let (one, area) = (Affine::IDENTITY, Rect::new(0.0, 0.0, 40.0, 40.0));
                picture.draw(&mut Near::new(scene, (40, 40)), &tree, one, one, area);
            },
            &mut out,
        );
        let at = move |x: u32, y: u32| {
            let i = ((y * 40 + x) * 4) as usize;
            [out[i], out[i + 1], out[i + 2], out[i + 3]]
        };
        (at, picture.lost() == 0)
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const NONE: [u8; 4] = [0; 4];

    #[test]
    fn masks_take_brightness_or_alpha() {
        for (attributes, shapes, want) in [
            // Half as bright, all opaque.
            ("", r##"<path d="M0 0h20v40H0z" fill="#808080"/>"##, 128),
            (
                r#"style="mask-type:alpha""#,
                r##"<path d="M0 0h20v40H0z" fill="#808080"/>"##,
                255,
            ),
            // White: brightness is alpha.
            (
                "",
                r##"<path d="M0 0h20v40H0z" fill="#fff" opacity=".5"/>"##,
                128,
            ),
            (
                r#"color-interpolation="linearRGB""#,
                r##"<path d="M0 0h20v40H0z" fill="#808080"/>"##,
                55,
            ),
        ] {
            let (at, whole) = draw(&format!(
                r#"<mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40" {attributes}>{shapes}</mask>
                <rect width="40" height="40" fill="red" mask="url(#m)"/>"#
            ));
            assert!(whole);
            assert!(at(10, 10)[3].abs_diff(want) <= 1, "{:?} {want}", at(10, 10));
            assert_eq!(at(30, 10), NONE, "{attributes}");
        }
    }

    #[test]
    fn clips_of_one_or_more_shapes_cut() {
        for clip in [
            r#"<rect width="20" height="20"/>"#,
            r#"<rect width="20" height="10"/><rect y="10" width="20" height="10"/>"#,
            r#"<rect width="40" height="20" clip-path="url(#b)"/>"#,
        ] {
            let (at, _) = draw(&format!(
                r#"<clipPath id="b"><rect width="20" height="40"/></clipPath><clipPath id="a">{clip}</clipPath>
                <rect width="40" height="40" fill="blue"/>
                <g clip-path="url(#a)"><rect width="40" height="40" fill="red"/></g>"#
            ));
            let blue = [0, 0, 255, 255];
            assert_eq!([at(10, 9), at(10, 15)], [RED; 2], "{clip}");
            assert_eq!([at(30, 10), at(10, 30)], [blue; 2], "{clip}");
        }
    }

    #[test]
    fn filters_work_on_upright_and_turned_groups() {
        let flood = r#"<filter id="f" x="0" y="0" width="1" height="1"><feFlood flood-color="red"/></filter>"#;
        for turn in [
            "",
            "rotate(90 20 20)",
            "matrix(-1 0 0 1 40 0)",
            "rotate(45 20 20)",
        ] {
            let (at, whole) = draw(&format!(
                r#"{flood}<g transform="{turn}"><rect x="10" y="10" width="20" height="20" filter="url(#f)"/></g>"#
            ));
            assert!(whole && at(20, 20) == RED, "{turn}: {:?}", at(20, 20));
            assert_eq!(at(2, 2), NONE, "{turn}");
        }
        let (at, _) = draw(
            r#"<filter id="b"><feGaussianBlur stdDeviation="4"/></filter><rect x="10" y="10" width="20" height="20" fill="red" filter="url(#b)"/>"#,
        );
        assert!(at(10, 20)[3].abs_diff(128) < 20, "{:?}", at(10, 20));
        let (at, whole) = draw(
            r##"<rect id="r" width="20" height="20" fill="red"/>
            <filter id="i" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><feImage href="#r" x="20" y="20"/></filter>
            <rect width="40" height="40" filter="url(#i)"/>"##,
        );
        assert!(whole && at(30, 30) == RED, "{:?}", at(30, 30));
    }

    #[test]
    fn patterns_and_pictures_repeat() {
        let (at, whole) = draw(
            r#"<pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><rect width="5" height="10" fill="red"/></pattern>
            <rect width="40" height="40" fill="url(#p)" fill-opacity=".5"/>"#,
        );
        assert!(whole);
        assert_eq!(at(32, 32)[3], 128);
        assert_eq!(at(37, 32), NONE);
    }

    /// What SVGs of a picture cost together is bounded, and what is left out is counted.
    #[test]
    fn costly_svgs_end_soon_and_are_counted() {
        // Clip paths that use the one before twice: 2^16 shapes.
        let mut clips =
            String::from(r#"<clipPath id="c0"><rect width="40" height="40"/></clipPath>"#);
        for i in 1..16 {
            clips += &format!(
                r#"<clipPath id="c{i}"><rect width="40" height="40" clip-path="url(#c{0})"/><rect width="4" height="4" clip-path="url(#c{0})"/></clipPath>"#,
                i - 1
            );
        }
        clips += r#"<rect width="40" height="40" clip-path="url(#c15)"/>"#;
        let kernel = "1 ".repeat(40_000);
        let convolve = format!(
            r#"<filter id="f"><feConvolveMatrix order="200" kernelMatrix="{kernel}"/></filter>{}"#,
            r#"<rect width="40" height="40" filter="url(#f)"/>"#.repeat(100)
        );
        for (name, svg) in [("clips", clips), ("convolve", convolve)] {
            let from = Instant::now();
            let (_, whole) = draw(&svg);
            assert!(!whole, "{name}");
            assert!(from.elapsed() < Duration::from_secs(60), "{name}");
        }
    }

    /// Shapes need no bitmap, so a page with thousands of large SVGs holds nothing for them.
    #[test]
    fn shapes_take_no_bitmap() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600"><clipPath id="c"><circle r="300"/></clipPath><g clip-path="url(#c)" opacity=".5"><path d="M0 0L800 600" stroke="blue"/></g></svg>"##;
        let tree = crate::images::parse_svg(svg.as_bytes()).unwrap();
        let picture = Picture::new((800, 600), 1.0);
        VelloCpuImageRenderer::new(800, 600).render_to_vec(
            |scene| {
                let (one, area) = (Affine::IDENTITY, Rect::new(0.0, 0.0, 800.0, 600.0));
                for _ in 0..100 {
                    picture.draw(&mut Near::new(scene, (800, 600)), &tree, one, one, area);
                }
            },
            &mut Vec::new(),
        );
        assert_eq!((picture.spent.get(), picture.lost()), (0.0, 0));
    }

    #[test]
    fn random_svgs_never_panic() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut refused = 0;
        for i in 0..3000 {
            let mut number = || {
                let digits = next(2000) as f64 / 10.0 - 100.0;
                let far = [0, 0, 0, 0, 0, 1, 3, 6, 9, 12, 20, 30, 37][next(13)];
                format!("{digits}e{far}")
            };
            let n: Vec<String> = (0..40).map(|_| number()).collect();
            let arc = if next(4) == 0 { "a30 20 0 1 0 9 9" } else { "" };
            let d = format!(
                "M{} {}L{} {}C{} {} {} {} {} {}{}zQ{} {} {} {}",
                n[0],
                n[1],
                n[2],
                n[3],
                n[4],
                n[5],
                n[6],
                n[7],
                n[8],
                n[9],
                arc,
                n[10],
                n[11],
                n[12],
                n[13]
            );
            let circle = if next(4) == 0 {
                format!(r#"<circle r="{}"/>"#, n[33])
            } else {
                String::new()
            };
            let effect = [
                r#"mask="url(#m)""#,
                r#"clip-path="url(#c)""#,
                r#"filter="url(#f)""#,
                r#"opacity=".5""#,
                "",
            ][next(5)];
            let paint = ["red", "url(#l)", "url(#r)", "url(#p)"][next(4)];
            let primitive = [
                format!(r#"<feGaussianBlur stdDeviation="{}"/>"#, n[18]),
                format!(r#"<feMorphology operator="dilate" radius="{}"/>"#, n[18]),
                format!(r#"<feTurbulence baseFrequency="{}" numOctaves="{}"/>"#, n[18], n[19]),
                format!(r#"<feDropShadow dx="{}" dy="{}" stdDeviation="{}"/>"#, n[18], n[19], n[20]),
                format!(r#"<feOffset dx="{}"/><feTile/>"#, n[18]),
                format!(
                    r#"<feDiffuseLighting surfaceScale="{}"><fePointLight x="{}" y="{}" z="{}"/></feDiffuseLighting>"#,
                    n[18], n[19], n[20], n[21]
                ),
                format!(r#"<feDisplacementMap in2="SourceGraphic" scale="{}"/>"#, n[18]),
            ][next(7)]
            .clone();
            let region = if next(2) == 0 {
                format!(
                    r#"filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}""#,
                    n[22], n[23], n[24], n[25]
                )
            } else {
                String::new()
            };
            let svg = format!(
                r##"<linearGradient id="l" x1="{}" x2="{}" gradientUnits="userSpaceOnUse" spreadMethod="repeat"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
                <radialGradient id="r" cx="{}" fx="{}" r="{}" gradientUnits="userSpaceOnUse"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></radialGradient>
                <pattern id="p" width="{}" height="{}" patternUnits="userSpaceOnUse"><path d="{d}" fill="gray"/></pattern>
                <mask id="m" maskUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"><path d="{d}" fill="gray"/></mask>
                <clipPath id="c"><path d="{d}"/>{circle}</clipPath>
                <filter id="f" {region}>{primitive}</filter>
                <g transform="matrix({} {} {} {} {} {})" {effect}><path d="{d}" fill="{paint}" stroke="{paint}" stroke-width="{}" stroke-dasharray="{}"/></g>
                <path {effect} d="{d}" fill="{paint}" stroke="url(#l)" stroke-width="{}" stroke-dasharray="3" stroke-linejoin="round"/>"##,
                n[26],
                n[27],
                n[28],
                n[29],
                n[30],
                n[31],
                n[32],
                n[22],
                n[23],
                n[24],
                n[25],
                n[34],
                n[35],
                n[36],
                n[37],
                n[38],
                n[39],
                n[18],
                n[19],
                n[20]
            );
            let from = Instant::now();
            let whole = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{svg}</svg>"#);
            if crate::images::parse_svg(whole.as_bytes()).is_err() {
                refused += 1;
                continue;
            }
            let drawn = std::panic::catch_unwind(|| draw(&svg).1);
            let took = from.elapsed();
            assert!(drawn.is_ok(), "{i}: {svg}");
            assert!(took < Duration::from_secs(5), "{i}: {took:?} {svg}");
        }
        assert!(refused < 1500, "{refused}");
    }
}
