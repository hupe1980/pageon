//! The box tree: one node per rendered element, text, pseudo-element and anonymous block,
//! built from pageon's document (flat tree) with the styler's styles. Layout state (Taffy's
//! cache and results, inline layouts) lives on its nodes.

use foldhash::{HashMap, HashMapExt as _};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};

use html5ever::{LocalName, local_name};
use pageon_dom::{Dom, NodeData, NodeId};
use style::properties::ComputedValues;
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc;
use style::values::computed::Display;

use crate::images::{Decoded, Images};

/// A box's index in [`Tree::nodes`].
pub(crate) type BoxId = usize;

/// The deepest nesting laid out as written (deeper elements are flattened onto that level).
/// Layout recurses per level; debug builds use far larger frames, so they flatten earlier to
/// survive a 2 MiB thread stack (Rust's default for spawned threads).
pub(crate) const MAX_DEPTH: usize = if cfg!(debug_assertions) { 96 } else { 200 };

/// What a box is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The document: the root of the tree, laid out as a block.
    Document,
    /// An element of the document.
    Element,
    /// A text node of the document (or a pseudo-element's generated text).
    Text,
    /// A block wrapping inline content among blocks (CSS 2 anonymous block box).
    Anonymous,
    /// A `::before` or `::after` pseudo-element.
    Pseudo,
    /// No box: an id the current build does not use (see [`Ids`]).
    Vacant,
}

/// What a box is for, across layouts: its id stays the same while the key exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    /// The box of a document node (element, text, the document).
    Dom(NodeId),
    /// A box made for another one: `::before` (0) and `::after` (1) of an element, the
    /// generated text of a pseudo-element (2), a button input's label (3), the anonymous
    /// blocks of a container (16 and up, in order).
    Child(BoxId, u32),
}

/// Box ids kept across the layouts of a document: a box keeps its id while its key exists,
/// so a layout can take over the previous layout's state for boxes that did not change.
#[derive(Default)]
pub(crate) struct Ids {
    map: HashMap<Key, BoxId>,
    /// Ids no box used in the last build.
    free: Vec<BoxId>,
    bound: BoxId,
}

impl Ids {
    fn alloc(&mut self, key: Key, nodes: &[Node], epoch: u32) -> BoxId {
        // Taken: placed in this build already.
        let taken = |id: BoxId| {
            nodes
                .get(id)
                .is_some_and(|n| n.kind != Kind::Vacant && n.epoch == epoch)
        };
        if let Some(&id) = self.map.get(&key)
            && !taken(id)
        {
            return id;
        }
        let id = loop {
            match self.free.pop() {
                Some(id) if !taken(id) => break id,
                Some(_) => {}
                None => {
                    self.bound += 1;
                    break self.bound - 1;
                }
            }
        };
        self.map.insert(key, id);
        id
    }

    /// After a build: keys without a box are forgotten and their ids freed.
    pub(crate) fn finish(&mut self, nodes: &[Node]) {
        let used = |id: BoxId| nodes.get(id).is_some_and(|n| n.kind != Kind::Vacant);
        self.map.retain(|_, id| used(*id));
        self.free = (0..self.bound).rev().filter(|&i| !used(i)).collect();
    }

    /// Ids held: by keys and free.
    pub(crate) fn held(&self) -> usize {
        self.map.len() + self.free.len()
    }
}

/// What the last layout took over from the one before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReuseStats {
    /// Boxes whose layout state (results and cache) was carried over.
    pub reused: usize,
    /// Boxes laid out without it.
    pub fresh: usize,
    /// Inline formatting contexts shaped.
    pub shaped: usize,
    /// Inline formatting contexts whose shaped text was carried over.
    pub kept: usize,
    /// Boxes taken with their unchanged subtree, without being built again.
    pub adopted: usize,
}

/// The brush of a span of text: the box whose style it has.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct TextBrush {
    pub(crate) id: BoxId,
}

impl TextBrush {
    pub(crate) fn from_id(id: BoxId) -> Self {
        Self { id }
    }
}

/// An inline formatting context: its text and Parley layout.
#[derive(Clone, Default)]
pub(crate) struct TextLayout {
    pub(crate) text: String,
    pub(crate) layout: parley::Layout<TextBrush>,
    /// Document-space fragment unions for dense inline contexts, built on demand.
    pub(crate) span_bounds: RefCell<Option<HashMap<BoxId, crate::Rect>>>,
    /// Block-axis offset (CSS px) of the line boxes from the top of the content box
    /// (`align-content`).
    pub(crate) block_offset: f32,
    /// The line after which `line-clamp` cuts, of this box or of one around it.
    pub(crate) cut_after: Option<usize>,
    /// The out-of-flow positions for which an inline span above an inline box is a
    /// containing block (`SPAN_*_CB`); the inline root claims those boxes in its place.
    pub(crate) span_cb_flags: stylo_taffy::StyleFlags,
    /// The boxes in the text (atomic inlines, floats, absolutely positioned boxes) in tree
    /// order, each with its byte offset in [`Self::text`].
    pub(crate) boxes: Vec<InlineItem>,
}

/// A box in an inline formatting context's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InlineItem {
    pub(crate) id: BoxId,
    /// The byte offset in the text: Parley's for atomic inlines and floats, the caret position
    /// for absolutely positioned boxes (Parley does not see those).
    pub(crate) text_index: usize,
    pub(crate) kind: InlineItemKind,
}

/// How a box takes part in an inline formatting context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InlineItemKind {
    /// An atomic inline: a Parley inline box.
    Inline,
    /// A float: a Parley floated box, placed while lines break.
    Floated,
    /// An absolutely positioned box: its static position is the caret at its offset.
    Absolute,
}

/// A list item's marker.
#[derive(Debug, Clone, PartialEq, Hash)]
pub(crate) enum Marker {
    Char(char),
    String(String),
}

/// Where a list item's marker goes.
#[derive(Clone)]
pub(crate) enum ListItemLayoutPosition {
    Inside,
    /// Outside markers do not participate in inline layout. Shape once on first paint.
    Outside(std::cell::OnceCell<Box<parley::Layout<TextBrush>>>),
}

/// A list item's marker and its layout.
#[derive(Clone)]
pub(crate) struct ListItemLayout {
    pub(crate) marker: Marker,
    pub(crate) position: ListItemLayoutPosition,
}

/// A form control's text (its value or label), laid out on its own.
#[derive(Clone)]
pub(crate) struct ControlText {
    /// The text shown (secrets as bullets; a password's value as bullets).
    pub(crate) text: String,
    pub(crate) multiline: bool,
    pub(crate) layout: parley::Layout<TextBrush>,
    /// Vertical scroll of a multi-line control's text (CSS px).
    pub(crate) scroll: f32,
}

/// Data some elements have by their kind.
#[derive(Default)]
pub(crate) enum Special {
    #[default]
    None,
    /// An image (`<img>`, `<input type=image>`): the decoded image, when known.
    Image(Option<Arc<Decoded>>),
    /// An inline `<svg>`, parsed when painted, measured or hit.
    Svg(std::rc::Rc<crate::inline_svg::InlineSvg>),
    /// A text control (`<input>` of a text type, `<textarea>`).
    TextInput(Box<ControlText>),
    /// A checkbox or radio button: checked.
    Checkbox(bool),
    /// A `<progress>` or `<meter>`: how much of it is filled (0 to 1).
    Bar(f64),
    /// The rendered legend shares vertical space with the fieldset's top border.
    Legend { border: f32, overlap: f32 },
    /// A table's grid (set by construction).
    Table(std::rc::Rc<super::table::TableContext>),
    /// A frame's document, laid out on its own (`<iframe>`).
    SubDocument(Box<crate::Layout>),
}

/// Layout results and Taffy's cache.
#[derive(Clone, Default)]
pub(crate) struct LayoutData {
    /// Taffy's cache, made when the box is first laid out: boxes travel between layouts,
    /// and its 400 bytes would travel with them.
    pub(crate) cache: Option<Box<taffy::Cache>>,
    /// Baselines of measurements in `cache`: Taffy keeps only a measurement's size, so a
    /// cached measurement of a box with baselines (an inline-block in a line) would come back
    /// without them. The most recent few, by their exact inputs.
    pub(crate) measured: Vec<(taffy::LayoutInput, taffy::tree::Baselines)>,
    /// A box that keeps line state of its own (Parley lines, its atomic inlines' places), or
    /// one of its layout descendants, was measured since this box's final layout: measuring
    /// re-broke the lines, so the cached final layout no longer matches them and does not
    /// count.
    pub(crate) remeasured: bool,
    /// This layout answered the box's final layout from a previous layout's cache: its
    /// descendants were not laid out again and keep their results.
    pub(crate) hit: std::cell::Cell<bool>,
    /// This layout computed the box's final layout (its cached final layout is this one's).
    pub(crate) performed: bool,
    /// This layout placed the box (set its unrounded layout).
    pub(crate) placed: bool,
    /// The box's document position (unrounded) when its rounded results were made: they
    /// still hold while it is there and its subtree was not laid out again.
    pub(crate) rounded_at: Option<(f32, f32)>,
    pub(crate) unrounded: taffy::Layout,
    pub(crate) layout: taffy::Layout,
    /// Content scroll offset (CSS px).
    pub(crate) scroll: kurbo::Vec2,
}

