//! Adapted from Blitz (blitz-paint `src/render.rs`, MIT OR Apache-2.0).

mod background;
mod border;
mod box_shadow;
pub(crate) mod clip_path;
mod form_controls;
mod mask;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use super::kurbo_css::CssBox;
use crate::boxes::paint::color::ToColorColor;
use crate::boxes::paint::filters::convert_filters;
use crate::boxes::paint::kurbo_css::NonUniformRoundedRectRadii;
use crate::boxes::paint::layers::LayerManager;
use crate::boxes::paint::paint_tree::Lifted;
use crate::boxes::paint::sizing::compute_object_fit;
use crate::boxes::paint::text::{Cut, DrawTextContext, inline_fragments, stroke_text};
use crate::boxes::tree::{
    BoxId as NodeId, ControlText, Kind, ListItemLayout, ListItemLayoutPosition, Marker, Node,
    Special, TextBrush, Tree,
};
use crate::images::Decoded;
use anyrender::{AntiAliasing, PaintScene};
use foldhash::HashMap;
use html5ever::local_name;

use style::values::computed::BorderCornerRadius;
use style::{
    properties::ComputedValues,
    values::{computed::CSSPixelLength, specified::image::ImageRendering},
};

use kurbo::{self, Affine, Insets, Point, Rect, Shape, Size, Vec2};
use peniko::{self, Fill, ImageBrush};
use style::values::generics::color::GenericColor;
use taffy::Layout;

/// Inline elements of a paragraph whose background is cut by their text; each looks at its whole line.
const MAX_TEXT_CLIPS: usize = 1000;

/// A view of the track positions reported by taffy in physical (left-to-right /
/// top-to-bottom) order. Taffy reports tracks in logical order, which for RTL grid
/// containers is physically reversed.
#[derive(Clone, Copy)]
pub(crate) struct PhysicalTracks<'a> {
    positions: &'a [taffy::Line<f32>],
    reversed: bool,
}

impl<'a> PhysicalTracks<'a> {
    pub(crate) fn from_tracks<S: taffy::CheapCloneStr>(
        tracks: &'a taffy::DetailedGridTracksInfo<S>,
    ) -> Self {
        let positions = tracks.positions.as_slice();
        let reversed = positions
            .first()
            .zip(positions.last())
            .is_some_and(|(first, last)| first.start > last.start);
        Self {
            positions,
            reversed,
        }
    }

    fn get(self, index: usize) -> taffy::Line<f32> {
        if self.reversed {
            self.positions[self.positions.len() - 1 - index]
        } else {
            self.positions[index]
        }
    }

    /// Iterate track positions in physical order
    pub(crate) fn iter(self) -> impl ExactSizeIterator<Item = taffy::Line<f32>> + 'a {
        (0..self.positions.len()).map(move |index| self.get(index))
    }

    /// The physical start position of the first track
    pub(crate) fn origin(self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            self.get(0).start
        }
    }

    /// Total distance from the start of the first track to the end of the last track
    pub(crate) fn span(self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            self.get(self.positions.len() - 1).end - self.get(0).start
        }
    }
}

/// A short-lived struct which holds a bunch of parameters for rendering a scene so
/// that we don't have to pass them down as parameters
pub struct Painter<'dom> {
    /// Input parameters (read only) for generating the Scene
    pub(crate) dom: &'dom Tree,
    pub(crate) scale: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) initial_x: f64,
    pub(crate) initial_y: f64,
    /// The id of the document's root element (cached to avoid re-resolving it for every element)
    pub(crate) root_element_id: Option<NodeId>,
    pub(crate) layer_manager: LayerManager,
    /// Reusable scratch allocations shared by all text layouts painted for this document.
    pub(crate) draw_text_context: RefCell<DrawTextContext>,
    /// What the SVGs of the picture may still cost, frames included.
    pub(crate) picture: Rc<crate::svg::Picture>,
}

impl<'dom> Painter<'dom> {
    /// A painter for the given tree.
    pub(crate) fn new(
        dom: &'dom Tree,
        scale: f64,
        width: u32,
        height: u32,
        (initial_x, initial_y): (f64, f64),
        picture: Rc<crate::svg::Picture>,
    ) -> Self {
        let layer_manager = LayerManager::default();
        let root_element_id = super::root_element(dom);

        Self {
            dom,
            scale,
            width,
            height,
            initial_x,
            initial_y,
            root_element_id,
            layer_manager,
            draw_text_context: RefCell::new(DrawTextContext::default()),
            picture,
        }
    }

