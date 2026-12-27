# pageon-ax

Builds the accessibility tree of a [`pageon-dom`](https://crates.io/crates/pageon-dom) document in Rust: the role, name and
states an assistive technology would get for each node.

```rust
let layout = pageon_layout::Layout::new(&dom, Viewport::default(), &[], None);
let tree = pageon_ax::Tree::build(&dom, Some(&layout)); // or None: judge by markup only
tree.role(id); tree.name(id); tree.node(id)
```

Use `pageon_ax::document_name(&dom)` for the normalized document name alone.
If you already have a tree, use `tree.name(dom.root())`. For the page title on
a site with shadow roots, pass the original DOM to `document_name` so a
component’s title stays local to the component.

Use `tree.nodes()` to borrow the nodes or `tree.into_nodes()` to take ownership
of their names and values. Both preserve document order and child indexes.

- **Roles**: implicit roles per HTML-AAM, including the context rules (scoped `header`, `footer`
  and `aside`; `section` and `img` that depend on a name; table cells). Explicit ARIA roles take
  the first valid token, and `region`/`form` fall back when they have no name. Presentational
  roles go through conflict resolution.
- **Names**: AccName 1.2:
  - `aria-labelledby`, including hidden referenced content;
  - `aria-label` and the host-language alternatives (`label`, `alt`, `legend`, `caption`,
    button values);
  - embedded controls and name from content, with block spacing and `text-transform`;
  - then `title`, then `placeholder`.
- **States**: checked, disabled (including disabled fieldsets), expanded, selected, required,
  invalid, level, modal; values of form controls and range widgets. Password values are masked.
- **Ignored nodes**: not rendered, `visibility: hidden`, `aria-hidden` and presentational nodes
  stay in the tree, marked with the reason, so their text can still be reached.

A transparent button can have a name even when it cannot be seen. A hidden label can name a visible control through `aria-labelledby`. Use the layout visibility and hit tests separately for interactions.

## Conformance

`cargo test -p pageon-ax --test wpt -- --nocapture` runs the static role and name tests of the
Web Platform Tests, pinned at one commit (`tests/wpt/SOURCE`):

- roles: 323/323 (100 %);
- names: 562/572 (98.3 %).

Of the 10 failing names, 6 need CSS counters and 3 a `::before` text chosen by the direction of
the text. Every failure is listed in `tests/wpt/KNOWN.md`, and a new
failure fails the test.

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
