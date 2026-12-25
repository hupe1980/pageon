# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), and the project adheres to
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `pageon fetch URL --dump layouts` says what made a page compute styles and layouts: one line per cause (`offsetWidth`, `getComputedStyle`, `IntersectionObserver`, `scrollTo`, …) with how often it asked, how many asks nothing had changed for, and the restyles (by reason: new styler, changed sheets, top layer, change log) and layouts the rest cost.
- **Media elements have text tracks.** `video.textTracks`, `addTextTrack()`, `TextTrack`, `TextTrackList` and `VTTCue`: a player that adds its caption tracks while it sets up no longer fails on a missing list. Tracks hold the cues script gives them; nothing plays, so no cue becomes active; a `<track>` element has a track that is listed and never loaded.
- **An animation's start time can be set.** `Animation.startTime` had no setter, so the assignment threw in strict code. Framer Motion assigns it on every animation it starts, and the throw kept its finish handler from writing the final style: sections that fade in on scroll stayed invisible and were left out of the page. Assigning a time re-times the animation, `null` holds it, and a finished animation starts again unless the new time still lies past its end. A finished animation keeps its start time, and `Animation.timeline` can be assigned.
- Canvas pixels can be read and written: `createImageData`, `getImageData`, `putImageData` and `ImageData` (straight RGBA, 8 bits a channel, sRGB; at most 16384 pixels a side and 64 MiB, a `RangeError` beyond). A page that touches pixels in a layout effect, such as an animated logo, no longer fails there and replaces its content with an error view.

### Changed