    /// Draw the current tree to current render surface
    /// Eventually we'll want the surface itself to be passed into the render function, along with things like the viewport
    ///
    /// This assumes styles are resolved and layout is complete.
    /// Make sure you do those before trying to render
    pub fn paint_scene(&self, scene: &mut impl PaintScene) {
        // Simply render the document (the root element (note that this is not the same as the root node)))
        // scene.reset();
        let viewport_scroll = super::viewport_scroll(self.dom);

        // A document without a root element (e.g. an empty iframe sub-document) has
        // nothing to paint.
        let Some(root_id) = self.root_element_id else {
            return;
        };
        let root_element = &self.dom[root_id];
        let bg_width = (self.width as f32).max(root_element.final_layout().size.width);
        let bg_height = (self.height as f32).max(root_element.final_layout().size.height);

        let background_color = {
            let html_color = root_element
                .primary_styles()
                .map(|s| s.slow_clone_background_color())
                .unwrap_or(GenericColor::TRANSPARENT_BLACK);
            if html_color == GenericColor::TRANSPARENT_BLACK {
                root_element
                    .children
                    .iter()
                    .find_map(|id| {
                        self.dom
                            .nodes
                            .get(*id)
                            .filter(|node| node.is(&local_name!("body")))
                    })
                    .and_then(|body| body.primary_styles())
                    .map(|style| {
                        let current_color = style.slow_clone_color();
                        style
                            .slow_clone_background_color()
                            .resolve_to_absolute(&current_color)
                    })
            } else {
                let current_color = root_element.primary_styles().unwrap().slow_clone_color();
                Some(html_color.resolve_to_absolute(&current_color))
            }
        };

        if let Some(bg_color) = background_color {
            let bg_color = bg_color.as_srgb_color();
            let rect = Rect::from_origin_size(
                (self.initial_x, self.initial_y),
                (bg_width as f64, bg_height as f64),
            );
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                bg_color,
                None,
                &rect,
                AntiAliasing::Enabled,
            );
        }

        // The root clip rectangle is the viewport (in screen coordinates, with the
        // initial offset already subtracted). Elements outside of this are culled, and
        // scrollports narrow this rectangle further for their descendants.
        let viewport_clip_rect = Rect::new(0.0, 0.0, self.width as f64, self.height as f64);

