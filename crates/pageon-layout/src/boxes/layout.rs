//! Adapted from Blitz (blitz-dom `layout/mod.rs`, MIT OR Apache-2.0).
//!
//! The layout pass: the box tree as Taffy's tree (block, flex, grid and table containers),
//! with inline formatting contexts, replaced elements and form controls laid out here.

use std::cell::Ref;
use std::rc::Rc;

use html5ever::{LocalName, local_name};
use parley::{FontContext, LayoutContext};
use style::Atom;
use style::properties::ComputedValues;
use style::values::computed::CSSPixelLength;
use style::values::computed::length_percentage::CalcLengthPercentage;
use stylo_taffy::TaffyStyloStyle;
use taffy::{
    AxisStaticEdge, AxisStaticPosition, BlockContext, CoreStyle as _, DetailedLayoutInfo,
    LayoutContainingBlock, LayoutPartialTree, MaybeMath as _, MaybeResolve as _, NodeId,
    OofCandidate, ResolveOrZero, RunMode, TraversePartialTree, TraverseTree, compute_block_layout,
    compute_cached_layout, compute_flexbox_layout, compute_grid_layout, compute_leaf_layout,
    compute_oof_layout, prelude::*,
};

use super::replaced::{
    IntrinsicSizes, ReplacedContext, compute_replaced_layout, is_replaced_element,
};
use super::table::TableTreeWrapper;
use super::tree::{BoxId, Kind, Node, SizeContainer, Special, TextBrush, Tree};
use crate::images::Decoded;

/// The default object size of replaced elements.
const DEFAULT_OBJECT_SIZE: taffy::Size<f32> = taffy::Size {
    width: 300.0,
    height: 150.0,
};

/// The side of an image whose natural size is not known (Chrome's placeholder).
const UNLOADED_SIDE: f32 = 16.0;

/// The intrinsic dimensions and default object size of a replaced element given by its tag:
/// an image without a loaded resource has none and a zero default object size; a canvas has
/// the size and ratio of its `width`/`height` (default 300×150); an inline `<svg>` has the
/// size of its absolute `width`/`height` and the ratio of its `viewBox` (else of both
/// attributes), as SVG 2 §8.2 and Chromium give them; other replaced elements (video,
/// iframe, embed) have none and the 300×150 default object size.
fn tag_intrinsic_sizes(
    tag: &LocalName,
    attr_size: taffy::Size<Option<f32>>,
    view_box: Option<&str>,
) -> (IntrinsicSizes, taffy::Size<f32>) {
    if *tag == local_name!("img") {
        return (IntrinsicSizes::default(), taffy::Size::ZERO);
    }
    if *tag == local_name!("svg") {
        let ratio = view_box
            .and_then(view_box_ratio)
            .or_else(|| Some(attr_size.width? / attr_size.height?))
            .filter(|r| r.is_finite() && *r > 0.0);
        return (
            IntrinsicSizes {
                width: attr_size.width,
                height: attr_size.height,
                ratio,
            },
            DEFAULT_OBJECT_SIZE,
        );
    }
    if *tag == local_name!("canvas") {
        let width = attr_size.width.unwrap_or(300.0);
        let height = attr_size.height.unwrap_or(150.0);
        return (
            IntrinsicSizes {
                width: Some(width),
                height: Some(height),
                ratio: Some(width / height),
            },
            DEFAULT_OBJECT_SIZE,
        );
    }
    // The controls of an audio player; without them it has no box.
    if *tag == local_name!("audio") {
        return (
            IntrinsicSizes {
                width: Some(300.0),
                height: Some(54.0),
                ratio: None,
            },
            DEFAULT_OBJECT_SIZE,
        );
    }
    (IntrinsicSizes::default(), DEFAULT_OBJECT_SIZE)
}

/// A `width`/`height` attribute as an absolute length in CSS pixels: a number, optionally
/// with `px`; a percentage, `auto` or a negative value gives none.
fn absolute_length(value: &str) -> Option<f32> {
    let value = value.trim();
    let number = value.strip_suffix("px").unwrap_or(value).trim_end();
    number
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0)
}

