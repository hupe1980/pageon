# pageon-pdf

A PDF text extractor in Rust for untrusted files. It turns a PDF into pages of blocks (headings,
paragraphs, lists, tables, figures) in the order a person reads them.

```rust
let doc = pageon_pdf::read(&bytes, &pageon_pdf::Limits::default())?;
for page in &doc.pages {
    for block in &page.blocks {
        // Heading, Paragraph, Item, Table, Figure or Hidden, with link runs
        println!("{}", block.text());
    }
}
```

- **Content streams**: graphics and text state, `TJ` spacing, form XObjects with their matrix and
  resources (chart and diagram labels included), marked content, `/Rotate`, optional content.
- **Fonts**: simple and composite fonts. Codes split by the CMap's code space. Text comes from
  ToUnicode, then the encoding and `/Differences` names through the Adobe Glyph List (`uniXXXX`,
  `a_b` ligatures, `name.suffix`), then the embedded TrueType/OpenType cmap and glyph names.
  Widths come from `/Widths`, `/W`, or the standard-14 metrics.
- **Reading order**: the structure tree when the PDF is tagged and the tree covers its text
  (roles, role map, tables, figure `/Alt`, `/ActualText`, artifacts as page furniture). Otherwise
  recursive XY-cut with columns first, running headers and footers detected across pages,
  headings by size and weight (confirmed by bookmarks), list items, and hyphenated line ends
  joined.
- **Hidden text** stays apart (`Block::Hidden`): invisible render modes, transparent, clipped
  away, under 1 pt, off the page, white with nothing painted under it, in a layer turned off.
- **Bounds** (`Limits`): operators, decoded bytes and glyphs per page, XObject and structure
  depth, pages. A page that hits one is cut and says so (`Page::cut`). Panics are caught per
  page, and a mutation fuzz test checks that none come from the reader.

[lopdf](https://crates.io/crates/lopdf) parses the file (cross-reference, object streams, filters, decryption). [skrifa](https://crates.io/crates/skrifa) reads
embedded fonts.

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
