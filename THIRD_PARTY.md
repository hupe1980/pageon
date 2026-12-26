# Third-party material

pageon's code is MIT OR Apache-2.0. These files in the repository come from others, under their
own licences.

| Material | Where | Licence |
| --- | --- | --- |
| Liberation fonts 2.1.5 (Sans, Serif, Mono) | `crates/pageon-layout/fonts/` (built into `pageon-layout`) | SIL Open Font License 1.1 (`fonts/LICENSE`) |
| [IBM Plex Sans Arabic, M PLUS 1p and Noto Emoji](crates/pageon-layout/fonts/README.md#script-fallback) | Built into `pageon-layout` | [SIL Open Font License 1.1](crates/pageon-layout/fonts/LICENSE) |
| web-streams-polyfill 4.5.1 (`dist/ponyfill.js`, unmodified, SHA-256 pinned by a test) | `crates/pageon-js/src/streams/` (built into `pageon-js`) | MIT (header in the file) |
| fake-indexeddb 6.2.8, bundled with pageon's persistence (`indexeddb/fake-indexeddb.js`) | `crates/pageon-js/src/indexeddb/` (in the binary) | Apache-2.0 |
| Blitz 0.3.0-beta.4 (ported to Stylo 0.26, Taffy 0.17, Parley 0.14 and anyrender 0.16 with parts of 0.3.0-beta.8), adapted: the Stylo binding (blitz-dom `stylo.rs`), box construction, Taffy integration, inline, table and list layout, resolved styles (blitz-dom `layout/`, `resolved_style.rs`), the painter (blitz-paint) | `crates/pageon-style/src/` (`node.rs`, `hints.rs`), `crates/pageon-layout/src/boxes/` | MIT OR Apache-2.0 (header in each file) |
| anyrender_svg 0.17.0 (`src/render.rs`, `src/util.rs`), adapted: the walk over an SVG's tree | `crates/pageon-layout/src/svg.rs` | MIT OR Apache-2.0 (header in the file) |
| Servo's HTML user-agent stylesheet (as Blitz 0.3.0-beta.4 ships it) | `crates/pageon-style/src/html.css` (built into `pageon-style`) | MPL-2.0 (header in the file) |
| Mozilla's bullet font (`moz-bullet-font.otf`, as Blitz ships it) | `crates/pageon-layout/fonts/` (built into `pageon-layout`) | MPL-2.0 (`fonts/README.md`) |
| Adobe Glyph List (from fontTools' `agl.py`), the PDF base encodings, the standard-14 font widths (Adobe AFM metrics) and ZapfDingbats glyph names (as packaged by pdf-extract 0.12.1), generated into Rust by `crates/pageon-pdf/data/generate.py` | `crates/pageon-pdf/src/data.rs` (built into `pageon-pdf`) | BSD-3-Clause (Adobe Glyph List); MIT (pdf-extract, fontTools); Adobe's AFM files permit redistribution |
| html5lib tree-construction tests | `crates/pageon-dom/tests/html5lib/` (tests only) | MIT |
| WebIDL from `@webref/idl` 3.86.0 and the WebMCP draft (the specifications listed in `idl/SOURCE`) | `crates/pageon-js/idl/` (generator input) | WHATWG: CC BY 4.0; W3C: W3C Software and Document License (see `idl/SOURCE`) |
| Web Platform Tests: html-aam, wai-aria role, accname files | `crates/pageon-ax/tests/wpt/` (tests only) | W3C 3-clause BSD (see `tests/wpt/SOURCE`) |
| Web Platform Tests: cookies `http-state` parser cases | `crates/pageon-net/tests/http-state/` (tests only) | W3C 3-clause BSD (see `tests/http-state/SOURCE`) |
| webpack 5.112.2 runtime and esbuild 0.25.12 output | `crates/pageon/tests/fixtures/bundles/` (tests only) | MIT (webpack); the app source is pageon's |
| Vue 3.5.13 and Vue Router 4.5.0 browser ES module builds | `crates/pageon/tests/fixtures/vue/` (tests only) | MIT (`fixtures/vue/LICENSE`) |
| Floating UI (`@floating-ui/dom` 1.6.13, `@floating-ui/core` 1.6.9) browser builds | `crates/pageon/tests/fixtures/floating-ui/` (tests only) | MIT (`fixtures/floating-ui/LICENSE`) |
| DOMPurify 3.4.18 (`purify.min.js`) | `crates/pageon/tests/fixtures/platform2/` (tests only) | Apache-2.0 or MPL-2.0 (header in the file) |
| ProseMirror 1.42.9, Lexical 0.53.0, Quill 2.0.3 (bundled, `*.min.js`) | `crates/pageon/tests/fixtures/editing/` (tests only) | MIT (ProseMirror, Lexical), BSD-3-Clause (Quill) |
| SimpleWebAuthn browser 14.0.0 (`simplewebauthn.umd.min.js`) | `crates/pageon/tests/fixtures/passkeys/` (tests only) | MIT |
| idb-keyval 6.3.0, localForage 1.10.0 | `crates/pageon/tests/fixtures/indexeddb/` (tests only) | Apache-2.0 |
| Comlink 4.4.2 (`comlink.min.js`, UMD build) | `crates/pageon/tests/fixtures/workers/` (tests only) | Apache-2.0 (header in the file) |
| Lit 3 production modules (lit 3.3.3, lit-element 4.2.2, lit-html 3.3.3, @lit/reactive-element 2.1.2) | `crates/pageon/tests/fixtures/lit/` (tests only) | BSD-3-Clause (`fixtures/lit/LICENSE`) |

Rust dependencies and their licences are checked by `cargo deny` (`deny.toml`). The Puppeteer
conformance harness (`conformance/puppeteer/`) installs `puppeteer-core` 26.3.0 (Apache-2.0) from
npm at test time, and the Playwright harness (`conformance/playwright/`) `playwright-core` 1.66.1
(Apache-2.0); nothing of either is vendored.