- **Breaking:** the content process may fork only when the sandbox offers lookahead: `SandboxOptions::lookahead` (default off; the MCP server turns it on for `browser_lookahead`). One-shot commands and crawls get a cage that denies fork, so a page process there can start no other process, and procage no longer looks for leftover processes when it ends. On macOS the cage also skips procage's link check, which guards protected files under other names; this cage writes nothing and reads only system libraries and its own binary. A caged fetch of a 1 KB page takes 12.6 ms instead of 13.9 ms (median of 80 runs; system time 5.5 → 4.3 ms).
- A stylesheet change restyles only what its rules can reach. Adding, editing or removing a sheet used to restyle every element and rebuild every box; now sheets are matched in order to the last ones, a sheet that stayed keeps its parsed form, a sheet that grew at its end (a CSS-in-JS library inserting rules) gets only the new rules parsed, and Stylo's stylesheet invalidation (as in Firefox) decides which elements to restyle. On nine replayed sites, with identical output: elements styled per load fell by half on bbc.com (5,141 → 2,586), by a quarter on github.com and by a fifth on figma.com; CPU time fell about 6 % on figma.com and 4 % on bbc.com. A sheet that holds `@keyframes` still restyles everything, because Stylo's Servo mode cannot tell which animation names are used; that keeps most of mui.com's gain out of reach (18,844 → 16,450).
- Markdown: a list item that holds blocks (a result card: labels, a title, a description) keeps a line for each, the first after the marker and the rest indented under the item; a list, code block or table inside such an item keeps its form. Before, the item was one run-on line. Headings in an item carry no `#` marks, and continuation lines sit under the item's text (three columns under `1.`). An item whose content is one line reads as before, whatever wraps it.
- Integer arguments the standard marks `[EnforceRange]` throw a `TypeError` for `NaN`, infinities and values out of range instead of wrapping: the canvas pixel calls and `AbortSignal.timeout()`.
- A page's own writes leave before the agent first acts: a `POST` a page sends to its own site (a feed loading its next items, a GraphQL query) is no longer held when the agent has not clicked, typed, run a script or called a tool yet and the session carries no vault, passkeys or imported state. Scrolling, waiting and navigating are not acting. From the first action on, and in crawls, every write is held as before; guards and approvers see these writes labelled `background`. Pages such as qq.com kept their feed only until the agent scrolled.
- HTTPS trusts the bundled Mozilla roots for both identities, as Chrome ships its own store; `SSL_CERT_FILE` names a PEM bundle to trust instead (a corporate CA). The system keychain is no longer consulted.
- macOS builds and wheels require macOS 13 or later.
- Navigations to `http://` on a public host name try `https://` first and fall back to `http://` when that cannot connect, as Chrome's HTTPS-Upgrades. Addresses, `localhost`, reserved names and other ports load as given.
- A script's long tasks may run for 10 s (was 2 s) before they are stopped, so heavy application bundles finish.
- Single pages no longer check robots.txt by default, as browsers and other agent browsers do: robots.txt addresses crawlers. `--robots respect` (Python `robots="respect"`, `LoadOptions::robots`) turns the check on. Crawls still respect it by default; an explicit `--robots ignore` now applies to them too (`CrawlOptions::robots`, WARC `robots: ignore`), and `browser_crawl`'s arguments cannot turn it off.
- Network answers are delivered as they arrive, not in the order requests were made: a slow response holds up only what needs it. `fetch()` and XHR complete in arrival order; scripts a page inserts run as soon as they load (HTML's "force async"; `script.async` now reads `true` for them), and only those set `async = false` keep insertion order. While a page waits only for the network its clock moves on in real time, so timers keep their meaning. The settle window bounds timers, not the network: a request gets 5 s, then the page is read without it and the straggler is listed under `errors`. Recordings keep each answer's delay on the page's clock (`ms`), and replays deliver it as late; older recordings replay as before. At most 256 requests are on their way at once.
- A page's writes no longer wait in line: `fetch()` and XHR `POST`s go out side by side like reads, each sent exactly once, and the page keeps running until their answers come. Before, every write held the page until its answer came; qq.com's first view loads in 3.5 s instead of 17–20 s. Policy, guards, approvals and action receipts see each write as before.
- Script-heavy pages need up to half the CPU time: V8's top optimizing tier (TurboFan) is off and Maglev is the top tier. In the single-threaded page process TurboFan compiled on the page's own thread, and on a news front page that was half of all CPU time for 2 % of the time spent in the code it made (qq.com replayed offline: 1.40 s → 0.75 s; four other sites unchanged; a numeric loop at most 15 % slower).
- Pages that run many short tasks open faster: the script time limit is kept by one watchdog thread for a page's engine, armed with two atomic writes a task. Before, every task (script, timer, event, callback) started and joined a thread of its own, which was up to a third of a page's CPU samples (yahoo.com replayed offline: 0.87 s → 0.66 s, system time 0.2 s → 0.03 s; qq.com and three other sites 2–5 %). A task is still ended after 10 s, now within an eighth more.
- A frame whose server sends nothing is given up after 5 s instead of 15: a frame holds the view of the page around it while it loads, and every other request a page is read without was already waited for 5 s at most (sina.com.cn waited 15 of its 24 s on one hidden storage frame). The error names the 5 s; a frame that answers in time, and a navigation to a slow server, are unchanged.
- A document's frames are requested side by side: their documents cost the slowest frame's wait, not the sum (qq.com: five frames in 1.3 s instead of about 3 s). They still load and run in document order.
- `--dump requests` is a waterfall: each line ends with how long the request took and when it was sent (`· 348 ms at 0.53 s`).
- A request fails after 15 s without progress (connecting, waiting for the server, or between body chunks); one that keeps receiving may use the whole `--timeout`. A page's own navigation waits for its response head for the whole `--timeout`: a server that renders for 16 s is slow, not stalled.

### Fixed

- **`IntersectionObserver` reports what a browser would.** `rootMargin` was stored and never applied, so a lazy loader that asks for "200px early" loaded late and a scroll-spy's negative margin did nothing. Now it moves the root's edges (also in percent), and `scrollMargin` those of scrolling boxes. `isIntersecting` is false below the smallest threshold; boxes that scroll or clip between target and root cut the target, so slides outside a carousel no longer count as visible; an element root is its padding box and sees only targets inside it. A margin that is not lengths or percentages throws a `SyntaxError`, a threshold that is not a number a `TypeError`. All observers are evaluated before the first callback runs, so a callback that changes the page costs the others no layout. Checked against web-platform-tests' numbers.
- A connection opened ahead of its first request (preconnect) no longer holds its origin's requests when its handshake stalls: a request waits for it for a second, then opens its own, and the stalled one gives up after 10 s. Before, every request to that origin waited on it until its own 15 s limit, for as long as the session lived (seen on sina.com.cn over a lossy path: seven scripts on two hosts failing together at 15 s).
- Markdown: a link with no area of its own around floated or positioned blocks (a result card on nintendo.com) keeps its target on its heading or first line; before, its text was read and its target lost. A card whose only content is an image keeps its target too. Code and table rows under a list item are kept or dropped whole when a view is cut to its budget.
- Markdown: text a page does not render inside a code block (`display: none`, `visibility: hidden`) stays out of the view, and a card link around a code block no longer puts its link on the fence, which let the code's lines out of it.
- Recordings of pages whose requests send a header their response varies on (Next.js `RSC`, `X-Requested-With`, Turbo), or that end with a request still on its way, load: they were written and then refused on replay ("insufficient request identity"; figma.com, github.com, yahoo.com). Such a header is now fingerprinted by whether it was sent, never by its value, and an unanswered request is recorded whole and stays unanswered in the replay.
- Pages whose root has no height of its own (`:root body{position:absolute}` with `:root{overflow-y:auto}`, sspai.com) read whole again: the root's overflow, and a body's that propagates, belong to the viewport and clip nothing; absolutely positioned boxes with no positioned ancestor extend the page, so `--whole-page` scrolls through them; and a root with no area no longer hides its content from Markdown.
- Icon links whose image has a text alternative but no size from the page (`<a><img alt="Share on Twitter" src="x.svg"></a>`) are no longer hidden: views load no images, and such an image now takes a 16×16 placeholder, as in Chrome, so the link stays in Markdown and the agent view and can be clicked.
- `<video>` and `<audio>` have the playback members (`canPlayType`, `play`, `pause`, `paused`, `readyState`, `currentTime`, `volume`, `muted`, …) and answer as a browser without the codec, so video players fall back instead of throwing.
- Setting `document.domain` to the page's host or a parent domain no longer throws: it changes nothing, as on Chrome's origin-keyed pages. Other values are still a SecurityError.
- A host name the resolver returns an address for twice (once per socket type) is dialed at each address once.
- A form a script posts into a named iframe no longer navigates the page (an ad loader made such news articles fail to load); a link or form target no frame has opens a new window.
- Whole-page and main-content Markdown keep content that overflows a box with no height of its own, such as a sidebar of absolutely positioned panels.
- A page that loads the same stylesheet text twice no longer crashes styling.
- Element boxes include CSS transforms, as `getBoundingClientRect` does: content centred with `translateX(-50%)` no longer counts as off screen, so it is visible to Markdown, actions and scripts.
- An inline-flex, floated or absolutely positioned flex container whose content is wider than the space now fits the space, as in Chrome, instead of growing to its content's width. Link columns such as Netflix's footer are no longer laid out past the viewport and dropped from Markdown.

### Performance

- A page's stylesheets and scripts, a module's imports and the `fetch()` calls a script starts together now load side by side instead of one after another: a page with thirteen subresources each 400 ms away loads in four round trips instead of fourteen. Each request is still built and judged as before (policy, cookies, cache, CORS, receipts).
- Appending or removing a child restyles its neighbours and later siblings, not every element under its parent: a table component that measures a probe under `<body>` styled 194,000 elements instead of 884,000.
- Processes start with a third fewer instructions and half the page faults: the binary no longer links CoreFoundation and Security (549 system images loaded at start, now 84) and uses macOS 13's chained fixups. A sandboxed one-shot fetch finishes about 2.4 ms sooner.

- Pages start their JavaScript from a V8 startup snapshot built into the binary: creating a document's or frame's context takes 0.4 ms instead of 1.4 ms, and warm opens of pages with scripts take a third to a half less time (catalog 3.7 → 2.5 ms). The binary grows by 1.3 MB.

## [0.11.0] - 2026-12-24

### Breaking changes

- `fetch --dump markdown` writes standard Markdown links, `[text](URL)`, instead of refs no tab outlives; `fetch --links` is gone (`view markdown --links` stays for sessions).
- `--dump markdown` keeps the visible text of buttons, labels and open dialogs ("Add to basket", "Pay now"), as a reader sees the page; form fields themselves stay out.
- `fetch --timeout` bounds the whole page instead of each request: requests still open at the budget fail, and the page answers with what loaded (a page with slow scripts in a row took their sum).
- `find` ranks elements named by every word above elements that match only through the line or heading before them; its header counts the two apart (`N named by all words, N with the text before them, N with some`).
- A figure is no longer named after its `figcaption`, as in Chrome; the caption stays in the outline as its content.
- `crawl --map` loads the start page once (robots.txt, pacing and the crawler identity apply) and lists its in-scope links, and its same-origin frames', before `llms.txt` and sitemap entries; `doc.rust-lang.org/book/` maps to 100 URLs instead of 1.
- `--profile chrome` is Chrome 159 (159.0.8154.113): its ClientHello (ML-DSA signature algorithms first, the trust-anchors extension), user agent, client hints and `accept` headers (`image/jxl`) match a captured Chrome 159 at every layer. The chrome feature builds BoringSSL through `boring` 5 instead of `btls`.
- The agent's actions on a CAPTCHA widget (a target inside a Turnstile, reCAPTCHA, hCaptcha, AWS WAF, Arkose or Friendly Captcha frame) fail with `challenge_widget` (`ActionError::ChallengeWidget`), whose guidance names takeover; a person's input in takeover still reaches it.
- `window.frames`, `length` and named windows leave out iframes inside shadow trees, as in browsers; those frames now load.
- `pageon mcp` lists the `core` tool set by default (23 tools, 2,605 o200k tokens, down from 26 tools and 3,910 in 0.10.0); `--tools all` lists everything, including `browser_workflow_*` and `browser_crawl`. A call to an unlisted tool fails before it runs. Tool definitions leave out annotation hints at MCP's defaults and repeated descriptions.

### Added

- PDFs are read by pageon's own reader, the new `pageon-pdf` crate, replacing pdf-extract (20 fewer crates). Tagged PDFs follow the author's structure (headings, lists, tables, alternate text, `/ActualText`); untagged ones read column by column, with headings ranked by size and weight and bold lead-ins as run-in headings. Running headers, footers and page numbers are listed once (`aside "Page furniture"`). Text in form XObjects, ToUnicode, encodings, glyph names and embedded font cmaps are read; composed accents, TeX braces and words hyphenated across lines come out right. Hidden text (white on nothing, layers turned off, off-page, microscopic) stays out. Reading is bounded per page and fuzzed; a two-column 14-page paper reads in 28 ms instead of 55 ms.
- `pageon fetch --dump markdown --whole-page`: Markdown of the whole page. pageon first scrolls through it, a page at a time as a reader does (up to 50 pages, within `--timeout`), so content that loads when it comes into view (lazy sections, compatibility tables) is there; navigation, header, footer and asides are kept, not only the main content.
- Word documents (`.docx`) read as pages, beside PDFs: title, headings from the paragraph styles, paragraphs, list items, tables and hyperlinks (`source:docx`), also when served as `application/octet-stream`.
- Markdown reads the content behind tabs: a hidden `role=tabpanel` that a visible `role=tab` controls or labels is included (code examples in their other language, quotes in a carousel); hidden text that no visible tab opens stays out.
- Challenge widgets are reported from their vendor's script and frame origins, never from page text: `challenge:turnstile` in the view header, `challenge: turnstile widget in https://challenges.cloudflare.com` in outcomes (`Outcome::challenge`, JSON `challenge`, Python `outcome.challenge`), with `(no person needed yet)` for invisible widgets, `(cleared)` once the widget holds its token (shown as `[challenge token]`) and the `--read-origin`/`--origin` a vendor the policy refused needs.
- Takeover's Done checks the page again and reports `challenge cleared`, `challenge still present` or the refusal the site still serves (`structuredContent.challenge.state`, Python `outcome.challenge_state`); a page still refused with a challenge loads once more.
- Saved state records the profile it was earned under (`profile`); loading it under another profile prints a note, since sites bind challenge clearances to the browser.
- The challenge refusal's guidance names admission: sign requests (`pageon identity new`) and register the key with the site's bot manager.
- `MessagePort`s transfer through `postMessage` between windows, frames and workers (a message whose transfer list holds the other end is dropped, as in HTML); `postMessage` takes the options form (`{targetOrigin, transfer}`); `MessageEvent.ports`; a frame's `name` (attribute or `window.name`) reaches `window[name]` and named access on its parent. reCAPTCHA v2 and Turnstile test widgets render.
- An iframe with a presentational role still shows its document in the agent view.
- An action that changed nothing says `no effect: nothing on the page changed` (`Outcome::no_effect`, JSON `no_effect`, Python `outcome.no_effect`).
- `pageon mcp --tools core|read|all|GROUP|TOOL,…` picks the tools the client sees (`McpOptions::tools`, `mcp::Tools`); the server's instructions mention only listed tools.
- Plain-text sitemaps (one URL per line) are read like XML ones; crawls follow links in same-origin frames.
- `--local` combines with `--origin` and `--read-origin`: a local app may load a named CDN or API, while other loopback ports and private addresses stay refused.
- JPEG XL images decode and paint (jxl-oxide, single-threaded, within the image size limits).
- Accessible names include CSS generated content (`::before`, `::after`), using the alternative text after `/` when given, as in Chrome.

### Fixed

- A stylesheet's `media` applies: `<link rel=stylesheet media="print">` no longer styles the screen, and `media="(max-width: 600px)"` applies only to narrow viewports (on `<link>` and `<style>`, in shadow trees too). Print sheets that hide the header, navigation and footer hid them on screen (news.mit.edu read as its article only).
- The document's `<base href>` resolves its scripts, stylesheets, links, form actions, `fetch`/XHR, WebSocket and EventSource URLs and Markdown links. Angular apps (`<base href="/">` on a nested URL) loaded their module scripts from the wrong path and rendered empty.
- `Window` is an interface object on the global (`window instanceof Window`, `typeof Window`), as are `WorkerGlobalScope` and `DedicatedWorkerGlobalScope` in workers; Vue apps that test `instanceof Window` threw `Window is not defined`.
- Recordings of sites that vary on fields outside the public selectors (`Vary: Cookie`, Next.js's `RSC`, S3-style CORS `Access-Control-Request-*`) replay: such a field is fingerprinted by its absence. `fetch --record` wrote files that `--replay` refused (`unsupported Vary`).
- Stylesheet links in the page's HTML fire `load` (or `error`) once parsing ends, so the async-CSS pattern `<link media="print" onload="this.media='all'">` applies its sheet.
- In Markdown, a link around blocks (a card: image, heading, description) keeps its target: the card's heading, else its first paragraph, is the link (`### [Dashboard](https://…)`). Card grids read as text without a single link before.
- Content inside a scroll container (`overflow: auto` or `scroll`) no longer counts as clipped by an `overflow: hidden` ancestor further out: a person scrolls it into the container's box. App shells that scroll their `<main>` inside a one-screen frame (docs.stripe.com/api) showed only their first screen in Markdown and the view.
- An element with `display: contents` (Astro's `<astro-island>`, framework wrappers) inside an `overflow: hidden` ancestor no longer counts as clipped away: its empty box hid everything inside it from Markdown and the view (developers.openai.com read as its navigation only).
- PDF text spells out typographic ligatures (`ﬁ`, `ﬂ`, `ﬀ`, `ﬃ`, `ﬄ`, `ﬅ`, `ﬆ`) as pdftotext and pdf.js do, so `speciﬁc` reads and searches as `specific`.
- A PDF served as `application/octet-stream` (raw file hosts such as raw.githubusercontent.com do this) is read as a PDF when its bytes start with `%PDF-`; it was refused as "not a web page".
- Markdown keeps a block inside an inline element as a block: code blocks inside islands-framework custom elements (`<is-land>`, as on nodejs.org) were flattened into inline code or lost.
- `HTMLCanvasElement.toDataURL()` returns the bitmap as a PNG `data:` URL (`data:,` without area); pages that read a canvas back, such as Feishu's help center, threw and rendered nearly empty.
- A `display: table` box whose content is not table rows or cells (text, blocks, a `<table>` inside a `div` with `display: table`, as documentation sites wrap theirs in scroll containers) is laid out in anonymous rows and cells (CSS 2.1 §17.2.1) instead of as an empty box: such tables were missing from `--dump markdown`, `text` and screenshots.
- The chrome profile refuses an expired server certificate with an error that says so.
- `prepend`, `before`, `replaceChild` and `replaceWith` no longer move a node to the end when it is its own reference (example.com's script kept its English paragraph last).
- The text view starts a block on a new line after inline content (`Learn more` and the next paragraph were joined).
- `pageon --help` lists `crawl` under One-shot.
- A WebMCP tool result whose serialization navigates the page is dropped with an error, per the draft of 2026-12-22.
- Accessible names: an embedded combobox element contributes its text and a listbox its selected option; text made visible inside a `visibility: hidden` element counts; an element already used through `aria-labelledby` is not counted twice.

### Performance

- Layout is incremental. Boxes keep stable ids across layouts, unchanged subtrees are taken over whole, shaped text and Taffy's cache carry over, and rounding redoes only what moved. A read after a change that touches nothing in the document (a subtree a script builds before inserting it) runs no layout, and neither do `clientLeft`/`clientTop` or computed border widths and font sizes. A change to colours, backgrounds, shadows, outlines or opacity alone shapes no text and lays out no box. Changing one element and measuring takes 0.18 ms on a 6,000-element page instead of a full layout. The TDesign documentation page loads with 3.9 s of CPU instead of 15.7 s, without the script time limit it hit before (offline replay). An oracle test checks every step against a fresh layout, box for box and pixel for pixel.
- MutationObserver delivery no longer copies registrations per mutation. `slotchange` is checked only after a change, from the shadow-host table. A changed shadow-root stylesheet restyles only its host, shadow tree and slotted children.

### Changed

- The MCP HTTP endpoint, viewer and takeover servers set `TCP_NODELAY`, so a reply's last write is not held for a delayed ACK.
- fancy-regex 0.22, base64 0.23, brotli 9.
- procage 0.16. On macOS a caged command keeps its compiled sandbox profile in `~/.cache/pageon/procage-profiles`: a one-shot `pageon fetch` of a small page takes 19 ms instead of 28 ms.

## [0.10.0] - 2026-12-23

### Breaking changes

- MCP `browser_view` reply text is wrapped in page-data markers (the data view's `@data (untrusted …)` line is now `@data` inside them); `structuredContent` is unchanged.
- `Effect` gains `body_digest` (SHA-256 of the body, never serialized); `pageon mcp --approve` takes an optional value (`--approve=client`).
- `Tab::crawl_facts`, `SandboxTab::crawl_facts` and `crawl::Pages::load` take an optional extraction schema.

### Added

- `pageon workflow export FLOW.json` writes a workflow as a Playwright test: role-and-name locators, checks as assertions, parameters from `PAGEON_PARAM_<NAME>`, secrets only from `PAGEON_SECRET_<NAME>`. Steps without a faithful Playwright form fail the export, naming the step. Also MCP `browser_workflow_save` with `playwright: true`, Python `Tab.playwright_test()`, Rust `workflow::playwright`.
- Approvals in the MCP client: `pageon mcp --approve=client` asks the client's user about each held write through form elicitation (`input_required` on 2026-07-28, `elicitation/create` on 2025-06-18 and 2025-11-25). An approval sends exactly that request once; a changed request is asked again. `mcp::ClientApprovals` for embedders.
- The `data` view: title, language, description, canonical URL, OpenGraph, Twitter, article and product properties, feeds and JSON-LD as JSON (`view data`, `fetch --dump data`, MCP `browser_view` kind `data`, Python `Tab.data()`).
- Schema extraction: `pageon extract SCHEMA` and `fetch --extract SCHEMA` turn repeated items into typed records (`text`, `number`, `url`, `ref`) from CSS selectors; visible items only, at most 1,000 records and 256 KiB; `ref` fields are clickable. MCP `browser_view` with `schema`, Python `Tab.extract()`.
- `pageon crawl --extract SCHEMA` writes each saved page's records to `data.jsonl` (MCP `extract`, Python `crawl(extract=)`, `CrawlResult.extracted()`). Manifest records and `index.md` lines carry the page description.
- Content boundaries: MCP `browser_view` replies and the toolsets' `get_page_text` wrap page text in `<page-data origin="…" id="…">` markers with a random id per reply, so a page cannot close the block or pass as pageon's words.
- Screenshots paint inline `<svg>` with `currentColor`, the page CSS `fill`/`stroke` of the `<svg>`, and sprite-sheet `<use>`; `<svg>` boxes are sized as in Chromium (`width`/`height` attributes, `viewBox` ratio, 300×150 default).
- The view header says `pixels:N%` when canvases, video, embedded objects or images without a text alternative cover at least 40 % of the viewport, so an agent knows to take a screenshot.
- The HTTP cache honours `No-Vary-Search`, as Chrome does: a link that differs only in the parameters a response names (such as `utm_source`), or in their order, reuses the cached page. `Vary` and the site partitions still apply.
- `labels` on `select`, `textarea`, `button` and `output`, and a live `select.selectedOptions`.

### Changed

- The HTTP cache partitions entries as Chrome does: by top-level site, frame site, and whether a page of another site started the top-level navigation. Caches saved by earlier versions are not reused.
- Faster first views on large pages: mimalloc, and typed style reads in clip and accessible-name checks (long list −7 % first view, in-process stages −13 %).

## [0.9.0] - 2026-12-22

### Breaking changes

- WebMCP tools carry the API that registered them (`ToolInfo::api`: `tool_manager`, `model_context` or `form`) and the page's `debugging` mark; `Engine::call_tool` takes the tool's id. CDP's `WebMCP` annotations gain `debugging`.
- The low-level Rust types `Page`, `FramePage`, `DomNode` and `Layout` in `pageon-agent` borrow from the capture. Keep it alive while inspecting a page. Use `&str` for AX ID lookups.
- `websocket_tcp_bytes` becomes `socket_bytes` (`Sandbox`, `PayloadBudget`, `SessionTotals`, usage JSON): every socket of the session, in both profiles.
- One network transport, the new crate `pageon-transport`, replaces reqwest, wreq and wreq-util in both profiles. `Live::browser_compatible_trusting_any` is gone (use `Live::trusting_only`). WebSockets and event streams go through the proxy too.

### Added

- `pageon crawl URL` saves one site as Markdown files with `index.md` and `manifest.jsonl`, bounded by `--limit`, `--depth` and `--time`. It finds pages through `llms.txt`, sitemaps and links, dedupes by URL, redirect, canonical and content, and a recrawl reports `new`, `same`, `changed` and `gone`. robots.txt always applies (`pageon-crawler`, including `Crawl-delay`), with one request at a time, back-off and `Content-Usage: ai-use=n`. `--map` lists URLs without loading pages. MCP `browser_crawl`, Python `Browser.crawl()` / `Browser.map()`, Rust `pageon::crawl::crawl`.
- `--query WORDS` crawls the most relevant URLs first (BM25 over link text, `llms.txt` descriptions and URL words) and orders the index by page score. `--external` also saves linked pages of other sites, one hop, each with its own robots.txt and pacing. `--warc` writes a WARC/1.1 archive. All three over MCP and Python too.
- Crawler identities: `pageon identity new --crawler`, the `pageon-crawler/<version>` user agent (`Profile::Crawler`). Crawls refuse session keys and sessions refuse crawler keys. A 402 refusal carries the site's `crawler-price`.
- An RFC 9111 HTTP cache for every session (validation, `stale-while-revalidate`, `Vary`, partitioned by top-level site); `--state-dir DIR` keeps it across runs. The request list marks `(cache)` and `(revalidated)`.
- Preconnect to up to 6 origins a document names (stylesheets, scripts, preload and preconnect hints), only where the policy allows the read without asking.
- Proxies: `https://`, `socks5://` (pageon vets every destination, so the private-network policy holds) and `socks5h://`, for requests, WebSockets and event streams.
- WebMCP follows the draft of 2026-12-18: `window.toolManager.registerTool`, `waitForToolsUntil`, `toolactivated` and `toolcancel`, the `debugging` mark, and `document.modelContext.getTools()` with `Tool.execute()` for calls between documents. The legacy `document.modelContext.registerTool` still works, warns once per document, and `pageon audit` names its users.
- `Sandbox::startup()` reports sandbox preparation, launch and handshake durations.
- `pageon bench --json --samples` exports run timings and peak RSS.

### Security

- A robots.txt answered with 429 now disallows the site, like an unreachable one (RFC 9309 §2.3.1.4).
- CDP: secret redaction no longer rewrites base64 image data (a short prefix of a typed secret could match inside a screenshot and corrupt it).
- Omit message excerpts and input values from broker JSON errors. Diagnostics retain the error category and available location.

### Performance

- The live network keeps one background thread for its connections: handshakes started by preconnect progress while the page parses and runs scripts, and idle HTTP/2 connections keep answering the server.
- macOS: starting a sandbox no longer forks a throwaway probe child or compiles a second profile; each caged child proves its profile is enforced (procage 0.14). Ending a forking run is about 30 % faster.
- Fix quadratic tracking of rejected promises that are handled later: 10,000 such promises in one task no longer exceed the task time limit.
- Skip a preliminary accessibility-tree walk on first views without label text. Reuse control names and roles when assigning refs.
- Move accessible names, form values and completed text views into their output representations without cloning the strings.
- Avoid rebuilding the accessibility tree to read the page title during capture.
- Compute the bounds of spans in dense paragraphs together to avoid rescanning the paragraph for every element.
- Stop reformatting adjacent text once further runs cannot change the clipped line.
- Start the macOS sandbox probe while the cage policy compiles. A caged checkout first view took 36.4 ms instead of 39.2 ms.
- Hash node IDs, layout box lookups, refs and capture strings with a seeded fast hasher. Capture of a 1,000-item list is about 20 % faster and its `ax` view 12 %.
- Reuse serialized CSS values within each document capture. Rust callers can read multiple elements with `Layout::snapshot_style_reader()`.

### Fixed

- `chrome` sessions open `EventSource` streams and WebSockets with the Chrome client. They previously used pageon's rustls client, so one session showed two TLS fingerprints. WebSocket handshakes omit ALPS and offer only `http/1.1`, like Chrome on `wss:`.
- The agent profile pins its HTTP/2 receive windows (1 MiB per stream, 4 MiB per connection). A stalled event stream holds at most one window plus 64 KiB before its queue charges it. The security documentation lists the bounds per profile.
- Nested frames resolve owners within their parent and include each ancestor offset once.
- Use bundled fallback fonts for Arabic, Japanese and emoji in layout and canvas. This fixes missing glyphs and improves button sizing on multilingual pages.
- Source-less inline images display their alternative text. Empty image URLs no longer request the page itself.
- Text spans use their own font bounds for layout and hit testing beside taller content.
- Empty inline elements retain their position without adding a blank line or erasing an explicit container size.
- Fieldset legends fit their content, wrap at the available width and leave a gap in the top border.
- Table captions reserve space above or below the rows. Percentage cells in tables with a defined width respect their share, and inline cell content no longer counts collapsed borders twice.
- Hidden fields, scripts and absolutely positioned inputs between inline controls no longer force a line break.
- Single-line text fields align with surrounding text. Radio buttons use the same sizing rules as checkboxes.
- Tables with a nonzero `border` attribute draw their outer border at that width and a 1 px inset border around each cell, as browsers do.
- `word-break: break-word` and the `font-variant-caps` values `all-small-caps`, `petite-caps`, `all-petite-caps`, `unicase` and `titling-caps` apply.
- Absolutely positioned boxes inside a line no longer add the white space around them to the line, so following inline content starts where Chromium places it.
- Box shadows follow each corner's radius and use the blur radius CSS specifies. Inset shadows after a transparent one are drawn.
- `text-transform: full-width` turns collapsed white space into U+3000 IDEOGRAPHIC SPACE.

### Dependencies

- Style and layout: Stylo 0.26 and selectors 0.44 (from 0.22 and 0.41), Taffy 0.17 (from 0.15.1) and stylo_taffy 0.3.0-beta.8. Box geometry against Chromium is unchanged.
- Text and paint: Parley 0.14 (from 0.12), skrifa 0.50 with a single read-fonts and HarfRust in the build, anyrender 0.16 and anyrender_vello_cpu 0.20 (from 0.14 and 0.18), and resvg 0.51 (from 0.50). SVG images load their bundled fonts only when SVG text first needs one.

## [0.8.0] - 2026-12-21

### Breaking changes

- Local pages require regular files. File reads enforce response and session limits even when the file grows.
- Python `Target.document_generation` replaces `Target.relocated`. The `Relocation` type is removed.
- Benchmark reports use schema 3 and omit free-form labels. Resume requires a model digest and matching local inputs. The new `compare` command evaluates two model families.
- Workflows stop on duplicate role and name matches, including duplicates at recording time. Rust `pageon_env::Target` records ambiguity. Re-record workflows with repeated labels.
- Refs expire on node replacement. Observe again after `stale_ref` or `ambiguous_ref`. The Rust agent API removes `Target.relocated`, `Signature.path` and relocation lookup. Targets and reverse lookups carry the document generation. Rust `ActionError::AmbiguousRef` carries the ref and bounded recovery guidance.
- Rust `Engine::drag` takes optional start and end coordinates and returns `Option<Dragged>`. A detached endpoint can stop a drag with `interrupted_drag` and a partial live receipt.
- Sandbox commands have an elapsed deadline (60 seconds by default). Tabs and previews share 10,000 request attempts and 256 MiB of application payload. Expiry ends the session and invalidates the active recording. Rust hosts can tighten the count with `Sandbox::limit_requests`. Custom `Recorder` implementations must handle `interrupt`.
- Recordings use compact JSON. Saves reject symlinks, incomplete recordings and files over 64 MiB. A failed save preserves the previous file.
- Lookahead defaults to offline. Rust hosts can opt into live reads with `Sandbox::allow_live_lookahead`.
- Step replay, reports and workflow compilation require v2 recordings. Record sessions again with the new binary. V1 fixtures still work with `--replay`.
- Replay and reset check request order, body, selected headers and document identity. Requests carrying a vault secret or an authorization header prevent replay. Recording imports enforce file and decoded budgets of 64 MiB each by default.
- Viewer approvals cover one request. The session-wide approval button, shortcut and API verdict are removed.
- Live sessions created through `Config`, including CLI, MCP and Python, require a write origin and an approver or guard before sending writes. Use `--local --approve` for a trusted local app.
- Rust `Policy::read_write` and `read_only` now return `Result`. Invalid or conflicting entries reject the entire configuration. Use the corresponding HTTP(S) origin for WebSockets.
- Explicitly empty Python origin lists deny network access if no other grants remain. Omit both lists to allow public reads.

### Added

- Sandboxed sessions accept `--request-rules FILE` and `--rules-mode report|block`. Python exposes `request_rules` and `rules_mode`. Rust accepts validated `RequestRules` on MCP configurations. Session usage includes bounded match counts.
- Passkey sessions forward stream requests and the network profile to the configured environment.
- Inspect sandbox totals and effective limits with `pageon usage`, MCP `browser_tabs` action `usage`, Python `browser.usage` or Rust `Sandbox::usage()`.
- Named sessions and MCP accept `--max-requests` and `--max-payload-bytes`. Python exposes `max_requests` and `max_payload_bytes` on `Browser`. The triggering call returns a redacted `sandbox_stop` report on terminal failure.
- Rust `Sandbox::stop_report()` exposes the terminal cause, usage and possible write dispatch without request data.
- Rust hosts can inspect live WebSocket traffic with `Sandbox::websocket_tcp_bytes()`, independently of the payload allowance.
- Rust hosts can use `guard_channel` and `approval_channel` with `Config` or `Policy` to bound waits for policy services and human decisions. A late reply cannot approve another request.
- Rust hosts can cancel a sandbox from another thread with `Sandbox::control()`. Use `Sandbox::renderer_id()` for profiling and `SandboxControl::signal_renderer()` for process-bound signals.
- Upgraded procage to 0.13.0. Rust hosts can require a Linux memory limit across the renderer and its forks with `SandboxOptions::run_memory`. Receipts include the requested limit, Landlock ABI, isolation tier and PID namespace status.
- Inspect session permissions with `pageon tabs list --json`, MCP `browser_tabs` list or Python `browser.permissions`. Use `--deny-network` for file-only sessions.
- Live sandboxed actions expose versioned write receipts in CLI JSON, MCP and Python. Inspect recent decisions with `pageon receipt ID --json`.

### Fixed

- `pageon-bench engines` reports failures with a nonzero exit code, samples renamed pageon binaries and handles large views without blocking on output pipes.
- Disconnect live WebSockets on cancellation or payload exhaustion, even during an upgrade or when the page stops polling.
- Pause decoded reads on full WebSocket and SSE queues. A stalled page can still send WebSocket messages and close the connection.
- Count DNS waits against the handshake deadline. A slow resolver no longer delays session teardown. WebSocket timeout messages report the actual budget.

### Security

- Charge queued WebSocket data and server-sent events against the session limit. Cancel pending guard and viewer decisions if a background stream exceeds the allowance.
- Command guards use fresh random IDs and bounded replies. The deadline covers both pipes. The default HTTP client disables automatic retries.

### Performance

- Bare renderer launches skip CLI parser construction.
- Accessibility capture reuses the tree index, control labels and CSS lookups. DOM traversal collects layout rows without allocating child lists.
- Views skip token counting when the byte count fits the token budget. Printable ASCII lines without apostrophes use a faster token splitter.
- Text views skip shaping outside list markers. Screenshots shape them once per layout.

## [0.7.0] - 2026-12-20

### Breaking changes

- AX format 2 summarizes omitted controls by region and drops empty landmarks. The page version still counts observations.
- Markdown v2 uses live refs such as `[Guide][e7]`. Request destinations with `--links`. Rust callers use `Read::Markdown { budget, links }`.
- Whole-page `find` reports complete and partial match counts separately. Numbers match exactly, including single digits.
- Password fields require an origin-bound `secret://NAME` handle for nonempty input. Literal typing and paste fail.
- `open` exits 4 on HTTP errors and 6 on site refusals. Loaded error pages remain available.
- `--session` applies to session commands. Conflicting startup options fail on populated sessions.
- Python validates `private_network` before launch. Use `False`, `"loopback"` or `True`.

### Added

- Pin one trusted loopback origin with `--local` on `open`, `fetch`, `audit` and `bench`.
- Search one heading with `find --under`, MCP `browser_find` or Python `Tab.find`.
- Request JSON from session commands and `fetch`, answer dialogs per action and inspect logs with `view console`.
- Platform wheels bundle the browser. Python checks its version and returns a full first observation.
- BrowserGym benchmarks accept optional point, drag and chart targets.

### Changed

- AX kept 29/29 main headings on the MDN button replay at 4,000 tokens, up from 5. The MDN form and Python fixtures retained 15/15 and 12/12 required headings.
- Full Markdown used a median 55.6% fewer o200k tokens on five paired replays without definitions. The complete GitHub view fit in 2,505 tokens.
- Screenshot labels covered 0 of 109 recorded controls, down from 77. PNGs taller than 4,096 pixels favor encoding speed and may be larger.
- CLI, MCP and Python resolve bare hosts and local paths before sandboxing. Recovery hints use the caller’s interface.
- Reduced MCP discovery output, prepared tokenizer ranks at build time and upgraded procage to 0.10 and V8 to 15.8. CI and release builds verify V8 archive checksums.
- Added shadow-root hit testing for Puppeteer 26. CDP reports the linked V8 version.

### Fixed

- `bench --against` checks recording fingerprints and skips incompatible reports. Even samples use midpoint medians and short timings display in microseconds.
- Offline files open without a Linux CA bundle. HTTP client setup errors no longer crash the browser.
- Wheel checks verify the CPython 3.11 stable ABI, platform tags and bundled executable on Python 3.11 and 3.13.
- Sandbox reads are limited to the browser and its runtime. Errors distinguish process exits from timeouts.
- Concurrent opens share session startup. A failed replacement preserves the previous tab and history.
- Invalid key sequences and malformed fetch checks fail before dispatch. CLI diagnostics redact credential parameters.
- Robots transport failures remain retryable. Refusal guidance distinguishes live sessions, one-shot fetches and capped waits.

## [0.6.0] - 2026-11-17

### Changed

- Computed styles (`getComputedStyle`, except sizes and shorthands) are computed on pageon's
  own document and kept up to date from its changes: after a few class changes on GitHub's home
  page, 20× less work than restyling through Blitz before. Large stylesheets are parsed
  once per process.
- Layout runs on pageon's own box tree, laid out with Taffy and Parley from those styles, and
  painted by pageon: Blitz is no longer a dependency. One cascade per change; GitHub's home page
  takes 23 % fewer instructions to open (CPU 1.28 s, from 1.76 s). Shadow trees, slots,
  `::part` and font-relative units (`ch`, `ex`, `cap`, `ic`) are styled natively.
- Live collections (`children`, `getElementsByClassName`, `form.elements` …) are walked once
  per change, not per read; a document's layout is shared by views and actions until the page
  changes.
- Nodes inside a `display: none` subtree have no box (`box_of` is `None`; scripts still read
  zeros).

### Fixed

- A `<slot>`'s fallback content kept its styles after nodes were assigned to the slot.
- Table cells that stop being cells (`display: block` on a `<td>`) laid out differently after a
  change than on a fresh page.
- Inserting a shadow host into its own shadow tree hung the page; it now throws
  `HierarchyRequestError`.
- Custom elements hidden until defined (`x-el:not(:defined)`) stayed hidden after their
  definition ran; `:open`, `:modal`, `:placeholder-shown`, `:read-write` and `:read-only` now
  match in layout and computed styles.

## [0.5.0] - 2026-11-17

### Added

- `pageon bench URL…`: how fast pages open (first view, warm opens, CPU, memory, layouts,
  tokens), recorded once and replayed offline; `--json` and `--against` for before and after.
- A diverging replay names what differs: the URL, the HTML, the view or storage.

### Changed

- Pages that change and measure themselves are faster: a layout keeps its tree and restyles
  only what changed, computed styles that do not depend on layout skip it, and
  `IntersectionObserver` and `ResizeObserver` report once per frame. GitHub's home page takes
  less than half the CPU of 0.4.1.
- An element under `display: none` has an all-zero box, as in Chromium.

### Fixed

- Recordings redacted text in scripts that looked like credential parameters
  (`;this.sessionX=function`), so replays of some sites (BBC) failed; scripts and styles are now
  kept byte for byte.
- An `<input>`'s children (added by a script) were laid out.

## [0.4.1] - 2026-11-16

### Fixed

- Page loads settled their timers twice (0.4.0), doubling the settle time of timer-heavy pages.

## [0.4.0] - 2026-11-16

### Added

- Sessions from the shell: `pageon open URL` keeps a named session (`-s NAME`) open between
  commands (`click`, `type`, `view`, `find`, `screenshot`, `call`, …); `pageon skill --install`
  writes an agent skill.
- The viewer: `--ui` serves a loopback page with every step in words, the page before and
  after, and what the model read; `--approve` asks there before writes leave; `Space` pauses.
- Sign-ins that renew: `--sign-in login.flow.json` runs the sign-in workflow when a page asks
  for it again; writes are never resent.
- Expectations: `url`, `see`, `no`, `request`, `download`, checked after an action with
  evidence (`expect` on MCP, `--expect` on the CLI with exit 8, `expect=` in Python).
- Cost: every MCP reply carries `cost` (tokens, wall and page time); `pageon replay FILE
  --report` prints totals and p50/p95/p99.
- `pageon audit URL`: how ready a page is for agents (names, actions, page tools, view cost,
  access, health, layout thrashing), with the fixes worth the most first; `--json`,
  `--fail-under N` (exit 9).
- WebMCP form tools (`<form toolname>`) and Chrome's `WebMCP` DevTools domain.
- Platform: named form access and `RadioNodeList`, the Popover API, canvas text,
  `document.write` while parsing, `error` and `unhandledrejection` events (other origins
  muted), `document.styleSheets` and `insertRule` with the rules in layout (CSS-in-JS),
  inserted `<link>` loads with events, `document.fonts`, `select.add`, `new EventTarget()`
  and subclasses, `DOMRect`, `Symbol.toStringTag`, SVG element interfaces.
- Iframes scripts create: an `about:blank` window at once, then the `src` loads in its place;
  a sandbox without `allow-same-origin` gives an opaque window. The window's `load` waits for
  the page's frames.

### Changed

- Layouts of the same page reuse their layout document: stylesheets stay parsed and rules no
  class or id of the page can match are left out. GitHub's home page uses a third of the CPU.

### Fixed

- `<noscript>` content no longer shows while scripts run.
- Event handlers run in the order they were set; `event.source` of messages posted through a
  frame's window is the page.
- Inline script errors carry the document's line numbers and URL.
- Streams work on pages with an AMD loader or CommonJS globals.
- `performance.measure` accepts empty options and timing names (`navigationStart`).
- A thrown `DOMException` is reported by its name.
- Canvases appear in screenshots.
- Workflow URL checks keep the port.
- Buttons size to their content.

## [0.3.0] - 2026-11-16

### Added

- Editing: selection and live ranges, `contenteditable` editing through `beforeinput`, text
  selection in fields, and the clipboard (one per session, never the host's). ProseMirror,
  Lexical and Quill take typing, formatting shortcuts and paste.
- `select REF TEXT` selects text in any element; `paste` pastes; outcomes report what an action
  copied.
- Passkeys: sites' WebAuthn sign-in and registration answered from a store the broker holds
  (`--passkeys FILE`); keys never reach the page process.
- `--profile chrome` in the release binaries; `--platform` picks the platform it reports;
  `--signature-tag` for agent programs that verify their own tag; a site asking for a signature
  (`Accept-Signature`) is reported as `signature required`.
- Writes carry `read-from:<site>` labels for guards and approvers; `--cross-site-writes refuse`
  refuses a write to a site after the agent read another site's content, unless approved.
- IndexedDB, kept per origin for the session across reloads and tabs.
- `pageon replay ep.json --trace trace.zip`: a recorded run in Playwright's trace viewer
  (actions, the page after each, console, network).
- `pageon mcp --otlp URL`: one OpenTelemetry span per tool call, under the client's
  `traceparent`.
- Dedicated workers (classic and module) on the page's virtual clock, with `ArrayBuffer`
  transfer, `importScripts` and `blob:` worker scripts (`URL.createObjectURL`).
- `<iframe sandbox>`: sandboxed frames get an opaque origin without `allow-same-origin`, run no
  script without `allow-scripts`, and need `allow-forms`, `allow-popups` and `allow-modals` for
  forms, popups and dialogs.
- `browser_find`: searches the whole page, including what the view's budget left out, and tells
  elements with the same role and name apart (`(1 of 2, under "Ada")`).
- Outcomes are `unknown` when nothing changed yet and a timer the action set is still due,
  with the wait that lets the page finish.
- Detail levels: `browser_observe {"detail": "compact"}` (and `pageon mcp --detail`,
  `Episode(detail=)` in Python) leaves text runs out of the view.
- Credential URL parameters (`token`, `code`, `sig`, session ids, …) are `[redacted]` in views,
  outcomes, errors and saved recordings; recordings still replay exactly.
- PDFs, Markdown (including `llms.txt`) and plain text open as pages: headings, paragraphs and
  links with refs; hidden PDF text is marked; no scripts or source markup.
- `goto download:N` (over MCP, `browser_open` with `download:N`) opens a download as a page.
- `pageon fetch --prefer-markdown` asks sites for their Markdown rendition, labelled
  `source:server-markdown`; `Content-Usage` preferences (header or robots.txt) are shown.
- Web Animations and `scheduler.postTask`/`yield` on the virtual clock; `navigator.permissions`
  and `Notification.permission` (never granted), `userActivation`, `sendBeacon`,
  `hardwareConcurrency`, the PDF viewer lists, `screen.orientation`, `screenX`/`screenY`.

### Changed

- `type REF` into an editor types over its content key by key instead of replacing it.
- `--profile browser-compatible` is now `--profile chrome` (the old name still works) and
  reports the host's platform instead of Linux.

### Fixed

- Pages see UTC caged and in-process; the sandbox showed a wrong zone, in-process pages the
  host's.
- `pageon mcp --budget` applies in the sandbox (caged tabs kept the default 4,000).
- `DOMException` is an `Error` (`instanceof Error`, `String(e)` gives its name and message).

## [0.2.0] - 2026-11-15

### Added

- Anthropic's browser and computer toolsets and OpenAI's computer tool run on pageon:
  `Browser.toolset(...)` in Python, `pageon/toolset/*` on `pageon mcp`.
- Right, middle, double and triple clicks, modifier keys, key chords and sequences, held keys,
  typing into the focused field, and the wheel at a point, for every client (Playwright's
  `dblclick`, right clicks and `Control+A` over CDP).
- `pageon::Config` and `pageon::mcp::serve_with`: embed a session configured as the CLI's
  flags configure it.
- `pageon::threat_model` on docs.rs.
- Web Crypto (`crypto.subtle`: SHA, HMAC, ECDSA P-256, Ed25519, AES-GCM), streams
  (`ReadableStream`, `TransformStream`, `TextDecoderStream`, `Response.body`), `DOMParser`,
  `NodeIterator`, `MessageChannel`, user timing, `screen`, `CSS.supports` and `InputEvent`.

### Changed

- Secrets are filled into fields at once, as a password manager fills them, never key by key.
- Chinese, Japanese, Thai, Lao, Khmer and Burmese break lines by dictionary, without ICU4X
  warnings.
- Release binaries are built with LTO and without symbols: smaller downloads.

## [0.1.0] - 2026-11-15

The first release.

### Added

- 🧠 **The engine**: its own DOM, V8 with bindings generated from the WebIDL standards, Stylo
  and Taffy layout with bundled fonts, an accessibility tree, the HTML event loop on a virtual
  clock, and networking with the Fetch rules, CORS and cookies.
- 👀 **The agent view**: compact, quoted, token-budgeted pages with stable refs, diffs between
  steps, marks for hidden text and input traps, and screenshots with set-of-marks.
- ⚡ **Actions**: click, type, upload, press, select, hover, drag, scroll, wait and navigation,
  each with a typed outcome or an error that says what to do next.
- 🛡️ **Safety**: pages in a sandboxed content process, origin sets, approvals, a guard program,
  a secrets vault and staged files released by the broker, an honest identity.
- ⏪ **Reproducible sessions**: recording and replay on the virtual clock, exact reset to any
  step, lookahead on a fork of the page, and workflows that rerun a task without a model.
- 🔌 **Interfaces**: the `pageon` CLI, an MCP server (stdio and Streamable HTTP; MCP
  `2026-07-28` and earlier), CDP for Puppeteer and Playwright, WebDriver BiDi, a Python package
  with a BrowserGym backend, and the Rust crates.

[Unreleased]: https://github.com/hupe1980/pageon/compare/v0.11.0...HEAD
[0.11.0]: https://github.com/hupe1980/pageon/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/hupe1980/pageon/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/hupe1980/pageon/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/hupe1980/pageon/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/hupe1980/pageon/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/hupe1980/pageon/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/hupe1980/pageon/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/hupe1980/pageon/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/hupe1980/pageon/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/hupe1980/pageon/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/hupe1980/pageon/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/hupe1980/pageon/releases/tag/v0.1.0
