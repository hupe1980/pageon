# pageon-style

CSS styling for the pageon browser engine: [Stylo](https://github.com/servo/stylo), Firefox's style
engine, runs directly on a [`pageon-dom`](https://crates.io/crates/pageon-dom) document. Style data sits beside the nodes, keyed by node id, so no second tree is built.

```rust
let mut styler = Styler::new(1280.0, 720.0, "https://example.com/");
styler.set_sheets(&[(sheet_hash(css, ""), css, "")]); // hash, text, media
let changes = dom.take_style_changes();
styler.sync(&dom, &changes, Page::default());
styler.value(&dom, id, "display");     // "block"
```

`sync` reads the document's change log and restyles only the elements a change can affect,
including those that depend on it through `:has()` or their position among siblings.
`matches_pseudo_class` answers every pseudo-class from the document (`:hover`, `:focus-within`,
`:checked`, `:invalid`, `:popover-open`, `:defined` …), for sheets and for scripts' selectors.

Shadow trees are styled on the flat tree (per-root sheets, slots, `::part`, custom properties
through hosts). Legacy attributes (`width`, `bgcolor`, `hidden`, `<svg>` sizes …) are mapped as
browsers map them. Parsed sheets are shared between pages in a process. The Stylo binding is
adapted from [Blitz](https://github.com/DioxusLabs/blitz) (MIT OR Apache-2.0); the HTML
user-agent sheet is Servo's (MPL-2.0).

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