/// The aspect ratio of an SVG `viewBox` (`min-x min-y width height`, separated by spaces
/// or commas); none when it is malformed or a side is not a positive finite number, which
/// disables it.
fn view_box_ratio(view_box: &str) -> Option<f32> {
    let mut numbers = view_box
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f32>().ok());
    let (_, _, width, height) = (
        numbers.next()??,
        numbers.next()??,
        numbers.next()??,
        numbers.next()??,
    );
    let ratio = width / height;
    (numbers.next().is_none() && width > 0.0 && height > 0.0 && ratio.is_finite() && ratio > 0.0)
        .then_some(ratio)
}

/// Resolves a `calc()` length-percentage Taffy holds as a handle (a pointer).
pub(crate) fn resolve_calc_value(calc: taffy::CalcHandle, parent_size: f32) -> f32 {
    // SAFETY: Taffy only hands back handles it was given in a calc `CompactLength`, and
    // every such handle points to a `CalcLengthPercentage`: Stylo's (inside a computed style
    // that outlives the layout pass) or one a table context owns for as long as its style.
    #[allow(unsafe_code)]
    let calc = unsafe { &*(calc.ptr() as *const CalcLengthPercentage) };
    calc.resolve(CSSPixelLength::new(parent_size)).px()
}

/// The layout pass over a box tree.
pub(crate) struct Pass<'t> {
    pub(crate) tree: &'t mut Tree,
    pub(crate) fonts: &'t mut FontContext,
    pub(crate) layouts: &'t mut LayoutContext<TextBrush>,
}

fn id_of(node_id: NodeId) -> BoxId {
    usize::from(node_id)
}