/// Measurements whose baselines are kept beside Taffy's cache (its measure entries hold 9).
const MEASURED: usize = 8;

impl LayoutData {
    /// A result from the cache, complete with baselines: a measurement of a box that has
    /// baselines counts only when its baselines were kept for these exact inputs.
    pub(crate) fn cached(&self, inputs: &taffy::LayoutInput) -> Option<taffy::LayoutOutput> {
        if self.remeasured && inputs.run_mode == taffy::RunMode::PerformLayout {
            return None;
        }
        let mut out = self.cache.as_ref()?.get(inputs)?;
        match inputs.run_mode {
            taffy::RunMode::ComputeSize if !self.measured.is_empty() => {
                out.baselines = self.measured.iter().find(|(i, _)| i == inputs)?.1;
            }
            taffy::RunMode::PerformLayout => self.hit.set(!self.performed),
            _ => {}
        }
        Some(out)
    }

    /// Stores a result, keeping a measurement's baselines. `lines`: the box keeps line state
    /// of its own, which this computation changed.
    pub(crate) fn store(
        &mut self,
        inputs: &taffy::LayoutInput,
        out: taffy::LayoutOutput,
        lines: bool,
    ) {
        match inputs.run_mode {
            taffy::RunMode::PerformLayout => {
                self.remeasured = false;
                self.performed = true;
                self.hit.set(false);
            }
            taffy::RunMode::ComputeSize => self.remeasured |= lines,
            taffy::RunMode::PerformHiddenLayout => {}
        }
        let baselines = out.baselines;
        self.cache.get_or_insert_default().store(inputs, out);
        if inputs.run_mode == taffy::RunMode::ComputeSize
            && (baselines.first.is_some() || baselines.last.is_some())
        {
            self.measured.retain(|(i, _)| i != inputs);
            if self.measured.len() == MEASURED {
                self.measured.remove(0);
            }
            self.measured.push((*inputs, baselines));
        }
    }

    /// Clears the cache.
    pub(crate) fn clear(&mut self) {
        if let Some(c) = &mut self.cache {
            c.clear();
        }
        self.measured.clear();
        self.remeasured = false;
    }
}

/// Construction state of a box.
#[derive(Debug, Clone, Copy, Default, Hash)]
pub(crate) struct Flags {
    /// Lays out its content as one inline formatting context (Parley).
    pub(crate) inline_root: bool,
    /// A table laid out on Taffy's grid.
    pub(crate) table_root: bool,
    /// The table grid already reserved this cell's borders as track gutters.
    pub(crate) collapsed_cell: bool,
}

/// The axes a query container's size is independent of its content on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SizeContainer {
    /// `container-type: inline-size`.
    Inline,
    /// `container-type: size`.
    Both,
}

/// A box.
pub(crate) struct Node {
    pub(crate) id: BoxId,
    pub(crate) key: Key,
    /// What the box's layout depends on inside its subtree (0 before construction ends).
    pub(crate) sig: u64,
    /// The document node it is for (`None` for anonymous blocks, pseudo-elements and their
    /// text).
    pub(crate) dom: Option<NodeId>,
    pub(crate) kind: Kind,
    /// The element's local name (`div` for anonymous blocks and pseudo-elements).
    pub(crate) tag: LocalName,
    /// Attributes layout reads (`type`, `rows`, `cols`, `width`, `height`, `start`,
    /// `reversed`, `value`, `colspan`, `rowspan`, `span`); secrets as bullets.
    pub(crate) attrs: Vec<(LocalName, String)>,
    /// A text box's text (secrets as bullets).
    pub(crate) text: String,
    /// Computed style (elements, anonymous blocks, pseudo-elements; `None` for text).
    pub(crate) style: Option<Arc<ComputedValues>>,
    /// The parent in the flat tree (an anonymous block's or pseudo-element's element).
    pub(crate) parent: Option<BoxId>,
    /// Children in the flat tree (elements and text).
    pub(crate) children: Vec<BoxId>,
    pub(crate) before: Option<BoxId>,
    pub(crate) after: Option<BoxId>,
    /// The parent in the box tree (anonymous blocks and inline roots included).
    pub(crate) layout_parent: Cell<Option<BoxId>>,
    /// Children in the box tree: what Taffy lays out (set by construction).
    pub(crate) layout_children: RefCell<Option<Vec<BoxId>>>,
    /// Out-of-flow boxes this box is the containing block of (Taffy's out-of-flow pass);
    /// their locations are relative to this box's border box.
    pub(crate) hoisted_children: RefCell<Vec<BoxId>>,
    /// For a hoisted box: the box whose `hoisted_children` holds it.
    pub(crate) oof_containing_block: Cell<Option<BoxId>>,
    pub(crate) flags: Flags,
    /// An image not loaded that has a source, or a text alternative: a placeholder.
    pub(crate) unloaded_image: bool,
    /// Inside an inline `<svg>`: placed by its shapes, not by layout.
    pub(crate) in_svg: bool,
    /// A list, or a box between a list and its items: the items in it are the list's.
    pub(crate) in_list: bool,
    pub(crate) special: Special,
    /// An inline root's layout.
    pub(crate) inline_layout: Option<Box<TextLayout>>,
    pub(crate) list_item: Option<Box<ListItemLayout>>,
    pub(crate) layout: LayoutData,
    pub(crate) detailed_layout_info: taffy::DetailedLayoutInfo<style::Atom>,
    // Paint
    /// Children in paint order (set by the paint tree): layout children (and out-of-flow
    /// boxes hoisted here) other than those lifted into a stacking context.
    pub(crate) paint_children: RefCell<Option<Vec<BoxId>>>,
    /// For a stacking-context root: the z-indexed boxes painted with it.
    pub(crate) stacking_context: std::cell::OnceCell<Box<super::paint::StackingContext>>,
    /// How far a sticky box is from its place in the flow ([`super::sticky`]).
    pub(crate) shift: Cell<kurbo::Vec2>,
    /// The resolved 2D transform (device px), if any.
    pub(crate) transform: Cell<Option<kurbo::Affine>>,
    /// The border box united with the descendants' (transformed) overflow, relative to the
    /// border box (device px).
    pub(crate) scrollable_overflow: Cell<kurbo::Rect>,
    /// Decoded `background-image` layers (`None` for non-`url()` or unknown images).
    pub(crate) background_images: Vec<Option<Arc<Decoded>>>,
    /// Decoded `mask-image` layers (`None` for non-`url()` or unknown images).
    pub(crate) mask_images: Vec<Option<Arc<Decoded>>>,
    // Layout pass
    /// Construction reached this box's pseudo-elements: only then are they boxes (pseudo-elements
    /// of boxes construction never reaches are dropped after it).
    pub(crate) pseudos_flushed: bool,
    // Kept across builds: a box stays in its slot and is renewed in place.
    /// The build that placed this box ([`Tree::epoch`]); older: left from a previous build.
    pub(crate) epoch: u32,
    /// The box's signature and kind in the previous build (0 and vacant: new box).
    pub(crate) prev_sig: u64,
    pub(crate) prev_kind: Kind,
    /// The previous build's inline layout and special data, for construction and the
    /// take-over to keep.
    pub(crate) prev_inline: Option<Box<TextLayout>>,
    pub(crate) prev_special: Special,
    /// The previous build's style, held until the take-over: the new style is compared with
    /// it (by pointer first, and a freed style's address could go to a new style).
    pub(crate) prev_style: Option<Arc<ComputedValues>>,
    /// The style's identity for signatures: kept while the style's values stay the same
    /// (Stylo makes new styles for a whole subtree when an ancestor recascades, mostly with
    /// equal values), new otherwise ([`style_tokens`]).
    pub(crate) style_token: u64,
    /// Taken as it was from the previous build, with its subtree: nothing in the subtree
    /// changed ([`Tree::adopt`]). Construction and signatures skip it.
    pub(crate) adopted: bool,
    /// A floated box is in the subtree (below this box, set with the signature): layout
    /// beside floats needs looking at only there.
    pub(crate) floats_below: bool,
    /// Depth in the document (boxes deeper than `MAX_DEPTH` are placed higher).
    pub(crate) depth: u32,
}