        self.render_element(
            scene,
            root_id,
            Affine::translate(Vec2 {
                x: self.initial_x - (viewport_scroll.x * self.scale),
                y: self.initial_y - (viewport_scroll.y * self.scale),
            }),
            viewport_clip_rect,
        );
    }

    /// Renders a node, but is guaranteed that the node is an element
    /// This is because the font_size is calculated from layout resolution and all text is rendered directly here, instead
    /// of a separate text stroking phase.
    ///
    /// In Blitz, text styling gets its attributes from its container element/resolved styles
    /// In other libraries, text gets its attributes from a `text` element - this is not how HTML works.
    ///
    /// Approaching rendering this way guarantees we have all the styles we need when rendering text with not having
    /// to traverse back to the parent for its styles, or needing to pass down styles
    fn render_element(
        &self,
        scene: &mut impl PaintScene,
        node_id: NodeId,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        let node = &self.dom[node_id];

        // Early return if the element is hidden
        if matches!(node.taffy_display(), taffy::Display::None) {
            return;
        }

        // Only draw elements with a style
        let Some(styles) = node.primary_styles() else {
            return;
        };

        // Hide inputs with type=hidden
        // Implemented here rather than using the style engine for performance reasons
        if node.is(&local_name!("input")) && node.attr(&local_name!("type")) == Some("hidden") {
            return;
        }

        // `visibility` hides the box itself; one inside may be seen again.
        let unseen = super::unseen(self.dom, node_id);

        let effects = styles.get_effects();
        let opacity = effects.opacity;
        if opacity == 0.0 {
            return;
        }
        let has_opacity = opacity < 1.0;

        let is_text_input = matches!(node.special, Special::TextInput(_));
        let (clips_x, clips_y) = super::clips(self.dom, node);
        let should_clip = clips_x || clips_y;

        // Apply padding/border offset to inline root
        let taffy::Layout {
            size,
            border,
            padding,
            ..
        } = *node.final_layout();
        let box_position = node.position() * self.scale;
        let box_size = Size::new(size.width as f64, size.height as f64);
        let border_box = Rect::from_origin_size(box_position.to_point(), box_size);
        let scaled_pb = (padding + border).map(f64::from);
        let content_position = kurbo::Point {
            x: scaled_pb.left,
            y: scaled_pb.top,
        };
        let content_box_size = kurbo::Size {
            width: (size.width as f64 - scaled_pb.left - scaled_pb.right) * self.scale,
            height: (size.height as f64 - scaled_pb.top - scaled_pb.bottom) * self.scale,
        };

        // Don't render things that are out of view
        let overflow = node.scrollable_overflow.get();
        let transform = parent_style_transform
            * Affine::translate(box_position)
            * node.transform.get().unwrap_or_default();

        let screen_transform = Affine::translate(Vec2 {
            x: -self.initial_x,
            y: -self.initial_y,
        }) * transform;
        let screen_bbox = screen_transform.transform_rect_bbox(overflow.union(border_box));

        // Cull elements that fall entirely outside the current clip rectangle. In addition to
        // the viewport, `clip_rect` is narrowed by any ancestor scrollport (see below), so this
        // also culls elements scrolled out of view inside a clipping/scrolling container.
        let open = node.stacking_context.get().is_some_and(|s| s.open);
        if !open
            && (screen_bbox.x1 < clip_rect.x0
                || screen_bbox.x0 > clip_rect.x1
                || screen_bbox.y1 < clip_rect.y0
                || screen_bbox.y0 > clip_rect.y1)
        {
            return;
        }

        // Cull elements whose transformed geometry is not representable in f32 (e.g.
        // `transform: scale(99e99)`): the renderer works in f32 and flattening such paths
        // can attempt to allocate an unbounded number of line segments.
        let f32_max = f64::from(f32::MAX);
        if !screen_bbox.is_finite()
            || [
                screen_bbox.x0,
                screen_bbox.y0,
                screen_bbox.x1,
                screen_bbox.y1,
            ]
            .iter()
            .any(|c| c.abs() > f32_max)
        {
            return;
        }

        // Optimise zero-area (/very small area) clips by not rendering at all
        let clip_area = content_box_size.width * content_box_size.height;
        let overflow_area =
            node.scrollable_overflow.get().width() * node.scrollable_overflow.get().height();
        if should_clip && clip_area < 0.01 && overflow_area < 0.01 {
            return;
        }

        // Apply CSS transform property (where transforms are 2d)

        let mut cx = self.element_cx(node, *node.final_layout(), transform);

        let content_clip = if is_text_input {
            cx.frame.content_box_path()
        } else if clips_x == clips_y {
            cx.frame.padding_box_path()
        } else {
            // One axis only: the corners cannot be round.
            let mut r = super::clip_rect(self.dom, node)
                .unwrap_or(Rect::ZERO)
                .to_path(0.1);
            r.apply_affine(Affine::scale(self.scale));
            r
        };

        // If this element clips its overflow it establishes a scrollport: narrow the clip
        // rectangle passed to descendants to the visible (clipped) region so that content
        // scrolled out of view is culled rather than drawn and clipped away. The box used
        // here matches the clip applied to the content below.
        let child_clip_rect = if should_clip {
            clip_rect.intersect(screen_transform.transform_rect_bbox(content_clip.bounding_box()))
        } else {
            clip_rect
        };

        // Compute clip-path (if any) and wrap all rendering in a clip layer
        let clip_path_shape = cx.clip_path_shape();
        let has_clip_path = clip_path_shape.is_some();
        let default_clip = cx.frame.border_box_path();
        let mut clip_path_for_layer = clip_path_shape.unwrap_or(default_clip);
        clip_path_for_layer.apply_affine(Affine::scale(self.scale));

        // CSS 2 `clip` property (absolutely positioned elements only). Applies to the whole of
        // the element's rendering (including outlines and shadows), so it is the outermost layer.
        let css_clip_rect = cx.css_clip_rect();
        if css_clip_rect.is_some_and(|rect| rect.is_zero_area()) {
            return;
        }
        let css_clip_layer_pushed = self.layer_manager.maybe_push_layer(
            scene,
            css_clip_rect.is_some(),
            1.0,
            cx.transform,
            &css_clip_rect.unwrap_or(Rect::ZERO),
            None,
            None,
        );

        if !unseen {
            cx.draw_outline(scene);
            cx.draw_outset_box_shadow(scene);
        }

        // clip-path clip ayer
        self.layer_manager.maybe_with_layer(
            scene,
            has_clip_path,
            1.0,
            cx.transform,
            &clip_path_for_layer,
            None,
            None,
            |scene| {
                // If the element has a CSS `mask`, then push an isolation layer for the
                // masked content. The mask is applied when the layer is popped below.
                let mask_layer_pushed = cx.maybe_push_css_mask_layer(scene);
                // `cx.transform` is mutated to apply scroll offsets while drawing content.
                // Save it so that the mask can be drawn untransformed by scroll offsets.
                let unscrolled_transform = cx.transform;

                let border_box = cx.frame.border_box_path().bounding_box();
                let filter = convert_filters(&effects.filter.0, border_box).map(Arc::new);
                let backdrop_filter =
                    convert_filters(&effects.backdrop_filter.0, border_box).map(Arc::new);

                // Adjust effect layer clip by filter expansion area
                //
                // Returns a rectangle centered at the origin representing how much the filter
                // expands the processing region in each direction. The rect coordinates are:
                // - x0: negative left expansion
                // - y0: negative top expansion
                // - x1: positive right expansion
                // - y1: positive bottom expansion
                let filter_expansion_area = filter
                    .as_ref()
                    .map(|f| f.expansion_rect())
                    .unwrap_or(Rect::ZERO);

                let mut effect_layer_clip = border_box;
                effect_layer_clip.x0 += filter_expansion_area.x0;
                effect_layer_clip.y0 += filter_expansion_area.y0;
                effect_layer_clip.x1 += filter_expansion_area.x1;
                effect_layer_clip.y1 += filter_expansion_area.y1;

                // Opacity/Filter layer if box has opacity or a filter.
                // Clipped to border-box as it needs to include the background and borders.
                self.layer_manager.maybe_with_layer(
                    scene,
                    has_opacity || filter.is_some() || backdrop_filter.is_some(),
                    opacity,
                    cx.transform,
                    &effect_layer_clip,
                    filter,
                    backdrop_filter,
                    |scene| {
                        if !unseen {
                            cx.draw_background(scene, |scene| cx.mask_with_text(scene));
                            cx.draw_inset_box_shadow(scene);
                            cx.draw_table_row_backgrounds(scene);
                            cx.draw_table_borders(scene);
                        }
                        if unseen {
                            // No border either.
                        } else if let Some(legend) = cx.legend {
                            // Exclude the legend from the border only, leaving the
                            // fieldset background visible under transparent text.
                            let mut clip = cx.frame.border_box.to_path(0.1);
                            let left = f64::from(legend.location.x) * cx.scale;
                            let right = left + f64::from(legend.size.width) * cx.scale;
                            let gap = Rect::new(left, 0., right, cx.frame.padding_box.y0);
                            clip.extend(gap.path_elements(0.1));
                            scene.push_clip_layer(Fill::EvenOdd, cx.transform, &clip);
                            cx.draw_border(scene);
                            scene.pop_layer();
                        } else {
                            cx.draw_border(scene);
                        }

                        // TODO: allow layers with opacity to be unclipped (overflow: visible)
                        // Clip layer if box requires clipping. Opacity set to 1.0
                        self.layer_manager.maybe_with_layer(
                            scene,
                            should_clip,
                            1.0, // opacity
                            cx.transform,
                            &content_clip,
                            None,
                            None,
                            |scene| {
                                // Now that background has been drawn, offset pos and cx in order to draw our contents scrolled
                                let content_position = Point {
                                    x: content_position.x - node.scroll_offset().x,
                                    y: content_position.y - node.scroll_offset().y,
                                };

                                cx.transform = cx.transform.then_translate(Vec2 {
                                    x: -node.scroll_offset().x * self.scale,
                                    y: -node.scroll_offset().y * self.scale,
                                });
                                if !unseen {
                                    cx.draw_image(scene);
                                    cx.draw_sub_document(scene);
                                    cx.draw_input(scene);
                                    cx.draw_bar(scene);
                                    cx.draw_text_input_text(scene, content_position);
                                    cx.draw_marker(scene, content_position);
                                }
                                cx.draw_inline_layout(scene, content_position);
                                cx.draw_children(scene, cx.transform, child_clip_rect);
                            },
                        );
                    },
                );

                // Apply the CSS `mask` (if any) to the content drawn above
                cx.transform = unscrolled_transform;
                cx.maybe_pop_css_mask_layer(scene, mask_layer_pushed);
            },
        );

        self.layer_manager
            .maybe_pop_layer(scene, css_clip_layer_pushed);
    }

    fn render_node(
        &self,
        scene: &mut impl PaintScene,
        node_id: NodeId,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        let node = &self.dom[node_id];

        match node.kind {
            Kind::Element | Kind::Anonymous | Kind::Pseudo => {
                self.render_element(scene, node_id, parent_style_transform, clip_rect)
            }
            Kind::Text => {
                // Text nodes should never be rendered directly
                // (they should always be rendered as part of an inline layout)
                // unreachable!()
            }
            Kind::Document | Kind::Vacant => {}
        }
    }

    fn element_cx(
        &'dom self,
        node: &'dom Node,
        layout: Layout,
        transform: Affine,
    ) -> ElementCx<'dom> {
        let style = node.primary_styles_or_initial();

        let scale = self.scale;

        // todo: maybe cache this so we don't need to constantly be figuring it out
        // It is quite a bit of math to calculate during render/traverse
        // Also! we can cache the bezpaths themselves, saving us a bunch of work
        let legend = if node.tag == local_name!("fieldset") {
            node.layout_children
                .borrow()
                .as_ref()
                .and_then(|ids| ids.first())
                .map(|&id| &self.dom[id])
                .filter(|child| matches!(child.special, Special::Legend { .. }))
                .map(|child| child.final_layout())
        } else {
            None
        };
        let offset = legend.map_or(0., |l| (l.size.height - layout.border.top).max(0.) / 2.);
        let frame = create_css_rect(&style, &layout, scale, offset);

        ElementCx {
            context: self,
            legend,
            frame,
            scale,
            style,
            node,
            transform,
            text_input: match &node.special {
                Special::TextInput(input) => Some(input),
                _ => None,
            },
            list_item: node.list_item.as_deref(),
        }
    }
}