impl Pass<'_> {
    pub(crate) fn node(&self, node_id: NodeId) -> &Node {
        &self.tree.nodes[id_of(node_id)]
    }

    fn node_mut(&mut self, node_id: NodeId) -> &mut Node {
        &mut self.tree.nodes[id_of(node_id)]
    }

    /// The style of a box laid out by the running algorithm.
    pub(crate) fn child_layout_style<'a>(
        &self,
        node: &'a Node,
    ) -> TaffyStyloStyle<&'a ComputedValues> {
        node.layout_style()
    }

    /// Runs the box's algorithm, then lays out the out-of-flow boxes it is the containing
    /// block of. Called inside the cache wrapper, so a cache hit skips both.
    fn compute_child_layout_internal(
        &mut self,
        node_id: NodeId,
        inputs: taffy::tree::LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::tree::LayoutOutput {
        let mut inputs = inputs;
        let container = self.node(node_id).size_container();
        let block_ctx = if container.is_some() {
            // A formatting context of its own, sized without its content.
            inputs.vertical_margins_are_collapsible = taffy::Line::FALSE;
            let style = self.node(node_id).layout_style();
            let empty = |inputs: taffy::LayoutInput| {
                let inputs = taffy::LayoutInput {
                    run_mode: RunMode::ComputeSize,
                    ..inputs
                };
                compute_leaf_layout(inputs, &style, resolve_calc_value, |_, _| Size::ZERO).size
            };
            if inputs.known_dimensions.width.is_none() {
                inputs.known_dimensions.width = Some(empty(inputs).width);
            }
            if container == Some(SizeContainer::Both) && inputs.known_dimensions.height.is_none() {
                inputs.known_dimensions.height = Some(empty(inputs).height);
            }
            None
        } else {
            block_ctx
        };
        let cut = self.node(node_id).most_lines().filter(|_| {
            inputs.known_dimensions.height.is_none()
                && !(inputs.run_mode == RunMode::ComputeSize
                    && inputs.axis == taffy::RequestedAxis::Horizontal)
        });
        if cut.is_some() && inputs.run_mode == RunMode::ComputeSize {
            // The lines in blocks inside it are where a full layout puts them.
            inputs.run_mode = RunMode::PerformLayout;
        }
        let mut output = self.dispatch_child_layout(node_id, inputs, block_ctx);
        if let Some(most) = cut {
            self.cut_lines(node_id, &inputs, most, &mut output);
        }
        if inputs.run_mode == RunMode::PerformLayout {
            compute_oof_layout(self, node_id, &mut output);
        }
        output
    }

    /// Ends a box after the line that `line-clamp` names. What scrolls stays as it was.
    fn cut_lines(
        &mut self,
        node_id: NodeId,
        inputs: &taffy::LayoutInput,
        most: usize,
        output: &mut taffy::LayoutOutput,
    ) {
        let style = self.node(node_id).layout_style();
        let own =
            (style.size().height).maybe_resolve(inputs.parent_size.height, resolve_calc_value);
        let least =
            (style.min_size().height).maybe_resolve(inputs.parent_size.height, resolve_calc_value);
        let below = {
            let inline = inputs.parent_size.width;
            let (p, b) = (style.padding(), style.border());
            p.bottom.resolve_or_zero(inline, resolve_calc_value)
                + b.bottom.resolve_or_zero(inline, resolve_calc_value)
        };
        let mut left = (most, None);
        if let Some(bottom) = self.cut_within(id_of(node_id), output.size.width, 0.0, &mut left)
            && own.is_none()
        {
            let cut = (bottom + below).max(least.unwrap_or(0.0));
            output.size.height = output.size.height.min(cut);
        }
    }

    /// The bottom of the last of so many lines in the blocks of `id`, whose top is at `top`, if
    /// more follow it. That line is noted for the painter. `left` is how many lines may still
    /// come, and the box and bottom of the last one that did.
    fn cut_within(
        &mut self,
        id: BoxId,
        width: f32,
        top: f32,
        left: &mut (usize, Option<(BoxId, f32)>),
    ) -> Option<f32> {
        let node = &self.tree.nodes[id];
        if node.flags.inline_root {
            let above = {
                let style = node.layout_style();
                let (p, b) = (style.padding(), style.border());
                p.top.resolve_or_zero(Some(width), resolve_calc_value)
                    + b.top.resolve_or_zero(Some(width), resolve_calc_value)
            };
            let text = self.tree.nodes[id].inline_layout.as_mut()?;
            text.cut_after = None;
            let lines = text.layout.len();
            if text.text.is_empty() && text.layout.inline_boxes().len() == 0 {
                return None;
            }
            let end = |line: usize| {
                let bottom = text.layout.get(line)?.metrics().block_max_coord;
                Some(top + above + text.block_offset + bottom / text.layout.scale())
            };
            if let Some(last) = lines.checked_sub(1).filter(|last| *last < left.0) {
                *left = (left.0 - lines, end(last).map(|bottom| (id, bottom)));
                return None;
            }
            if let Some(last) = left.0.checked_sub(1) {
                let bottom = end(last);
                text.cut_after = Some(last);
                return bottom;
            }
            // The blocks before it held all the lines.
            let (before, bottom) = left.1?;
            let text = self.tree.nodes[before].inline_layout.as_mut()?;
            text.cut_after = text.layout.len().checked_sub(1);
            return Some(bottom);
        }
        let children = node.layout_children.borrow().clone().unwrap_or_default();
        for child in children {
            let n = &self.tree.nodes[child];
            let block = n.flags.inline_root
                || matches!(taffy_display(n), Display::Block | Display::FlowRoot);
            if !block || n.is_out_of_flow() {
                continue;
            }
            let at = n.layout.unrounded;
            let bottom = self.cut_within(child, at.size.width, top + at.location.y, left);
            if bottom.is_some() {
                return bottom;
            }
        }
        None
    }

    /// A flex container whose width is not given (inline-flex, a floated or absolutely
    /// positioned flex container, a flex item that is not stretched) fits its content into the
    /// space: `max(min-content, min(max-content, available))` (CSS Sizing 3 §5.2). Taffy keeps a
    /// single line's max-content width even when it is wider than the space, so the
    /// container is laid out again at the clamped width.
    fn compute_flex_fit(
        &mut self,
        node_id: NodeId,
        inputs: taffy::tree::LayoutInput,
    ) -> taffy::tree::LayoutOutput {
        let output = compute_flexbox_layout(self, node_id, inputs);
        let (None, AvailableSpace::Definite(space)) =
            (inputs.known_dimensions.width, inputs.available_space.width)
        else {
            return output;
        };
        if output.size.width <= space + 0.5 {
            return output;
        }
        let min_content = compute_flexbox_layout(
            self,
            node_id,
            taffy::tree::LayoutInput {
                run_mode: RunMode::ComputeSize,
                available_space: Size {
                    width: AvailableSpace::MinContent,
                    ..inputs.available_space
                },
                ..inputs
            },
        )
        .size
        .width;
        let width = space.max(min_content);
        if width >= output.size.width {
            return output;
        }
        compute_flexbox_layout(
            self,
            node_id,
            taffy::tree::LayoutInput {
                known_dimensions: Size {
                    width: Some(width),
                    ..inputs.known_dimensions
                },
                ..inputs
            },
        )
    }

    fn dispatch_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: taffy::tree::LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::tree::LayoutOutput {
        let id = id_of(node_id);
        let node = &self.tree.nodes[id];

        let font_styles = node.primary_styles().map(|style| {
            use style::values::computed::font::LineHeight;
            let font_size = style.slow_clone_font_size().used_size().px();
            let line_height = match style.slow_clone_line_height() {
                LineHeight::Normal => font_size * 1.2,
                LineHeight::Number(num) => font_size * num.0,
                LineHeight::Length(value) => value.0.px(),
            };
            (font_size, line_height)
        });
        let font_size = font_styles.map(|s| s.0);
        let resolved_line_height = font_styles.map(|s| s.1);

        match node.kind {
            // Text is laid out in its inline formatting context, never alone.
            Kind::Text | Kind::Vacant => taffy::LayoutOutput::HIDDEN,
            Kind::Document => compute_block_layout(self, node_id, inputs, None),
            Kind::Element | Kind::Anonymous | Kind::Pseudo => {
                let tag = node.tag.clone();
                if &*tag == "textarea" {
                    let rows = node
                        .attr(&local_name!("rows"))
                        .and_then(|v| v.parse::<f32>().ok())
                        .unwrap_or(2.0);
                    let cols = node
                        .attr(&local_name!("cols"))
                        .and_then(|v| v.parse::<f32>().ok());
                    let output = compute_leaf_layout(
                        inputs,
                        &node.layout_style(),
                        resolve_calc_value,
                        |_known, _available| taffy::Size {
                            width: cols
                                .map(|cols| cols * font_size.unwrap_or(16.0) * 0.6)
                                .unwrap_or(300.0),
                            height: resolved_line_height.unwrap_or(16.0) * rows,
                        },
                    );
                    if inputs.run_mode == RunMode::PerformLayout {
                        let pb = {
                            let style = node.layout_style();
                            style
                                .padding()
                                .resolve_or_zero(inputs.parent_size.width, resolve_calc_value)
                                + style
                                    .border()
                                    .resolve_or_zero(inputs.parent_size.width, resolve_calc_value)
                        };
                        let content_width = (output.size.width - pb.horizontal_axis_sum()).max(0.0);
                        if matches!(node.special, Special::TextInput(_)) {
                            let layout = super::construct::control_layout(
                                self.tree,
                                self.fonts,
                                self.layouts,
                                id,
                                Some(content_width),
                            );
                            if let Special::TextInput(c) = &mut self.tree.nodes[id].special {
                                c.layout = layout;
                            }
                        }
                    }
                    return output;
                }

                if &*tag == "input" {
                    match node.attr(&local_name!("type")) {
                        Some("hidden") => return taffy::LayoutOutput::HIDDEN,
                        Some("checkbox" | "radio") => {
                            return compute_leaf_layout(
                                inputs,
                                &node.layout_style(),
                                resolve_calc_value,
                                |_known, _available| {
                                    let size = node.layout_style().size();
                                    let width = size.width.resolve_or_zero(
                                        inputs.parent_size.width,
                                        resolve_calc_value,
                                    );
                                    let height = size.height.resolve_or_zero(
                                        inputs.parent_size.height,
                                        resolve_calc_value,
                                    );
                                    let min = width.min(height);
                                    taffy::Size {
                                        width: min,
                                        height: min,
                                    }
                                },
                            );
                        }
                        kind if super::tree::text_input(kind) => {
                            let mut output = compute_leaf_layout(
                                inputs,
                                &node.layout_style(),
                                resolve_calc_value,
                                |_known, _available| taffy::Size {
                                    width: match inputs.available_space.width {
                                        AvailableSpace::Definite(limit) => limit.min(300.0),
                                        AvailableSpace::MinContent => 0.0,
                                        AvailableSpace::MaxContent => 300.0,
                                    },
                                    height: resolved_line_height.unwrap_or(16.0),
                                },
                            );
                            // Align the control's text with its label. Using the bottom edge
                            // would add the parent line's descent below every input.
                            if let Special::TextInput(text) = &node.special
                                && let Some(line) = text.layout.lines().next()
                            {
                                let style = node.layout_style();
                                let width = inputs.parent_size.width;
                                let inset =
                                    style.padding().resolve_or_zero(width, resolve_calc_value)
                                        + style.border().resolve_or_zero(width, resolve_calc_value);
                                let content = output.size.height - inset.vertical_axis_sum();
                                let offset = ((content - text.layout.height()) * 0.5).max(0.);
                                let baseline = inset.top + offset + line.metrics().baseline;
                                output.baselines = taffy::Baselines {
                                    first: Some(baseline),
                                    last: Some(baseline),
                                };
                            }
                            return output;
                        }
                        _ => {}
                    }
                }

                if is_replaced_element(&tag) {
                    // `width`/`height` attributes are already in the style (presentational
                    // hints); they are read here only where they give the intrinsic size.
                    let attr_size = taffy::Size {
                        width: node.attr(&local_name!("width")).and_then(absolute_length),
                        height: node.attr(&local_name!("height")).and_then(absolute_length),
                    };
                    let (intrinsic_sizes, default_object_size) = match &node.special {
                        Special::Image(Some(image)) => match &**image {
                            Decoded::Failed(_) => (IntrinsicSizes::default(), taffy::Size::ZERO),
                            d => {
                                let (width, height) = d.size();
                                let (width, height) = (width as f32, height as f32);
                                (
                                    IntrinsicSizes {
                                        width: Some(width),
                                        height: Some(height),
                                        ratio: Some(width / height),
                                    },
                                    DEFAULT_OBJECT_SIZE,
                                )
                            }
                        },
                        // Not loaded (views load no images): it takes up the space of a
                        // placeholder where the page gives no size, so the image and the
                        // link around it stay on the page. No ratio: a width of the page
                        // says nothing about the height.
                        Special::Image(None) if node.unloaded_image => (
                            IntrinsicSizes {
                                width: Some(UNLOADED_SIDE),
                                height: Some(UNLOADED_SIDE),
                                ratio: None,
                            },
                            DEFAULT_OBJECT_SIZE,
                        ),
                        Special::Image(None) => (IntrinsicSizes::default(), taffy::Size::ZERO),
                        _ => {
                            tag_intrinsic_sizes(&tag, attr_size, node.attr(&local_name!("viewBox")))
                        }
                    };
                    let context = ReplacedContext {
                        intrinsic_sizes,
                        default_object_size,
                    };
                    return compute_replaced_layout(
                        inputs,
                        &node.layout_style(),
                        resolve_calc_value,
                        &context,
                    );
                }

                if node.flags.table_root {
                    // The space for an absolutely positioned table never exceeds its
                    // containing block less its margins.
                    let mut inputs = inputs;
                    if node.is_out_of_flow() {
                        let margin = node
                            .layout_style()
                            .margin()
                            .resolve_or_zero(inputs.parent_size.width, resolve_calc_value);
                        let max_available = inputs
                            .parent_size
                            .maybe_sub(margin.sum_axes())
                            .maybe_max(taffy::Size::ZERO);
                        inputs.available_space = inputs.available_space.maybe_min(max_available);
                    }
                    let Special::Table(context) = &node.special else {
                        panic!("a table root without its table");
                    };
                    let context = Rc::clone(context);
                    let mut wrapper = TableTreeWrapper {
                        pass: self,
                        ctx: context,
                    };
                    let (mut output, top) = wrapper.layout_table(node_id, inputs);

                    // Absolutely positioned children take no part in the grid: their static
                    // position is the top left of the table's content box.
                    let context = wrapper.ctx;
                    if inputs.run_mode == RunMode::PerformLayout && !context.oof_children.is_empty()
                    {
                        let style = &context.style;
                        let parent_width = inputs.parent_size.width;
                        let padding = style
                            .padding
                            .resolve_or_zero(parent_width, resolve_calc_value);
                        let border = style
                            .border
                            .resolve_or_zero(parent_width, resolve_calc_value);
                        let static_position = taffy::Point {
                            x: padding.left + border.left,
                            y: top + padding.top + border.top,
                        }
                        .map(|pos| AxisStaticPosition::from_edge(pos, AxisStaticEdge::Start));
                        let in_flow = context.cells.len();
                        for (i, (child, position)) in context.oof_children.iter().enumerate() {
                            output.oof_candidates.push(OofCandidate {
                                node: NodeId::from(*child),
                                order: (in_flow + i) as u32,
                                position: *position,
                                static_position,
                            });
                        }
                    }

                    // Scrollable overflow is capped at the table's size (tables do not scroll).
                    let overflow = output.scrollable_overflow_rect;
                    output.scrollable_overflow_rect = taffy::ScrollableOverflow::new(
                        taffy::Rect {
                            left: 0.0,
                            top: 0.0,
                            right: overflow.right().min(output.size.width),
                            bottom: overflow.bottom().min(output.size.height),
                        },
                        overflow.is_reversed(),
                    );
                    return output;
                }

                if node.flags.inline_root {
                    return self.compute_inline_layout(id, inputs, block_ctx);
                }

                match taffy_display(node) {
                    Display::Block => compute_block_layout(self, node_id, inputs, block_ctx),
                    Display::FlowRoot => compute_block_layout(self, node_id, inputs, None),
                    Display::Flex => self.compute_flex_fit(node_id, inputs),
                    // Grid lanes stay off in Stylo: a grid if it ever arrives.
                    Display::Grid | Display::GridLanes => {
                        compute_grid_layout(self, node_id, inputs)
                    }
                    Display::None => taffy::LayoutOutput::HIDDEN,
                }
            }
        }
    }
}