impl Node {
    pub(crate) fn new(id: BoxId, kind: Kind, dom: Option<NodeId>) -> Self {
        Self {
            id,
            key: Key::Child(usize::MAX, 0),
            sig: 0,
            dom,
            kind,
            tag: LocalName::from(""),
            attrs: Vec::new(),
            text: String::new(),
            style: None,
            parent: None,
            children: Vec::new(),
            before: None,
            after: None,
            layout_parent: Cell::new(None),
            layout_children: RefCell::new(None),
            hoisted_children: RefCell::new(Vec::new()),
            oof_containing_block: Cell::new(None),
            flags: Flags::default(),
            unloaded_image: false,
            in_svg: false,
            in_list: false,
            special: Special::None,
            inline_layout: None,
            list_item: None,
            layout: LayoutData::default(),
            detailed_layout_info: taffy::DetailedLayoutInfo::None,
            paint_children: RefCell::new(None),
            stacking_context: std::cell::OnceCell::new(),
            shift: Cell::default(),
            transform: Cell::new(None),
            scrollable_overflow: Cell::new(kurbo::Rect::ZERO),
            background_images: Vec::new(),
            mask_images: Vec::new(),
            pseudos_flushed: false,
            epoch: 0,
            prev_sig: 0,
            prev_kind: Kind::Vacant,
            prev_inline: None,
            prev_special: Special::None,
            prev_style: None,
            style_token: 0,
            adopted: false,
            floats_below: false,
            depth: 0,
        }
    }

    /// Makes the box in this slot a new box for `key` in build `epoch`, in place: buffers
    /// keep their memory. The box that was here for the same key leaves its signature, kind,
    /// inline layout and special data as `prev_*`, and its layout state (results, cache, grid
    /// details, out-of-flow bookkeeping) for the take-over; a box for another key leaves
    /// nothing.
    pub(crate) fn renew(
        &mut self,
        id: BoxId,
        key: Key,
        kind: Kind,
        dom: Option<NodeId>,
        epoch: u32,
    ) {
        let carry = self.key == key && self.kind != Kind::Vacant;
        let Self {
            id: my_id,
            key: my_key,
            sig,
            dom: my_dom,
            kind: my_kind,
            tag,
            attrs,
            text,
            style,
            parent,
            children,
            before,
            after,
            layout_parent,
            layout_children,
            hoisted_children,
            oof_containing_block,
            flags,
            unloaded_image,
            in_svg,
            in_list,
            special,
            inline_layout,
            list_item,
            layout,
            detailed_layout_info,
            paint_children,
            stacking_context,
            shift,
            transform,
            scrollable_overflow,
            background_images,
            mask_images,
            pseudos_flushed,
            epoch: my_epoch,
            prev_sig,
            prev_kind,
            prev_inline,
            prev_special,
            prev_style,
            style_token,
            adopted,
            floats_below,
            depth,
        } = self;
        if carry {
            *prev_sig = *sig;
            *prev_kind = *my_kind;
            *prev_inline = inline_layout.take();
            *prev_special = std::mem::replace(special, Special::None);
        } else {
            *prev_sig = 0;
            *prev_kind = Kind::Vacant;
            *prev_inline = None;
            *prev_special = Special::None;
            *style_token = 0;
            *inline_layout = None;
            *special = Special::None;
            layout.clear();
            layout.unrounded = taffy::Layout::new();
            layout.layout = taffy::Layout::new();
            layout.rounded_at = None;
            layout.scroll = kurbo::Vec2::ZERO;
            *detailed_layout_info = taffy::DetailedLayoutInfo::None;
            hoisted_children.get_mut().clear();
            oof_containing_block.set(None);
        }
        *my_id = id;
        *my_key = key;
        *sig = 0;
        *my_dom = dom;
        *my_kind = kind;
        *tag = LocalName::from("");
        attrs.clear();
        text.clear();
        *prev_style = style.take();
        *parent = None;
        children.clear();
        *before = None;
        *after = None;
        layout_parent.set(None);
        *layout_children.get_mut() = None;
        *flags = Flags::default();
        *unloaded_image = false;
        *in_svg = false;
        *in_list = false;
        *list_item = None;
        *paint_children.get_mut() = None;
        *stacking_context = std::cell::OnceCell::new();
        shift.set(kurbo::Vec2::ZERO);
        transform.set(None);
        scrollable_overflow.set(kurbo::Rect::ZERO);
        background_images.clear();
        mask_images.clear();
        *pseudos_flushed = false;
        *my_epoch = epoch;
        *adopted = false;
        *floats_below = false;
        *depth = 0;
    }

    pub(crate) fn attr(&self, name: &LocalName) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn has_attr(&self, name: &LocalName) -> bool {
        self.attr(name).is_some()
    }

    pub(crate) fn inline_alt(&self) -> Option<&str> {
        if self.tag == local_name!("img") {
            self.attr(&local_name!("alt"))
        } else {
            None
        }
    }

    pub(crate) fn primary_styles(&self) -> Option<&Arc<ComputedValues>> {
        self.style.as_ref()
    }

    /// The computed `display` (`None` for text); button inputs are blockified (`inline-block`
    /// or `block`).
    pub(crate) fn display_style(&self) -> Option<Display> {
        let display = self.style.as_ref()?.slow_clone_display();
        Some(if self.is_button_input() {
            stylo_taffy::convert::button_input_display(display)
        } else {
            display
        })
    }

    /// `<input type=button|submit|reset>`.
    pub(crate) fn is_button_input(&self) -> bool {
        self.is(&local_name!("input"))
            && matches!(
                self.attr(&local_name!("type")),
                Some("button" | "submit" | "reset")
            )
    }

    /// The axes on which the box is a query container: its size there does not depend on its
    /// content. Replaced elements and tables keep theirs.
    pub(crate) fn size_container(&self) -> Option<SizeContainer> {
        use style::values::computed::ContainerType;
        let kind = *self.primary_styles()?.get_box().get_container_type();
        if kind.is_normal()
            || self.flags.table_root
            || super::replaced::is_replaced_element(&self.tag)
        {
            None
        } else if kind.intersects(ContainerType::SIZE) {
            Some(SizeContainer::Both)
        } else if kind.intersects(ContainerType::INLINE_SIZE) {
            Some(SizeContainer::Inline)
        } else {
            None
        }
    }

    pub(crate) fn is_element(&self) -> bool {
        matches!(self.kind, Kind::Element | Kind::Anonymous | Kind::Pseudo)
    }

    pub(crate) fn is(&self, tag: &LocalName) -> bool {
        self.kind == Kind::Element && &self.tag == tag
    }

    pub(crate) fn final_layout(&self) -> &taffy::Layout {
        &self.layout.layout
    }

    pub(crate) fn unrounded_layout(&self) -> &taffy::Layout {
        &self.layout.unrounded
    }

    /// How many lines the box shows before its style cuts it, as browsers do for the legacy
    /// box alone.
    pub(crate) fn most_lines(&self) -> Option<usize> {
        use style::values::generics::Optional;
        use style::values::specified::box_::DisplayInside;
        let style = self.primary_styles()?;
        let Optional::Some(lines) = &style.get_box().line_clamp.max_lines.lines else {
            return None;
        };
        let inside = style.slow_clone_display().inside();
        (inside == DisplayInside::FlowRoot).then(|| usize::try_from(lines.0).ok())?
    }

    pub(crate) fn is_inline_root(&self) -> bool {
        self.flags.inline_root
    }

    /// Taffy's view of the style (replaced elements and buttons are flagged).
    pub(crate) fn layout_style(&self) -> stylo_taffy::TaffyStyloStyle<&ComputedValues> {
        let style = self
            .style
            .as_deref()
            .unwrap_or_else(|| panic!("layout style of a box without style"));
        let mut flags = stylo_taffy::StyleFlags::empty();
        if self.kind == Kind::Element {
            if super::replaced::is_replaced_element(&self.tag) {
                flags |= stylo_taffy::StyleFlags::IS_REPLACED;
            }
            if self.tag == local_name!("button") {
                flags |= stylo_taffy::StyleFlags::IS_BUTTON;
            }
            if self.is_button_input() {
                flags |= stylo_taffy::StyleFlags::IS_BUTTON_INPUT;
            }
        }
        if let Some(inline) = &self.inline_layout {
            flags |= inline.span_cb_flags;
        }
        stylo_taffy::TaffyStyloStyle::new(style, flags)
    }

    /// Whether the box is out of flow (absolutely or fixed positioned, and rendered): Taffy
    /// positions it from its containing block's hoisted children.
    pub(crate) fn is_out_of_flow(&self) -> bool {
        self.style.as_ref().is_some_and(|s| {
            let b = s.get_box();
            stylo_taffy::convert::position(b.position).is_out_of_flow()
                && stylo_taffy::convert::display(b.display) != taffy::Display::None
        })
    }

    /// Where the box is in its containing block, as painted.
    pub(crate) fn position(&self) -> kurbo::Vec2 {
        let at = self.layout.layout.location;
        kurbo::Vec2::new(f64::from(at.x), f64::from(at.y)) + self.shift.get()
    }

    pub(crate) fn scroll_offset(&self) -> kurbo::Vec2 {
        self.layout.scroll
    }
}