fn to_image_quality(image_rendering: ImageRendering) -> peniko::ImageQuality {
    match image_rendering {
        ImageRendering::Auto => peniko::ImageQuality::Medium,
        ImageRendering::CrispEdges => peniko::ImageQuality::Low,
        ImageRendering::Pixelated => peniko::ImageQuality::Low,
    }
}

/// Maps an SVG's units to an area it fills.
fn filling(tree: &usvg::Tree, area: Rect) -> Affine {
    Affine::translate(area.origin().to_vec2())
        * Affine::scale_non_uniform(
            area.width() / f64::from(tree.size().width()),
            area.height() / f64::from(tree.size().height()),
        )
}

/// A context of loaded and hot data to draw the element from
struct ElementCx<'dom> {
    context: &'dom Painter<'dom>,
    legend: Option<&'dom Layout>,
    frame: CssBox,
    style: style::servo_arc::Arc<ComputedValues>,
    scale: f64,
    node: &'dom Node,
    transform: Affine,
    text_input: Option<&'dom ControlText>,
    list_item: Option<&'dom ListItemLayout>,
}

impl ElementCx<'_> {
    /// Draws the backgrounds of the inline elements behind their text. One that goes over
    /// several lines has one background, cut into the lines.
    fn draw_inline_backgrounds(
        &self,
        scene: &mut impl PaintScene,
        layout: &parley::Layout<TextBrush>,
        transform: Affine,
    ) {
        let dom = self.context.dom;
        let cx = |id: NodeId, size: Size, transform| {
            let mut layout = Layout::new();
            layout.size = taffy::Size {
                width: (size.width / self.scale) as f32,
                height: (size.height / self.scale) as f32,
            };
            self.context.element_cx(&dom[id], layout, transform)
        };
        let fragments = inline_fragments(layout.lines(), dom, self.node.id, |id| {
            !super::unseen(dom, id)
                && dom[id].primary_styles().is_some()
                && cx(id, Size::ZERO, transform).has_background()
        });
        // How wide each element is on all its lines, and on those before.
        let mut widths: HashMap<NodeId, (f64, f64)> = HashMap::default();
        for f in &fragments {
            widths.entry(f.node_id).or_default().0 += f.rect.width();
        }
        let masks = Cell::new(0);
        for f in &fragments {
            let (all, done) = widths.entry(f.node_id).or_default();
            let (all, before) = (*all, *done);
            *done += f.rect.width();
            let at = transform * Affine::translate((f.rect.x0 - before, f.rect.y0));
            let cx = cx(f.node_id, Size::new(all, f.rect.height()), at);
            let cut = all > f.rect.width();
            if cut {
                scene.push_clip_layer(Fill::NonZero, transform, &f.rect);
            }
            cx.draw_background(scene, |scene| {
                masks.set(masks.get() + 1);
                if masks.get() <= MAX_TEXT_CLIPS {
                    let line = layout.get(f.line).into_iter();
                    self.mask_with_lines(scene, line, transform, f.node_id);
                }
            });
            if cut {
                scene.pop_layer();
            }
        }
    }

    /// The text inside `node_id` in black.
    fn mask_with_lines<'a>(
        &self,
        scene: &mut impl PaintScene,
        lines: impl Iterator<Item = parley::Line<'a, TextBrush>>,
        transform: Affine,
        node_id: NodeId,
    ) {
        stroke_text(
            scene,
            lines,
            self.context.dom,
            transform,
            self.scale,
            self.node.id,
            Some(node_id),
            None,
            &mut self.context.draw_text_context.borrow_mut(),
        );
    }

    /// The text of the element and of the boxes in it, in black.
    fn mask_with_text(&self, scene: &mut impl PaintScene) {
        let layout = self.node.final_layout();
        if let Some(text) = &self.node.inline_layout {
            let x = f64::from(layout.border.left + layout.padding.left);
            let y = f64::from(layout.border.top + layout.padding.top + text.block_offset);
            let at = self.transform * Affine::translate((x * self.scale, y * self.scale));
            self.mask_with_lines(scene, text.layout.lines(), at, self.node.id);
        }
        for &id in self.node.paint_children.borrow().iter().flatten() {
            let child = &self.context.dom[id];
            if super::unseen(self.context.dom, id) {
                continue;
            }
            let at = self.transform
                * Affine::translate(child.position() * self.scale)
                * child.transform.get().unwrap_or_default();
            let cx = self.context.element_cx(child, *child.final_layout(), at);
            cx.mask_with_text(scene);
        }
    }

    /// Where the lines of `text` are cut: each at the edge (`text-overflow`), or all after one
    /// (`line-clamp`, of this box or of one around it).
    fn cut(&self, text: &crate::boxes::tree::TextLayout) -> Option<Cut> {
        use style::values::specified::text::TextOverflowSide;
        let around = |id: NodeId| self.context.dom[id].parent;
        let style = (self.node.primary_styles())
            .or_else(|| self.context.dom[around(self.node.id)?].primary_styles())?;
        if style.slow_clone_direction() == style::computed_values::direction::T::Rtl {
            return None;
        }
        let edge = self.node.final_layout().content_box_width() * text.layout.scale();
        let wide = text.layout.width() > edge + 0.5
            && style.get_box().overflow_x != style::values::computed::Overflow::Visible
            && style.slow_clone_text_overflow().second == TextOverflowSide::Ellipsis;
        // A box around it may have stopped cutting since.
        let after = text.cut_after.filter(|_| {
            std::iter::successors(Some(self.node.id), |id| around(*id))
                .any(|id| self.context.dom[id].most_lines().is_some())
        });
        (wide || after.is_some()).then(|| Cut {
            edge,
            wide,
            after,
            sign: crate::boxes::list::shape_sign(self.node.id, style, "…", text.layout.scale()),
        })
    }

    fn draw_inline_layout(&self, scene: &mut impl PaintScene, pos: Point) {
        if self.node.is_inline_root() {
            let text_layout = self
                .node
                .inline_layout
                .as_ref()
                .unwrap_or_else(|| {
                    panic!("Tried to render node marked as inline root that does not have an inline layout: {}", self.node.id);
                });

            let pos = Point {
                x: pos.x,
                y: pos.y + text_layout.block_offset as f64,
            };
            let transform =
                self.transform * Affine::translate((pos.x * self.scale, pos.y * self.scale));

            self.draw_inline_backgrounds(scene, &text_layout.layout, transform);

            // Render text
            let mut draw_text_context = self.context.draw_text_context.borrow_mut();
            stroke_text(
                scene,
                text_layout.layout.lines(),
                self.context.dom,
                transform,
                self.scale,
                self.node.id,
                None,
                self.cut(text_layout).as_ref(),
                &mut draw_text_context,
            );
        }
    }

    fn draw_text_input_text(&self, scene: &mut impl PaintScene, pos: Point) {
        // Render the text in text inputs
        if let Some(input_data) = self.text_input {
            // For single-line inputs, add an offset to vertically center the text input layout
            // within the content box of it's node.
            let y_offset = self.node.text_input_v_centering_offset(self.scale);
            let pos = Point {
                x: pos.x,
                y: pos.y + y_offset,
            };

            // Apply the scroll offset (stored in CSS pixels, scaled here to device pixels) so
            // that the caret stays visible. Single-line inputs scroll horizontally; multi-line
            // inputs scroll vertically.
            let scroll_offset = input_data.scroll as f64 * self.scale;
            let (scroll_x, scroll_y) = if input_data.multiline {
                (0.0, scroll_offset)
            } else {
                (scroll_offset, 0.0)
            };

            let transform = self.transform
                * Affine::translate((pos.x * self.scale - scroll_x, pos.y * self.scale - scroll_y));

            // Render text
            let mut draw_text_context = self.context.draw_text_context.borrow_mut();
            stroke_text(
                scene,
                input_data.layout.lines(),
                self.context.dom,
                transform,
                self.scale,
                self.node.id,
                None,
                None,
                &mut draw_text_context,
            );
        }
    }

    fn draw_marker(&self, scene: &mut impl PaintScene, pos: Point) {
        if let Some(ListItemLayout {
            marker,
            position: ListItemLayoutPosition::Outside(cell),
        }) = self.list_item
        {
            let layout = cell.get_or_init(|| {
                crate::boxes::list::shape_marker(self.node.id, &self.style, marker)
            });
            // Right align and pad the bullet when rendering outside
            let x_padding = match marker {
                Marker::Char(_) => 8.0,
                Marker::String(_) => 0.0,
            };
            // Outside markers are placed outside the list item's border box
            // (`pos` is the origin of its content box)
            let item_layout = self.node.final_layout();
            let x_offset = -(layout.full_width() / layout.scale()
                + x_padding
                + item_layout.padding.left
                + item_layout.border.left);

            // Align the marker with the baseline of the first line of text in the list item
            let y_offset = if let Some((text_layout, first_text_line)) = &self
                .node
                .inline_layout
                .as_ref()
                .and_then(|text_layout| Some((text_layout, text_layout.layout.lines().next()?)))
            {
                (first_text_line.metrics().baseline
                    - layout
                        .lines()
                        .next()
                        .map_or(0.0, |line| line.metrics().baseline))
                    / layout.scale()
                    + text_layout.block_offset
            } else {
                0.0
            };

            let pos = Point {
                x: pos.x + x_offset as f64,
                y: pos.y + y_offset as f64,
            };

            let transform =
                self.transform * Affine::translate((pos.x * self.scale, pos.y * self.scale));

            let mut draw_text_context = self.context.draw_text_context.borrow_mut();
            stroke_text(
                scene,
                layout.lines(),
                self.context.dom,
                transform,
                self.scale,
                self.node.id,
                None,
                None,
                &mut draw_text_context,
            );
        }
    }

    fn draw_children(
        &self,
        scene: &mut impl PaintScene,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        // An inline `<svg>` draws its own content: HTML boxes inside it are not rendered
        // (they are never laid out either).
        if matches!(self.node.special, Special::Svg(_)) {
            return;
        }
        let lifted = self.node.stacking_context.get();
        let draw = |scene: &mut _, boxes: &[Lifted]| {
            for l in boxes {
                self.draw_lifted(scene, l, parent_style_transform, clip_rect);
            }
        };
        draw(scene, lifted.map_or(&[], |s| s.below()));
        if let Some(children) = &*self.node.paint_children.borrow() {
            for &child in children {
                self.render_node(scene, child, parent_style_transform, clip_rect);
            }
        }
        draw(scene, lifted.map_or(&[], |s| s.above()));
    }

    /// Draws a box lifted to this one, cut by the boxes in between.
    fn draw_lifted(
        &self,
        scene: &mut impl PaintScene,
        lifted: &Lifted,
        transform: Affine,
        clip_rect: Rect,
    ) {
        let dom = self.context.dom;
        let place = lifted.place(dom, self.node.id, super::viewport_scroll(dom));
        let offset = Vec2::new(f64::from(place.offset.x), f64::from(place.offset.y)) * self.scale;
        let clip = place.clip.unwrap_or(Rect::ZERO);
        if place.clip.is_some() && clip.is_zero_area() {
            return;
        }
        let clip = Affine::scale(self.scale).transform_rect_bbox(clip);
        self.context.layer_manager.maybe_with_layer(
            scene,
            place.clip.is_some(),
            1.0,
            transform,
            &clip,
            None,
            None,
            |scene| {
                self.render_node(
                    scene,
                    lifted.node_id,
                    transform.pre_translate(offset),
                    clip_rect,
                );
            },
        );
    }

    /// Clip replaced content to the content box when its object-fit/object-position
    /// rect overflows it.
    fn with_replaced_content_clip<S: PaintScene>(
        &self,
        scene: &mut S,
        container_size: taffy::Size<f32>,
        paint_size: taffy::Size<f32>,
        x_offset: f32,
        y_offset: f32,
        paint: impl FnOnce(&mut S),
    ) {
        let overflows = x_offset < 0.0
            || y_offset < 0.0
            || x_offset + paint_size.width > container_size.width
            || y_offset + paint_size.height > container_size.height;
        self.context.layer_manager.maybe_with_layer(
            scene,
            overflows,
            1.0,
            self.transform,
            &self.frame.content_box_path(),
            None,
            None,
            paint,
        );
    }

    /// A frame's document, painted into the frame's content box.
    fn draw_sub_document(&self, scene: &mut impl PaintScene) {
        let Special::SubDocument(sub) = &self.node.special else {
            return;
        };
        let width = self.frame.content_box.width() as u32;
        let height = self.frame.content_box.height() as u32;
        let translation = self.transform.translation();
        let painter = Painter::new(
            &sub.tree,
            self.scale,
            width,
            height,
            (
                translation.x + self.frame.content_box.origin().x,
                translation.y + self.frame.content_box.origin().y,
            ),
            self.picture.clone(),
        );
        painter.paint_scene(scene);
    }

    fn draw_image(&self, scene: &mut impl PaintScene) {
        if let Special::Svg(svg) = &self.node.special {
            let content = self.frame.content_box;
            let size = crate::boxes::content_box(self.node).size();
            svg.draw(
                scene,
                &self.picture,
                self.transform,
                content,
                (size.width, size.height),
            );
            return;
        }
        if let Some(image) = self.node.decoded_image() {
            let width = self.frame.content_box.width() as u32;
            let height = self.frame.content_box.height() as u32;
            let x = self.frame.content_box.origin().x;
            let y = self.frame.content_box.origin().y;

            let object_fit = self.style.slow_clone_object_fit();
            let object_position = self.style.slow_clone_object_position();
            let image_rendering = self.style.slow_clone_image_rendering();
            let quality = to_image_quality(image_rendering);

            // Apply object-fit algorithm
            let container_size = taffy::Size {
                width: width as f32,
                height: height as f32,
            };
            let (image_width, image_height) = image.size();
            let object_size = taffy::Size {
                width: image_width as f32,
                height: image_height as f32,
            };
            let paint_size = compute_object_fit(container_size, Some(object_size), object_fit);

            // Compute object-position
            let x_offset = object_position.horizontal.resolve(
                CSSPixelLength::new(container_size.width - paint_size.width) / self.scale as f32,
            ) * self.scale as f32;
            let y_offset = object_position.vertical.resolve(
                CSSPixelLength::new(container_size.height - paint_size.height) / self.scale as f32,
            ) * self.scale as f32;
            let x = x + x_offset.px() as f64;
            let y = y + y_offset.px() as f64;

            let x_scale = paint_size.width as f64 / object_size.width as f64;
            let y_scale = paint_size.height as f64 / object_size.height as f64;
            let transform = self
                .transform
                .pre_translate(Vec2 { x, y })
                .pre_scale_non_uniform(x_scale, y_scale);

            self.with_replaced_content_clip(
                scene,
                container_size,
                paint_size,
                x_offset.px(),
                y_offset.px(),
                |scene| {
                    match image {
                        // Its edges take no colour from the opposite side.
                        Decoded::Raster(image) => {
                            let brush = ImageBrush::new(image.clone()).with_quality(quality);
                            scene.draw_image(brush.as_ref(), transform);
                        }
                        Decoded::Svg { tree, .. } => {
                            let area = Rect::new(0.0, 0.0, image_width.into(), image_height.into());
                            self.picture.draw(
                                scene,
                                tree,
                                transform * filling(tree, area),
                                transform,
                                area,
                            );
                        }
                        Decoded::Failed(_) => {}
                    }
                },
            );
        }
    }
}
impl<'dom> std::ops::Deref for ElementCx<'dom> {
    type Target = Painter<'dom>;
    fn deref(&self) -> &Self::Target {
        self.context
    }
}