/// The box's `display` for Taffy (block for boxes without style; button inputs are flow
/// roots).
pub(crate) fn taffy_display(node: &Node) -> Display {
    node.primary_styles()
        .map(|style| {
            let display = style.slow_clone_display();
            if node.is_button_input()
                && !matches!(
                    display.inside(),
                    style::values::specified::box_::DisplayInside::None
                        | style::values::specified::box_::DisplayInside::Contents
                )
            {
                Display::FlowRoot
            } else {
                match stylo_taffy::convert::display(display) {
                    Display::Block if node.size_container().is_some() => Display::FlowRoot,
                    display => display,
                }
            }
        })
        .unwrap_or(Display::Block)
}

impl TraversePartialTree for Pass<'_> {
    type ChildIter<'a>
        = RefCellChildIter<'a>
    where
        Self: 'a;

    fn child_ids(&self, node_id: NodeId) -> Self::ChildIter<'_> {
        let children = self.node(node_id).layout_children.borrow();
        RefCellChildIter::new(Ref::map(children, |c| c.as_deref().unwrap_or(&[])))
    }

    fn child_count(&self, node_id: NodeId) -> usize {
        self.node(node_id)
            .layout_children
            .borrow()
            .as_ref()
            .map_or(0, Vec::len)
    }

    fn get_child_id(&self, node_id: NodeId, index: usize) -> NodeId {
        let children = self.node(node_id).layout_children.borrow();
        NodeId::from(children.as_ref().map_or(0, |c| c[index]))
    }
}

