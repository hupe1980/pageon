# pageon-layout

pageon's geometry. It lays out a `pageon-dom` document at a viewport and answers the questions an
agent asks before acting: where an element is, whether it is rendered and visible, whether it is
in the viewport, what covers it, and which element is at a point.

Styles come from `pageon-style` (Stylo on pageon's own document). Layout builds pageon's box
tree from them (elements, text, pseudo-elements, anonymous blocks) and lays it out with
[Taffy](https://github.com/DioxusLabs/taffy) (block, flex, grid, tables, floats) and
[Parley](https://github.com/linebender/parley) (text); results are keyed by `pageon-dom` node
ids. Pass the styles a page keeps up to date (`LayoutOptions::styles`), or the layout styles the
document itself and keeps its styler for `Layout::again`. `LayoutOptions::styles_only` computes
styles without boxes. Layout and canvas use bundled fonts without consulting the host.

`Layout::again` lays a changed document out from the previous layout. Boxes keep stable ids.
With `LayoutOptions::damage` (what the document's style log and the styler's restyle report
changed since then), subtrees with no change are taken over whole instead of being built again.
Unchanged text keeps its shaping, unchanged boxes keep Taffy's cache, and rounding to pixels
redoes only what moved. An element restyled only in paint (colours, backgrounds, shadows,
opacity) keeps its boxes and layout. A page that changes one element and measures, 1,000 times over 6,000
elements, takes 0.18 ms per step. An oracle test compares every step with a fresh layout, box
for box and pixel for pixel.
Liberation matches the metrics of Arial, Times New Roman and Courier New. IBM Plex Sans Arabic,
M PLUS 1p and Noto Emoji provide script and emoji fallback.

```rust
let layout = Layout::new(&dom, Viewport::default(), &stylesheets, Some(url));
layout.box_of(id);      // border box, document coordinates
layout.css_visibility(id); // display and visibility for element snapshots
layout.visibility(id);     // also checks area and effective opacity
layout.covered_by(id);  // the element painted over its centre, if any
layout.element_at(x, y);
layout.style(id, "width");   // one resolved CSS value
layout.snapshot_styles(id);  // all eight snapshot columns in order
```

For a full snapshot, create one reader per layout. It reuses serialized CSS
for elements that share computed styles. Check clipping and geometry per element.
For dense paragraphs, `box_of` computes the bounds of adjacent spans together
on first use. A new layout recomputes them after wrapping changes.

```rust
let mut read = layout.snapshot_style_reader();
for id in elements {
    if let Some(columns) = read(id) {
        println!("display={} visibility={}", columns[0], columns[1]);
    }
}
```

`paint` draws the box tree on the CPU (vello_cpu), using bundled fonts. SVGs are
parsed by usvg and painted as shapes, with `currentColor` and `<use>` sprite sheets; an inline one is sized like
Chromium (CSS, else `width`/`height` attributes, `viewBox` ratio, 300×150 default). Paint order,
stacking contexts and transforms are built on the first paint or hit test.
The shapes of an inline SVG are measured and hit from the same parsed tree that is painted
(`Layout::svg_bounds`, `svg_matrix`, `svg_outline`); it is parsed when one of these is first asked for.
Outside bullets and numbers are shaped on first paint. Inside markers affect line breaks
and are shaped during layout.

Measure layout alone with `cargo test --release -p pageon-layout --test perf layout_is_fast -- --ignored --nocapture`.
Each fixture uses a parsed DOM and one warm-up. The median covers 11 fresh layouts, excluding paint.

If layout fails on a document, every node reports *not rendered*
and `Layout::error` says why.

## Accuracy

Run `cargo test --locked --release -p pageon-layout --test geometry -- --nocapture` to compare
border boxes with Chromium at 1280×720 with JavaScript off. Of 3,247 matched boxes on 20 pages,
98.4% are within 2 px and all are within 8 px. The long list contributes 3,004 boxes.
On the multilingual page all six boxes are within 8 px and none are within 2 px.

The `geometry` test checks reference identities, per-page misses and the overall mean.
The `boxes` test compares exact positions with pageon’s own baseline.

An empty inline element on an otherwise empty line can have a position and zero area.
Use `visibility` and `covered_by` before acting on a box.

In horizontal block fieldsets, the first in-flow block legend fits its content and
interrupts the top border. Later legends follow normal block layout.

Known limits include

- **Inline labels** that contain controls include the controls in their bounds.
- **Table rows and groups** use the union of their cells. Mixed collapsed border widths
  can differ from Chromium because the grid uses the first cell’s border widths.
- **Font coverage** is partial. Shared Han characters use Japanese forms. Emoji are monochrome.
- **Images** with a source use declared sizes or a placeholder until paint. An inline
  image without a source can show its alternative text and a small square marker.
- **Web fonts** are not loaded; `position: sticky` lays out as `relative`.

Shadow trees render as the flat tree (slots, `:host`, `::slotted`, `::part`).
The caller keeps scroll positions for the viewport and scroll containers. Scrolling the
viewport reuses the existing layout.

The box construction, Taffy integration, inline layout, painter and hit testing are adapted from
[Blitz](https://github.com/DioxusLabs/blitz) (MIT OR Apache-2.0).

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0. See [font licenses](fonts/README.md) for the bundled faces.