/// The box tree of a document.
pub(crate) struct Tree {
    pub(crate) nodes: Vec<Node>,
    /// Ids kept across layouts.
    pub(crate) ids: Ids,
    /// The build number: boxes placed in this build carry it.
    pub(crate) epoch: u32,
    pub(crate) stats: ReuseStats,
    /// Boxes laid out beside floats outside them (by id): their cached layout holds those
    /// floats' exclusions, so the next layout cannot take it over.
    pub(crate) floated: Vec<bool>,
    /// The modal dialog on top: what is outside it is inert.
    pub(crate) modal: Option<NodeId>,
    /// Whether an element has `inert`, asked once: most pages have none.
    pub(crate) has_inert: std::cell::OnceCell<bool>,
    /// Boxes by document node.
    pub(crate) by_dom: ByDom,
    /// Decoded images (`<img>`, CSS backgrounds), by absolute URL.
    pub(crate) images: Option<Images>,
    /// Image URLs the document uses that `images` does not know.
    pub(crate) wanted: Vec<String>,
    /// How many known images were used.
    pub(crate) applied: usize,
    /// Image lookups of this layout by URL as written (pages repeat icons on many boxes).
    pub(crate) looked_up: HashMap<String, Option<Arc<Decoded>>>,
    pub(crate) base: Option<url::Url>,
    /// What the build read besides the document and styles (images, redactions, base URL):
    /// another value next time and nothing is adopted.
    pub(crate) inputs: u64,
    /// While building: per document node (by index), whether it changed ([`DIRTY`]) or a
    /// flat-tree descendant did ([`BELOW`]). Empty: nothing is adopted.
    pub(crate) dirty: Vec<u8>,
    pub(crate) book: Book,
}

/// What keeps the passes of a layout to the boxes that changed.
#[derive(Default)]
pub(crate) struct Book {
    /// Boxes placed (renewed or new) by this build.
    pub(crate) placed: Vec<BoxId>,
    /// Boxes whose state for one layout (cache hit, laid out, placed, scrolled) a layout set:
    /// the next one resets only these.
    pub(crate) touched: std::cell::RefCell<Vec<BoxId>>,
    /// Boxes that are not vacant after the last build.
    pub(crate) live: usize,
    /// Of those, the slots this build placed a box in.
    pub(crate) reused: usize,
    /// Adopted element boxes.
    pub(crate) adopted_elements: usize,
    /// The layout children placed boxes had before: a box no layout lists again may keep a
    /// layout parent that does not hold it.
    pub(crate) orphans: Vec<BoxId>,
    /// An image uses an image map.
    pub(crate) maps: bool,
    /// Elements the styler restyled since the previous build without layout damage (a new
    /// color, background, shadow, opacity): their boxes keep their style tokens.
    pub(crate) repainted: foldhash::HashSet<NodeId>,
}

/// The node itself changed (attributes, children, text, state, styles).
const DIRTY: u8 = 1;
/// A flat-tree descendant changed.
const BELOW: u8 = 2;

/// Marks what `damage` names and, up the flat tree (through shadow roots to their hosts),
/// its ancestors. A change at or under a shadow host's light child can move it to another
/// slot: the host's slots are marked too.
fn mark_dirty(dom: &Dom, damage: &crate::Damage, dirty: &mut Vec<u8>) {
    dirty.resize(dom.index_bound(), 0);
    let mut hosts: Vec<NodeId> = Vec::new();
    let mut work: Vec<NodeId> = damage
        .nodes()
        .iter()
        .copied()
        .chain(damage.restyled().iter().map(|c| c.element))
        .collect();
    let up = |n: NodeId| dom.host(n).or_else(|| dom.parent(n));
    while let Some(n) = work.pop() {
        let i = n.index() as usize;
        if dom.get(n).is_none() || i >= dirty.len() || dirty[i] & DIRTY != 0 {
            continue;
        }
        dirty[i] |= DIRTY;
        for host in [Some(n), dom.parent(n)].into_iter().flatten() {
            if let Some(root) = dom.shadow_root(host)
                && !hosts.contains(&host)
            {
                hosts.push(host);
                work.extend(dom.traverse(root).filter_map(|e| match e {
                    pageon_dom::Edge::Enter(s) if dom.get(s).is_some_and(|n| n.is_html("slot")) => {
                        Some(s)
                    }
                    _ => None,
                }));
            }
        }
        // Up the flat tree: a host's light child is under its slot there (and under the
        // host in the document).
        let mut starts = vec![n];
        while let Some(start) = starts.pop() {
            if dom
                .parent(start)
                .is_some_and(|h| dom.shadow_root(h).is_some())
                && let Some(slot) = dom.assigned_slot(start)
            {
                starts.push(slot);
            }
            if start != n {
                // A slot: under it in the flat tree.
                let j = start.index() as usize;
                if j >= dirty.len() || dirty[j] != 0 {
                    continue;
                }
                dirty[j] |= BELOW;
            }
            let mut a = up(start);
            while let Some(p) = a {
                let j = p.index() as usize;
                if j >= dirty.len() || dirty[j] != 0 {
                    break;
                }
                dirty[j] |= BELOW;
                if dom.parent(p).is_some_and(|h| dom.shadow_root(h).is_some())
                    && let Some(slot) = dom.assigned_slot(p)
                {
                    starts.push(slot);
                }
                a = up(p);
            }
        }
    }
}

/// What a build takes besides the document.
pub(crate) struct Build<'a> {
    /// The previous tree of the page: its box ids are kept, unchanged boxes take over its
    /// layout state (with `reuse`), and its allocations are reused (a large page lays out
    /// many times; fresh multi-megabyte allocations each time pile up in the allocator).
    pub(crate) recycle: std::cell::RefCell<Option<Tree>>,
    /// Take over the previous tree's layout state for unchanged boxes.
    pub(crate) reuse: bool,
    pub(crate) styler: &'a pageon_style::Styler,
    pub(crate) images: Option<&'a Images>,
    pub(crate) redact: &'a [String],
    pub(crate) base: &'a str,
    pub(crate) viewport: crate::Viewport,
    /// Elements by `id`, indexed once when an inline `<svg>` first refers outside itself.
    pub(crate) ids: std::cell::RefCell<Option<std::collections::HashMap<String, NodeId>>>,
    /// What changed since the previous tree was built (with `reuse`): unchanged subtrees
    /// are adopted as they are. `None`: unknown.
    pub(crate) damage: Option<&'a crate::Damage>,
}

impl Build<'_> {
    /// The inputs besides document and styles ([`Tree::inputs`]).
    fn inputs(&self) -> u64 {
        use std::hash::{BuildHasher as _, Hash as _, Hasher as _};
        let mut h = foldhash::fast::FixedState::with_seed(0x1a70_0b5e).build_hasher();
        self.images.map(Images::generation).hash(&mut h);
        self.redact.hash(&mut h);
        self.base.hash(&mut h);
        h.finish()
    }
}

/// Elements whose box, or whose children's boxes, construction makes its own way: never
/// adopted, and their children neither.
const SPECIAL_TAGS: [&str; 19] = [
    "fieldset", "legend", "details", "summary", "button", "select", "option", "optgroup",
    "datalist", "input", "textarea", "img", "iframe", "svg", "video", "audio", "canvas", "object",
    "embed",
];

/// Whether an element counts the list items in it.
pub(crate) fn is_list(tag: &LocalName) -> bool {
    matches!(
        *tag,
        local_name!("ol") | local_name!("ul") | local_name!("menu")
    )
}

/// Attributes layout reads.
const ATTRS: [&str; 18] = [
    "contenteditable",
    "id",
    "for",
    "disabled",
    "type",
    "rows",
    "cols",
    "width",
    "height",
    "start",
    "reversed",
    "value",
    "colspan",
    "rowspan",
    "span",
    "viewBox",
    "inert",
    "role",
];

pub(crate) fn redact<'a>(text: &'a str, secrets: &[String]) -> Cow<'a, str> {
    let mut out = Cow::Borrowed(text);
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        if out.contains(s.as_str()) {
            out = out
                .replace(s.as_str(), &"•".repeat(s.chars().count()))
                .into();
        }
    }
    out
}

/// How much of a `<progress>` or `<meter>` is filled (0 to 1).
fn filled(node: &pageon_dom::Node) -> f64 {
    let read = |name: &str| {
        let v = node.attr(name)?.trim().parse::<f64>().ok()?;
        v.is_finite().then_some(v)
    };
    let start = read("min").filter(|_| node.is_html("meter")).unwrap_or(0.0);
    let end = read("max").filter(|&e| e > start).unwrap_or(start + 1.0);
    ((read("value").unwrap_or(start) - start) / (end - start)).clamp(0.0, 1.0)
}