impl TraverseTree for Pass<'_> {}

impl LayoutPartialTree for Pass<'_> {
    type CoreContainerStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    type CustomIdent = Atom;

    fn get_core_container_style(&self, node_id: NodeId) -> Self::CoreContainerStyle<'_> {
        self.node(node_id).layout_style()
    }

    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout) {
        self.tree.book.touched.borrow_mut().push(node_id.into());
        let node = self.node_mut(node_id);
        node.layout.unrounded = *layout;
        node.layout.placed = true;
        if let Special::Legend { border, overlap } = node.special {
            // Restore the full hit and paint box after block layout charged only
            // the part of the legend extending past the border.
            node.layout.unrounded.size.height += overlap;
            node.layout.unrounded.location.y = (border - overlap) / 2.;
        }
    }

    fn resolve_calc_value(&self, calc: taffy::CalcHandle, parent_size: f32) -> f32 {
        resolve_calc_value(calc, parent_size)
    }

    #[inline(always)]
    fn compute_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: taffy::LayoutInput,
    ) -> taffy::LayoutOutput {
        compute_cached_layout(self, node_id, inputs, |tree, node_id, inputs| {
            tree.compute_child_layout_internal(node_id, inputs, None)
        })
    }
}

impl LayoutContainingBlock for Pass<'_> {
    type OofItemStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    fn get_oof_item_style(&self, node_id: NodeId) -> Self::OofItemStyle<'_> {
        self.child_layout_style(self.node(node_id))
    }

    fn clear_hoisted_children(&mut self, node_id: NodeId) {
        let containing_block = id_of(node_id);
        let mut hoisted = self.node(node_id).hoisted_children.borrow_mut();
        for &h in hoisted.iter() {
            // A box claimed since by another containing block keeps pointing at that one.
            if let Some(n) = self.tree.nodes.get(h)
                && n.oof_containing_block.get() == Some(containing_block)
            {
                n.oof_containing_block.set(None);
            }
        }
        hoisted.clear();
    }

    fn add_hoisted_children(&mut self, node_id: NodeId, hoisted: &[NodeId]) {
        let containing_block = id_of(node_id);
        self.node(node_id)
            .hoisted_children
            .borrow_mut()
            .extend(hoisted.iter().copied().map(id_of));
        for &h in hoisted {
            self.node(h)
                .oof_containing_block
                .set(Some(containing_block));
        }
    }

    fn get_detailed_layout_info(&self, node_id: NodeId) -> &DetailedLayoutInfo<Atom> {
        &self.node(node_id).detailed_layout_info
    }
}