fn insets_from_taffy_rect(input: taffy::Rect<f64>) -> Insets {
    Insets {
        x0: input.left,
        y0: input.top,
        x1: input.right,
        y1: input.bottom,
    }
}

/// Convert Stylo and Taffy types into Kurbo types
pub(crate) fn create_css_rect(
    style: &ComputedValues,
    layout: &Layout,
    scale: f64,
    offset: f32,
) -> CssBox {
    // Resolve and rescale
    // We have to scale since document pixels are not same same as rendered pixels
    let width: f64 = layout.size.width as f64;
    let height: f64 = layout.size.height as f64;
    let border_box = Rect::new(
        0.0,
        (offset as f64 * scale).min(height * scale),
        width * scale,
        height * scale,
    );
    let border = insets_from_taffy_rect(layout.border.map(|p| p as f64 * scale));
    let padding = insets_from_taffy_rect(layout.padding.map(|p| p as f64 * scale));
    let outline_width = style.get_outline().outline_width.0.to_f64_px() * scale;

    // Resolve the radii to a length. need to downscale since the radii are in document pixels
    let resolve_w = CSSPixelLength::new(width as _);
    let resolve_h = CSSPixelLength::new(height as _);
    let resolve_radii = |radius: &BorderCornerRadius| -> Vec2 {
        Vec2 {
            x: scale * radius.0.width.0.resolve(resolve_w).px() as f64,
            y: scale * radius.0.height.0.resolve(resolve_h).px() as f64,
        }
    };
    let s_border = style.get_border();
    let border_radii = NonUniformRoundedRectRadii {
        top_left: resolve_radii(&s_border.border_top_left_radius),
        top_right: resolve_radii(&s_border.border_top_right_radius),
        bottom_right: resolve_radii(&s_border.border_bottom_right_radius),
        bottom_left: resolve_radii(&s_border.border_bottom_left_radius),
    };

    CssBox::new(border_box, border, padding, outline_width, border_radii)
}