/// The URL an `<img>` (its `src`, else its 1x `srcset` candidate) or an image `<input>` (its
/// `src`) shows.
pub fn image_url(node: &pageon_dom::Node) -> Option<String> {
    let src = node.attr("src").filter(|s| !s.trim().is_empty());
    if node.is_html("input") {
        return node.attr("src").map(str::to_string);
    }
    let srcset = node.attr("srcset").filter(|s| !s.trim().is_empty());
    src.map(str::to_string)
        .or_else(|| srcset.and_then(srcset_1x))
}

fn srcset_1x(srcset: &str) -> Option<String> {
    let candidates: Vec<(&str, Option<&str>)> = srcset
        .split(',')
        .filter_map(|c| {
            let mut parts = c.split_whitespace();
            Some((parts.next()?, parts.next()))
        })
        .collect();
    candidates
        .iter()
        .find(|(_, d)| matches!(d, None | Some("1x")))
        .or(candidates.first())
        .map(|(u, _)| (*u).to_string())
}

/// The state of an `<input>` for its `type`: in any case, and text when it names none.
fn input_type(kind: &str) -> &'static str {
    const TYPES: [&str; 22] = [
        "hidden",
        "text",
        "search",
        "tel",
        "url",
        "email",
        "password",
        "date",
        "month",
        "week",
        "time",
        "datetime-local",
        "number",
        "range",
        "color",
        "checkbox",
        "radio",
        "file",
        "submit",
        "image",
        "reset",
        "button",
    ];
    TYPES
        .into_iter()
        .find(|t| t.eq_ignore_ascii_case(kind))
        .unwrap_or("text")
}

/// Whether an `<input>` of this [`input_type`] is a box with its value as text.
pub(crate) fn text_input(kind: Option<&str>) -> bool {
    !matches!(
        kind,
        Some(
            "hidden"
                | "range"
                | "color"
                | "checkbox"
                | "radio"
                | "file"
                | "submit"
                | "image"
                | "reset"
                | "button"
        )
    )
}

/// Boxes by document node: a table by node slot, holding the node's handle so a removed
/// node's handle finds nothing once its slot is reused. Lookups and inserts index, no hashing.
#[derive(Default, Clone)]
pub(crate) struct ByDom(Vec<(NodeId, u32)>);

impl ByDom {
    const NONE: u32 = u32::MAX;

    /// The box of `id`, if it has one.
    pub(crate) fn get(&self, id: NodeId) -> Option<BoxId> {
        match self.0.get(id.index() as usize) {
            Some(&(n, b)) if n == id && b != Self::NONE => Some(b as BoxId),
            _ => None,
        }
    }

    pub(crate) fn insert(&mut self, id: NodeId, b: BoxId) {
        let i = id.index() as usize;
        if self.0.len() <= i {
            self.0.resize(i + 1, (id, Self::NONE));
        }
        self.0[i] = (id, b as u32);
    }

    /// Empties the table for a document with `bound` node slots.
    pub(crate) fn reset(&mut self, bound: usize, any: NodeId) {
        self.0.clear();
        self.0.resize(bound, (any, Self::NONE));
    }

    /// Every box with a document node.
    #[cfg(test)]
    pub(crate) fn values(&self) -> impl Iterator<Item = BoxId> + '_ {
        self.0
            .iter()
            .filter(|e| e.1 != Self::NONE)
            .map(|e| e.1 as BoxId)
    }
}

impl Tree {
    /// Builds the tree of the rendered part of `dom`'s flat tree with the styler's styles.
    pub(crate) fn build(dom: &Dom, b: &Build<'_>) -> Self {
        // Box ids from the previous tree; its nodes stay for the reuse after construction.
        // The previous tree's boxes stay in their slots and are renewed in place; without
        // reuse they are dropped and ids start over.
        let (mut ids, mut nodes, mut by_dom, floated, epoch, inputs, mut dirty, mut book) =
            match b.recycle.borrow_mut().as_mut() {
                Some(prev) => (
                    std::mem::take(&mut prev.ids),
                    std::mem::take(&mut prev.nodes),
                    std::mem::take(&mut prev.by_dom),
                    std::mem::take(&mut prev.floated),
                    prev.epoch.wrapping_add(1).max(1),
                    prev.inputs,
                    std::mem::take(&mut prev.dirty),
                    std::mem::take(&mut prev.book),
                ),
                None => (
                    Ids::default(),
                    Vec::new(),
                    ByDom::default(),
                    Vec::new(),
                    1,
                    0,
                    Vec::new(),
                    Book::default(),
                ),
            };
        // The document box is always 0: ids of another document start over.
        let fresh = !b.reuse || ids.map.get(&Key::Dom(dom.root())).is_none_or(|&r| r != 0);
        if fresh {
            ids = Ids::default();
            nodes.clear();
            book = Book::default();
        }
        book.placed.clear();
        book.orphans.clear();
        book.repainted.clear();
        if let Some(d) = b.damage.filter(|d| d.is_known()) {
            let relaid: foldhash::HashSet<NodeId> = d
                .restyled()
                .iter()
                .filter(|c| c.layout)
                .map(|c| c.element)
                .collect();
            book.repainted.extend(
                d.restyled()
                    .iter()
                    .filter(|c| !c.layout && !relaid.contains(&c.element))
                    .map(|c| c.element),
            );
        }
        book.reused = 0;
        book.adopted_elements = 0;
        // Unchanged subtrees are adopted when what changed is known and nothing else the
        // build reads did.
        let adopt = !fresh && inputs == b.inputs() && b.damage.is_some_and(crate::Damage::is_known);
        dirty.clear();
        by_dom.reset(dom.index_bound(), dom.root());
        // About one box per node, and a few anonymous ones.
        let estimate = dom.index_bound() + dom.index_bound() / 8;
        nodes.reserve(estimate.saturating_sub(nodes.capacity()));
        let mut t = Self {
            modal: None,
            has_inert: std::cell::OnceCell::new(),
            nodes,
            ids,
            epoch,
            stats: ReuseStats::default(),
            floated,
            by_dom,
            images: b.images.cloned(),
            wanted: Vec::new(),
            applied: 0,
            looked_up: HashMap::new(),
            base: url::Url::parse(b.base).ok(),
            inputs: b.inputs(),
            dirty,
            book,
        };
        let root = t.place_new(Key::Dom(dom.root()), Kind::Document, Some(dom.root()));
        t.by_dom.insert(dom.root(), root);
        // Slot assignment, once per host.
        let mut slotted: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for (host, _) in dom.shadow_hosts() {
            for (c, s) in dom.slot_assignments(host) {
                slotted.entry(s).or_default().push(c);
            }
        }
        if let Some(damage) = b.damage.filter(|_| adopt) {
            mark_dirty(dom, damage, &mut t.dirty);
        }
        // Depth-first in document order, without recursion (pages nest arbitrarily deep).
        let mut work: Vec<(NodeId, BoxId, usize)> =
            dom.children(dom.root()).map(|c| (c, root, 1)).collect();
        work.reverse();
        while let Some((id, parent, depth)) = work.pop() {
            if let Some((me, kids)) = t.add(dom, b, &slotted, id, parent, depth) {
                work.extend(kids.into_iter().rev().map(|c| (c, me, depth + 1)));
            }
        }
        t
    }

    /// Adds a box under the id of `key` (kept from earlier layouts).
    /// Places a new box for `key` (its slot renewed in place, or a new one) and returns its
    /// id; the caller fills it in.
    pub(crate) fn place_new(&mut self, key: Key, kind: Kind, dom: Option<NodeId>) -> BoxId {
        let id = self.ids.alloc(key, &self.nodes, self.epoch);
        while self.nodes.len() <= id {
            self.nodes
                .push(Node::new(self.nodes.len(), Kind::Vacant, None));
        }
        // After a build every box that is not vacant is live: this slot held one.
        self.book.reused += usize::from(self.nodes[id].kind != Kind::Vacant);
        if let Some(old) = self.nodes[id].layout_children.get_mut().take() {
            self.book.orphans.extend(old);
        }
        self.nodes[id].renew(id, key, kind, dom, self.epoch);
        self.book.placed.push(id);
        id
    }

    /// The previous box of element `id` when it can be taken with its subtree as it is:
    /// nothing at or under `id` changed ([`mark_dirty`]), the box was under the same parent
    /// at the same depth, and it is a block-level box in flow whose parent builds it the same
    /// way whatever its siblings are (no table, list, fieldset or form control around it).
    fn adoptable(&self, id: NodeId, parent: BoxId, depth: usize) -> Option<BoxId> {
        use style::values::specified::box_::{DisplayInside, DisplayOutside};
        if self.dirty.get(id.index() as usize) != Some(&0) || depth > MAX_DEPTH {
            return None;
        }
        let &old = self.ids.map.get(&Key::Dom(id))?;
        let n = self.nodes.get(old)?;
        if n.kind != Kind::Element
            || n.epoch == self.epoch
            || n.dom != Some(id)
            || n.depth as usize != depth
            || n.parent != Some(parent)
        {
            return None;
        }
        let flow = |s: &ComputedValues| {
            let d = s.get_box().display;
            !d.is_list_item()
                && matches!(
                    d.inside(),
                    DisplayInside::Flow
                        | DisplayInside::FlowRoot
                        | DisplayInside::Flex
                        | DisplayInside::Grid
                )
        };
        let style = n.style.as_ref()?;
        let b = style.get_box();
        if b.display.outside() != DisplayOutside::Block
            || !flow(style)
            || b.position.is_absolutely_positioned()
            || b.float != style::values::computed::Float::None
            || SPECIAL_TAGS.contains(&&*n.tag)
        {
            return None;
        }
        let p = &self.nodes[parent];
        // The items in it are numbered with the list's.
        if p.in_list {
            return None;
        }
        let fits = match p.kind {
            Kind::Document => true,
            Kind::Element => {
                !SPECIAL_TAGS.contains(&&*p.tag)
                    && p.style.as_deref().is_some_and(|s| {
                        flow(s) && s.get_box().display.outside() != DisplayOutside::None
                    })
            }
            _ => false,
        };
        fits.then_some(old)
    }