impl taffy::CacheTree for Pass<'_> {
    #[inline]
    fn cache_get(
        &self,
        node_id: NodeId,
        inputs: &taffy::LayoutInput,
    ) -> Option<taffy::LayoutOutput> {
        let out = self.node(node_id).layout.cached(inputs);
        if out.is_some() && inputs.run_mode == taffy::RunMode::PerformLayout {
            // A hit, reset by the next layout.
            self.tree.book.touched.borrow_mut().push(node_id.into());
        }
        out
    }

    #[inline]
    fn cache_store(
        &mut self,
        node_id: NodeId,
        inputs: &taffy::LayoutInput,
        output: taffy::LayoutOutput,
    ) {
        if inputs.run_mode == taffy::RunMode::PerformLayout {
            self.tree.book.touched.borrow_mut().push(node_id.into());
        }
        let n = self.node_mut(node_id);
        let lines = n.inline_layout.is_some() || matches!(n.special, Special::TextInput(_));
        n.layout.store(inputs, output, lines);
        // Measuring re-broke the box's lines: its ancestors' cached final layouts would never
        // lay it out again, so they do not count either until laid out.
        if lines && inputs.run_mode == taffy::RunMode::ComputeSize {
            let mut up = n.layout_parent.get();
            while let Some(p) = up {
                let p = &mut self.tree.nodes[p];
                if p.layout.remeasured {
                    break;
                }
                p.layout.remeasured = true;
                up = p.layout_parent.get();
            }
        }
    }

    #[inline]
    fn cache_clear(&mut self, node_id: NodeId) {
        self.node_mut(node_id).layout.clear();
    }
}