    /// Takes box `old` and its subtree (pseudo-elements and anonymous boxes included) into
    /// this build as they are, under `parent`: their signatures, shaped text and layout
    /// state stay; paint state is made again per layout.
    fn adopt(&mut self, dom: &Dom, old: BoxId, parent: BoxId) {
        let epoch = self.epoch;
        let mut stack = vec![old];
        let mut images = Vec::new();
        while let Some(x) = stack.pop() {
            let n = &mut self.nodes[x];
            if n.epoch == epoch {
                continue;
            }
            n.epoch = epoch;
            n.adopted = true;
            n.prev_sig = n.sig;
            n.prev_kind = n.kind;
            // Written only when there is something to drop (most boxes have nothing).
            if n.prev_inline.is_some() {
                n.prev_inline = None;
            }
            if !matches!(n.prev_special, Special::None) {
                n.prev_special = Special::None;
            }
            if n.prev_style.is_some() {
                n.prev_style = None;
            }
            if n.paint_children.get_mut().is_some() {
                *n.paint_children.get_mut() = None;
            }
            if n.stacking_context.get().is_some() {
                n.stacking_context = std::cell::OnceCell::new();
            }
            n.shift.set(kurbo::Vec2::ZERO);
            n.transform.set(None);
            n.scrollable_overflow.set(kurbo::Rect::ZERO);
            n.background_images.clear();
            n.mask_images.clear();
            // Document-space unions: the subtree may have moved.
            if let Some(t) = n.inline_layout.as_mut()
                && t.span_bounds.get_mut().is_some()
            {
                *t.span_bounds.get_mut() = None;
            }
            match n.special {
                // A frame's document is embedded after each layout.
                Special::SubDocument(_) => n.special = Special::None,
                Special::Image(_) => images.extend(n.dom),
                _ => {}
            }
            if let Some(d) = n.dom {
                self.by_dom.insert(d, x);
            }
            stack.extend(n.children.iter().copied());
            stack.extend(n.before);
            stack.extend(n.after);
            if let Some(l) = n.layout_children.get_mut() {
                stack.extend(l.iter().copied());
            }
            self.stats.adopted += 1;
            self.book.adopted_elements += usize::from(n.is_element());
        }
        // The images the subtree shows count as used, and unknown ones as wanted.
        for d in images {
            if let Some(url) = dom.get(d).and_then(image_url) {
                self.image(&url);
            }
        }
        self.nodes[parent].children.push(old);
    }

    /// After construction: slots no box of this build took become vacant (their old boxes
    /// and state dropped), and ids without a box are freed.
    pub(crate) fn finish(&mut self) {
        let epoch = self.epoch;
        // Boxes of the last build neither placed again nor adopted: their slots go vacant.
        let stale = self.book.live > self.stats.adopted + self.book.reused;
        if stale {
            for (i, n) in self.nodes.iter_mut().enumerate() {
                if n.epoch != epoch && n.kind != Kind::Vacant {
                    *n = Node::new(i, Kind::Vacant, None);
                }
            }
        }
        // What construction did not take is not kept for another build.
        for &id in &self.book.placed {
            self.nodes[id].prev_inline = None;
        }
        self.book.live = self.stats.adopted + self.book.placed.len();
        // No slot went vacant: the ids' keys and free list are as allocation left them.
        if stale {
            self.ids.finish(&self.nodes);
        }
    }

    /// Flat-tree children of `id`: a host's shadow tree, a slot's assigned nodes (else its
    /// fallback), otherwise its children.
    fn flat_children(dom: &Dom, slotted: &HashMap<NodeId, Vec<NodeId>>, id: NodeId) -> Vec<NodeId> {
        if let Some(root) = dom.shadow_root(id) {
            return dom.children(root).collect();
        }
        if let Some(mine) = slotted.get(&id) {
            return mine.clone();
        }
        dom.children(id).collect()
    }

    /// Adds the box of `id` under `parent`; an element whose children are rendered returns
    /// its box and those children.
    fn add(
        &mut self,
        dom: &Dom,
        b: &Build<'_>,
        slotted: &HashMap<NodeId, Vec<NodeId>>,
        id: NodeId,
        parent: BoxId,
        depth: usize,
    ) -> Option<(BoxId, Vec<NodeId>)> {
        let node = dom.get(id)?;
        match &node.data {
            NodeData::Text(text) => {
                // Text directly in a closed <details> is not rendered (only the summary is).
                if self.nodes[parent].is(&local_name!("details"))
                    && !self.nodes[parent].has_attr(&LocalName::from("open"))
                {
                    return None;
                }
                let t = self.place_new(Key::Dom(id), Kind::Text, Some(id));
                let n = &mut self.nodes[t];
                n.text.push_str(&redact(text, b.redact));
                n.parent = Some(parent);
                self.by_dom.insert(id, t);
                self.nodes[parent].children.push(t);
                None
            }
            NodeData::Element { name, attrs, .. } => {
                if let Some(old) = self.adoptable(id, parent, depth) {
                    self.adopt(dom, old, parent);
                    return None;
                }
                let styles = b.styler.element_styles(dom, id)?;
                let style = styles.get_primary().cloned()?;
                let local = name.local.clone();
                let me = self.place_new(Key::Dom(id), Kind::Element, Some(id));
                let n = &mut self.nodes[me];
                n.attrs.extend(
                    attrs
                        .iter()
                        .filter(|a| ATTRS.contains(&&*a.qual_name().local))
                        .map(|a| {
                            (
                                a.qual_name().local.clone(),
                                redact(&a.value, b.redact).into_owned(),
                            )
                        }),
                );
                if local == local_name!("input")
                    && let Some((_, kind)) =
                        n.attrs.iter_mut().find(|(k, _)| *k == local_name!("type"))
                {
                    *kind = input_type(kind).to_string();
                }
                // `open` on <details> decides whether its text is shown.
                if local == local_name!("details") && node.attr("open").is_some() {
                    n.attrs.push((LocalName::from("open"), String::new()));
                }
                n.tag = local.clone();
                n.parent = Some(parent);
                n.depth = u32::try_from(depth).unwrap_or(u32::MAX);
                let undisplayed = style.slow_clone_display().is_none();
                let item = style.get_box().display.is_list_item();
                n.style = Some(style);
                let p = &self.nodes[parent];
                let in_svg = p.in_svg || matches!(p.special, Special::Svg(_));
                let in_list = is_list(&local) || (p.in_list && !item);
                self.nodes[me].in_svg = in_svg;
                self.nodes[me].in_list = in_list;
                self.by_dom.insert(id, me);
                // Deeper than MAX_DEPTH: laid out as a child of the ancestor at that depth.
                let mut at = parent;
                if depth > MAX_DEPTH {
                    at = self.nodes[parent].parent.unwrap_or(parent);
                    self.nodes[me].parent = Some(at);
                }
                self.nodes[at].children.push(me);
                if undisplayed {
                    return None;
                }
                self.special(dom, b, id, me, &local, node);
                // Pseudo-elements with generated content.
                for (pseudo, before) in
                    [(PseudoElement::Before, true), (PseudoElement::After, false)]
                {
                    let Some(ps) = styles.pseudos.get(&pseudo).cloned() else {
                        continue;
                    };
                    let text = super::construct::content_text(&ps);
                    let pid =
                        self.place_new(Key::Child(me, u32::from(!before)), Kind::Pseudo, None);
                    let p = &mut self.nodes[pid];
                    p.tag = local_name!("div");
                    p.parent = Some(me);
                    p.style = Some(ps);
                    if let Some(text) = text {
                        let tid = self.place_new(Key::Child(pid, 2), Kind::Text, None);
                        let tn = &mut self.nodes[tid];
                        tn.text = text;
                        tn.parent = Some(pid);
                        self.nodes[pid].children.push(tid);
                    }
                    if before {
                        self.nodes[me].before = Some(pid);
                    } else {
                        self.nodes[me].after = Some(pid);
                    }
                }
                // A button input's label: its value as a text child.
                if self.nodes[me].is_button_input() {
                    let value = dom
                        .control(id)
                        .and_then(|c| c.value.clone())
                        .or_else(|| node.attr("value").map(str::to_string))
                        .or_else(|| match self.nodes[me].attr(&local_name!("type")) {
                            Some("submit") => Some("Submit".into()),
                            Some("reset") => Some("Reset".into()),
                            _ => None,
                        });
                    if let Some(value) = value {
                        let tid = self.place_new(Key::Child(me, 3), Kind::Text, None);
                        let tn = &mut self.nodes[tid];
                        tn.text = redact(&value, b.redact).into_owned();
                        tn.parent = Some(me);
                        self.nodes[me].children.push(tid);
                    }
                }
                // Replaced content: an input's or textarea's children, a sheet's text, an
                // image's or frame's fallback are not rendered.
                if matches!(&*local, "input" | "textarea" | "style" | "img" | "iframe") {
                    return None;
                }
                Some((me, Self::flat_children(dom, slotted, id)))
            }
            _ => None,
        }
    }