impl taffy::LayoutBlockContainer for Pass<'_> {
    type BlockContainerStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    type BlockItemStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_block_child_style(&self, child_node_id: NodeId) -> Self::BlockItemStyle<'_> {
        self.child_layout_style(self.node(child_node_id))
    }

    #[inline(always)]
    fn compute_block_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: taffy::LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::LayoutOutput {
        let mut inputs = inputs;
        let node = self.node(node_id);
        let legend = matches!(node.special, Special::Legend { .. });
        let block_ctx = if legend { None } else { block_ctx };
        if legend && node.layout_style().size().width.is_auto() {
            inputs.known_dimensions.width = None;
        }
        let mut output = compute_cached_layout(self, node_id, inputs, |tree, node_id, inputs| {
            tree.compute_child_layout_internal(node_id, inputs, block_ctx)
        });
        if let Special::Legend { border, overlap } = &mut self.node_mut(node_id).special {
            let shared = output.size.height.min(*border);
            if inputs.run_mode == RunMode::PerformLayout {
                *overlap = shared;
            }
            output.size.height -= shared;
        }
        output
    }
}

impl taffy::LayoutFlexboxContainer for Pass<'_> {
    type FlexboxContainerStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    type FlexboxItemStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node_id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_flexbox_child_style(&self, child_node_id: NodeId) -> Self::FlexboxItemStyle<'_> {
        self.child_layout_style(self.node(child_node_id))
    }
}