    /// Data an element has by its kind: images, control text, checked state.
    fn special(
        &mut self,
        dom: &Dom,
        b: &Build<'_>,
        id: NodeId,
        me: BoxId,
        local: &LocalName,
        node: &pageon_dom::Node,
    ) {
        let state = dom.control(id);
        match &**local {
            "svg"
                if node.namespace() == Some(pageon_dom::Namespace::Svg)
                    && !self.nodes[me].in_svg =>
            {
                let root = self.nodes[me]
                    .style
                    .as_ref()
                    .map(|st| crate::inline_svg::root_attrs(st))
                    .unwrap_or_default();
                let mut find = |want: &str| {
                    let mut ids = b.ids.borrow_mut();
                    ids.get_or_insert_with(|| {
                        let mut map = std::collections::HashMap::new();
                        for e in dom.traverse(dom.root()) {
                            if let pageon_dom::Edge::Enter(n) = e
                                && let Some(v) = dom.get(n).and_then(|x| x.attr("id"))
                            {
                                map.entry(v.to_string()).or_insert(n);
                            }
                        }
                        map
                    })
                    .get(want)
                    .copied()
                };
                let before = match &self.nodes[me].prev_special {
                    Special::Svg(s) => Some(s),
                    _ => None,
                };
                let svg =
                    crate::inline_svg::InlineSvg::new(dom, id, &root, b.redact, &mut find, before);
                self.nodes[me].special = Special::Svg(svg);
            }
            "img" => {
                // A pending or failed image keeps its box. Only copy alternative
                // text into the layout tree when no source was supplied.
                let src = node.attr("src").filter(|s| !s.trim().is_empty());
                let srcset = node.attr("srcset").filter(|s| !s.trim().is_empty());
                if src.is_none()
                    && srcset.is_none()
                    && let Some(alt) = node.attr("alt").filter(|s| !s.is_empty())
                {
                    self.nodes[me]
                        .attrs
                        .push((local_name!("alt"), redact(alt, b.redact).into_owned()));
                }
                let image = image_url(node).and_then(|s| self.image(&s));
                self.book.maps |= node.attr("usemap").is_some();
                self.nodes[me].unloaded_image = image.is_none()
                    && (node.attr("alt").is_some_and(|a| !a.trim().is_empty())
                        || image_url(node).is_some_and(|s| !self.image_failed(&s)));
                self.nodes[me].special = Special::Image(image);
            }
            "input" => {
                let kind = node.attr("type").map(input_type);
                match kind {
                    Some("checkbox" | "radio") => {
                        let checked = state
                            .and_then(|c| c.checked)
                            .unwrap_or_else(|| node.attr("checked").is_some());
                        self.nodes[me].special = Special::Checkbox(checked);
                    }
                    Some("image") => {
                        let image = image_url(node).and_then(|s| self.image(&s));
                        self.nodes[me].special = Special::Image(image);
                    }
                    _ if text_input(kind) => {
                        let value = state
                            .and_then(|c| c.value.clone())
                            .or_else(|| node.attr("value").map(str::to_string))
                            .unwrap_or_default();
                        let mut text = redact(&value, b.redact).into_owned();
                        if kind == Some("password") {
                            text = "•".repeat(text.chars().count());
                        }
                        self.nodes[me].special = Special::TextInput(Box::new(ControlText {
                            text,
                            multiline: false,
                            layout: parley::Layout::new(),
                            scroll: 0.0,
                        }));
                    }
                    _ => {}
                }
            }
            "progress" | "meter" => {
                self.nodes[me].special = Special::Bar(filled(node));
            }
            "textarea" => {
                let value = state.and_then(|c| c.value.clone()).unwrap_or_else(|| {
                    dom.children(id)
                        .filter_map(|c| match dom.get(c).map(|n| &n.data) {
                            Some(NodeData::Text(t)) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect()
                });
                self.nodes[me].special = Special::TextInput(Box::new(ControlText {
                    text: redact(&value, b.redact).into_owned(),
                    multiline: true,
                    layout: parley::Layout::new(),
                    scroll: 0.0,
                }));
            }
            _ => {}
        }
    }

    /// Whether the image was asked for and could not be loaded.
    fn image_failed(&self, url: &str) -> bool {
        self.images.as_ref().is_some_and(|images| {
            let abs = match &self.base {
                Some(b) => b.join(url),
                None => url::Url::parse(url),
            };
            abs.is_ok_and(|a| matches!(images.get(a.as_str()), Some(Decoded::Failed(_))))
        })
    }

    /// A decoded image by URL relative to the document, recording URLs not known yet.
    pub(crate) fn image(&mut self, url: &str) -> Option<Arc<Decoded>> {
        // Without images nothing is asked for: no URL to resolve.
        let images = self.images.as_ref()?;
        if let Some(found) = self.looked_up.get(url) {
            self.applied += usize::from(found.is_some());
            return found.clone();
        }
        let abs = match &self.base {
            Some(b) => b.join(url).ok().map(|u| u.to_string()),
            None => url::Url::parse(url).ok().map(|u| u.to_string()),
        };
        let found = match abs.as_ref().map(|a| (images.get(a), a)) {
            Some((Some(Decoded::Failed(_)), _)) | None => None,
            Some((Some(d), _)) => Some(Arc::new(d.clone())),
            Some((None, a)) => {
                if !self.wanted.contains(a) {
                    self.wanted.push(a.clone());
                }
                None
            }
        };
        self.applied += usize::from(found.is_some());
        self.looked_up.insert(url.to_string(), found.clone());
        found
    }

    /// A tree with only the document (a layout that failed).
    pub(crate) fn empty() -> Self {
        let mut t = Self {
            nodes: Vec::new(),
            ids: Ids::default(),
            epoch: 1,
            stats: ReuseStats::default(),
            floated: Vec::new(),
            modal: None,
            has_inert: std::cell::OnceCell::new(),
            by_dom: ByDom::default(),
            images: None,
            wanted: Vec::new(),
            applied: 0,
            looked_up: HashMap::new(),
            base: None,
            inputs: 0,
            dirty: Vec::new(),
            book: Book::default(),
        };
        t.place_new(Key::Child(usize::MAX, 0), Kind::Document, None);
        t
    }

    pub(crate) fn root(&self) -> BoxId {
        0
    }
}

/// Computes every box's signature, children first: what its layout depends on inside its
/// subtree (identity, style, attributes, text, layout-relevant state, list marker,
/// construction flags, children). Equal signatures in two builds mean construction made the
/// same boxes and Taffy sees the same inputs from inside the subtree.
pub(crate) fn sign(tree: &mut Tree) {
    style_tokens(tree);
    // Placed boxes start without one (`Node::renew`); adopted boxes keep theirs: nothing in
    // their subtrees changed.
    let mut stack = vec![(tree.root(), false)];
    while let Some((id, done)) = stack.pop() {
        if done {
            let sig = node_sig(tree, id);
            let mut below = false;
            sig_children(&tree.nodes[id], |c| {
                let n = &tree.nodes[c];
                below |= n.floats_below
                    || n.primary_styles()
                        .is_some_and(|s| s.get_box().float != style::values::computed::Float::None);
            });
            let n = &mut tree.nodes[id];
            n.sig = sig;
            n.floats_below = below;
            continue;
        }
        if tree.nodes[id].sig != 0 {
            continue;
        }
        stack.push((id, true));
        sig_children(&tree.nodes[id], |c| {
            if tree.nodes[c].sig == 0 {
                stack.push((c, false));
            }
        });
    }
}

/// The boxes a box's signature covers: its children, pseudo-elements and layout children.
fn sig_children(n: &Node, mut f: impl FnMut(BoxId)) {
    n.children.iter().copied().for_each(&mut f);
    n.before.into_iter().chain(n.after).for_each(&mut f);
    if let Some(l) = n.layout_children.borrow().as_ref() {
        l.iter().copied().for_each(&mut f);
    }
}

/// Gives each box a style token ([`Node::style_token`]): its previous one while its style
/// has the same values as the previous build's or changed only in what layout does not read
/// (Stylo's restyle damage: repaint, stacking contexts), else a new one (this build's epoch and the
/// box's id: unique). Runs again harmlessly (the same tokens come out).
fn style_tokens(tree: &mut Tree) {
    let epoch = tree.epoch;
    for &id in &tree.book.placed {
        // The styler found no layout damage in the restyle of its element (a pseudo-element's
        // is its element's).
        let element = match tree.nodes[id].kind {
            Kind::Pseudo => tree.nodes[id].parent.and_then(|p| tree.nodes[p].dom),
            _ => tree.nodes[id].dom,
        };
        let repainted = element.is_some_and(|e| tree.book.repainted.contains(&e));
        let n = &mut tree.nodes[id];
        if n.kind == Kind::Vacant {
            continue;
        }
        let same = n.style_token != 0
            && match (&n.style, &n.prev_style) {
                (Some(a), Some(b)) => repainted || same_values(a, b),
                _ => false,
            };
        if !same {
            n.style_token = match n.style {
                Some(_) => (u64::from(epoch) << 32) | n.id as u64,
                None => 0,
            };
        }
    }
}

/// A style's flags without those only paint reads (author-specified colors, backgrounds and
/// shadows, being under `opacity: 0`).
fn layout_flags(s: &ComputedValues) -> style::computed_value_flags::ComputedValueFlags {
    use style::computed_value_flags::ComputedValueFlags as F;
    s.flags
        - (F::HAS_AUTHOR_OR_USER_SPECIFIED_TEXT_COLOR
            | F::HAS_AUTHOR_OR_USER_SPECIFIED_BORDER_BACKGROUND
            | F::HAS_AUTHOR_OR_USER_SPECIFIED_TEXT_SHADOW
            | F::IS_IN_OPACITY_ZERO_SUBTREE)
}

/// Whether two styles have the same values for layout: struct by struct, by pointer first
/// (Stylo shares unchanged structs), then by value. What layout does not read is left out:
/// `color` and border colors (text is shaped with box ids for brushes; paint reads colors
/// from the styles it has), backgrounds, outlines and effects.
fn same_values(a: &ComputedValues, b: &ComputedValues) -> bool {
    let (ta, tb) = (a.get_inherited_text(), b.get_inherited_text());
    let text = std::ptr::eq(ta, tb)
        || ta == tb
        || (ta.color != tb.color && {
            let mut t = ta.clone();
            t.color = tb.color;
            t == *tb
        });
    // Border colors are painted only (Stylo counts them as layout damage).
    let (ba, bb) = (a.get_border(), b.get_border());
    let border = std::ptr::eq(ba, bb) || ba == bb || {
        let mut x = ba.clone();
        x.border_top_color = bb.border_top_color.clone();
        x.border_right_color = bb.border_right_color.clone();
        x.border_bottom_color = bb.border_bottom_color.clone();
        x.border_left_color = bb.border_left_color.clone();
        x == *bb
    };
    macro_rules! same {
        ($($get:ident),*) => {
            $((std::ptr::eq(a.$get(), b.$get()) || a.$get() == b.$get()))&&*
        };
    }
    // Backgrounds, outlines and effects (opacity, shadows, filters) are painted only.
    std::ptr::eq(a, b)
        || (text
            && border
            && a.writing_mode == b.writing_mode
            && layout_flags(a) == layout_flags(b)
            && a.effective_zoom == b.effective_zoom
            && same!(
                get_box,
                get_position,
                get_font,
                get_inherited_box,
                get_margin,
                get_padding,
                get_text,
                get_list,
                get_table,
                get_inherited_table,
                get_column,
                get_counters,
                get_ui,
                get_inherited_ui,
                get_svg,
                get_inherited_svg
            ))
}

fn node_sig(tree: &Tree, id: BoxId) -> u64 {
    use std::hash::{BuildHasher as _, Hash as _, Hasher as _};
    let n = &tree.nodes[id];
    let mut h = foldhash::fast::FixedState::with_seed(0x5160_1a70).build_hasher();
    n.key.hash(&mut h);
    (n.kind as u8).hash(&mut h);
    n.tag.hash(&mut h);
    n.attrs.hash(&mut h);
    n.text.hash(&mut h);
    // An anonymous block's style comes from its container's.
    let style_token = match n.kind {
        Kind::Anonymous => n.parent.map_or(0, |p| tree.nodes[p].style_token),
        _ => n.style_token,
    };
    style_token.hash(&mut h);
    match &n.special {
        Special::None => 0u8.hash(&mut h),
        // Layout reads an image's intrinsic size, not its pixels.
        Special::Image(Some(d)) => match &**d {
            Decoded::Failed(_) => 2u8.hash(&mut h),
            d => (1u8, d.size()).hash(&mut h),
        },
        Special::Image(None) => 3u8.hash(&mut h),
        // Its size comes from attributes and style, both hashed above.
        Special::Svg(_) => 4u8.hash(&mut h),
        Special::TextInput(c) => (5u8, &c.text, c.multiline).hash(&mut h),
        Special::Checkbox(c) => (6u8, *c).hash(&mut h),
        // How far it is filled changes no size.
        Special::Bar(_) => 10u8.hash(&mut h),
        Special::Legend { .. } => 7u8.hash(&mut h),
        Special::Table(_) => 8u8.hash(&mut h),
        Special::SubDocument(_) => 9u8.hash(&mut h),
    }
    if let Some(l) = &n.list_item {
        l.marker.hash(&mut h);
        matches!(l.position, ListItemLayoutPosition::Inside).hash(&mut h);
    }
    n.flags.hash(&mut h);
    sig_children(n, |c| tree.nodes[c].sig.hash(&mut h));
    h.finish().max(1)
}

impl std::ops::Index<BoxId> for Tree {
    type Output = Node;
    fn index(&self, i: BoxId) -> &Node {
        &self.nodes[i]
    }
}

impl std::ops::IndexMut<BoxId> for Tree {
    fn index_mut(&mut self, i: BoxId) -> &mut Node {
        &mut self.nodes[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pageon_dom::{ParseOptions, parse_document};

    fn tree(html: &str, redact: &[String]) -> Tree {
        with_build(html, redact, Tree::build)
    }

    fn with_build<T>(
        html: &str,
        redact: &[String],
        f: impl FnOnce(&pageon_dom::Dom, &Build<'_>) -> T,
    ) -> T {
        let dom = parse_document(html, ParseOptions::default());
        let mut styler = pageon_style::Styler::new(1280.0, 720.0, "about:blank");
        styler.restyle_all(&dom);
        f(
            &dom,
            &Build {
                recycle: std::cell::RefCell::new(None),
                reuse: true,
                styler: &styler,
                images: None,
                redact,
                base: "about:blank",
                viewport: crate::Viewport::default(),
                ids: std::cell::RefCell::new(None),
                damage: None,
            },
        )
    }

    #[test]
    fn full_width_collapses_white_space_to_ideographic_space() {
        let t = with_build(
            "<p style='text-transform: full-width'>a \n b</p>",
            &[],
            super::super::lay_out,
        );
        let texts: Vec<&str> = t
            .nodes
            .iter()
            .filter_map(|n| Some(n.inline_layout.as_ref()?.text.as_str()))
            .collect();
        assert!(texts.contains(&"\u{FF41}\u{3000}\u{FF42}"), "{texts:?}");
    }

    #[test]
    fn no_secret_reaches_the_boxes() {
        let secret = "hunter2-secret".to_string();
        let t = tree(
            "<p>pw: hunter2-secret</p><input value='hunter2-secret'>\
             <input type=password value='other'><textarea>hunter2-secret</textarea>\
             <div title='hunter2-secret' data-x='hunter2-secret'>x</div>",
            std::slice::from_ref(&secret),
        );
        for n in &t.nodes {
            assert!(!n.text.contains(&secret), "text {:?}", n.text);
            assert!(n.attrs.iter().all(|(_, v)| !v.contains(&secret)));
            if let Special::TextInput(c) = &n.special {
                assert!(!c.text.contains(&secret), "control {:?}", c.text);
                assert!(!c.text.contains("other"), "a password shows bullets");
            }
        }
    }

    #[test]
    fn deep_nesting_builds_on_a_small_stack() {
        let html = format!("{}x{}", "<div>".repeat(20_000), "</div>".repeat(20_000));
        let deepest = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let t = tree(&html, &[]);
                // Flattened at the cap: no box is nested deeper.
                t.nodes
                    .iter()
                    .map(|n| std::iter::successors(n.parent, |&p| t.nodes[p].parent).count())
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or_else(|e| panic!("{e}"))
            .join()
            .unwrap_or_else(|_| panic!("overflowed"));
        assert!(deepest <= MAX_DEPTH + 1, "{deepest}");
    }
}