impl taffy::LayoutGridContainer for Pass<'_> {
    type GridContainerStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    type GridItemStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: NodeId) -> Self::GridContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_grid_child_style(&self, child_node_id: NodeId) -> Self::GridItemStyle<'_> {
        self.child_layout_style(self.node(child_node_id))
    }

    fn set_detailed_grid_info(&mut self, node_id: NodeId, info: taffy::DetailedGridInfo<Atom>) {
        self.node_mut(node_id).detailed_layout_info = DetailedLayoutInfo::Grid(Box::new(info));
    }
}

/// Iterates a box's layout children while they are borrowed.
pub(crate) struct RefCellChildIter<'a> {
    items: Ref<'a, [BoxId]>,
    idx: usize,
}

impl<'a> RefCellChildIter<'a> {
    fn new(items: Ref<'a, [BoxId]>) -> Self {
        Self { items, idx: 0 }
    }
}

impl Iterator for RefCellChildIter<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        let id = *self.items.get(self.idx)?;
        self.idx += 1;
        Some(NodeId::from(id))
    }
}

#[cfg(test)]
mod tests {
    use super::{absolute_length, view_box_ratio};

    #[test]
    fn svg_size_attributes_are_absolute_lengths_only() {
        assert_eq!(absolute_length("24"), Some(24.0));
        assert_eq!(absolute_length(" 24px "), Some(24.0));
        assert_eq!(absolute_length("50%"), None);
        assert_eq!(absolute_length("auto"), None);
        assert_eq!(absolute_length("-3"), None);
        assert_eq!(absolute_length("1em"), None);
        assert_eq!(absolute_length("NaN"), None);
        assert_eq!(absolute_length("inf"), None);
    }

    #[test]
    fn a_view_box_gives_its_ratio_unless_malformed() {
        assert_eq!(view_box_ratio("0 0 10 5"), Some(2.0));
        assert_eq!(view_box_ratio("0,0, 8 ,2"), Some(4.0));
        assert_eq!(view_box_ratio("0 0 0 10"), None);
        assert_eq!(view_box_ratio("0 0 10"), None);
        assert_eq!(view_box_ratio("0 0 10 5 1"), None);
        assert_eq!(view_box_ratio("a b c d"), None);
        assert_eq!(view_box_ratio("0 0 NaN 1"), None);
        assert_eq!(view_box_ratio("0 0 inf 1"), None);
    }
}
