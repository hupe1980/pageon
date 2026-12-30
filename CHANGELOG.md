# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), and the project adheres to
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Security

- The sandbox is procage 0.17.1. On Linux, a hijacked page process can no longer end your other processes, and where it runs in namespaces of its own (tier T1) it cannot change the permissions of your files.
- The `Content-Security-Policy` of a page applies as in Chrome, from the header and from `<meta>`: to scripts, handlers, `eval`, WebAssembly, requests, frames, workers, forms and `<base>`. Before, a script injected into a page of a site that forbids it ran.
- A script that is not what its `integrity` attribute says does not run.
- A typed secret no longer leaves its site as a WebSocket subprotocol or in a close reason. Subprotocols pass the same checks as every request header.
- A `POST` whose address names an operation or a method (`?query=`, `?id=`, `?_method=DELETE`) is a write. Before, it could pass as a read and leave without a decision.
- A proxy variable that cannot be read fails the request. Before, it was ignored and the request went direct.
- Cookies that a WebSocket or EventSource handshake sets are kept, the `HttpOnly` ones in the broker only, and recordings hold them redacted.
- What a guard, an approver or a refusal shows holds `secret://name` in place of the secret in every encoding.
- After a person signed in during a takeover, the session counts as theirs: writes of its pages are held.
- `fetch` with `mode: 'no-cors'` sends only headers that a form could send.
- `browser_crawl` refuses host names that would write outside `--crawl-dir`.
- PDF: a small file with nested forms or a large character map can no longer keep the reader busy, and text that is transparent, clipped away or covered is not given as visible.
- A frame below another site has its own `localStorage`, `sessionStorage` and IndexedDB for each site around it, as in Chrome. Before, a widget saw the same storage on every site and could recognise the visitor.
- A worker made by a sandboxed frame has an opaque origin too. Before, its requests could carry `SameSite` cookies.

### Added

- PDF viewers that draw on a canvas are read. The transparent words they lay over the drawing are `drawn-text` in the agent view and part of Markdown and plain text. Transparent text over a blank canvas stays `hidden-text`.
- `browser_act`, `pageon do STEP…` and `tab.act([...])` in Python and TypeScript: up to 16 steps in one call, e.g. a whole form. The run ends at a failed step, a refused request, an invalid form or a new page, and says what did not run.
- An expectation that does not hold yet gets up to 5 s of page time. `wait` with an expectation ends as soon as it holds.
- `type` fills date, time, month, week and date-and-time fields, and the view shows their value. Text of another format is the error `malformed_value` with an example.
- A page longer than the budget is read in parts: the last line of a part, `@more 62 % of the text is left: --from 15204`, says how to read on. For Markdown and text, in the CLI, MCP, Python and TypeScript.
- The first view of a site whose writes are held or approved one by one says so in a line, `@writes …`.
- `document.modelContext.waitForToolsUntil`, as in Chrome 160.
- `npm install pageon` brings the browser, in a package for each platform and without an install script. `npx -y pageon mcp` starts the MCP server.
- Python and TypeScript: `browser.tools()` gives a model the browser in any SDK, as name, description, JSON Schema and a function.
- Python and TypeScript: `stderr="ignore"` keeps the browser's messages out of yours.
- A window size for each tab: `--viewport 390x844` on every command with a session, `viewport` in Python and TypeScript, and the step `resize 390x844` on an open page. Scripts, media queries, views, clicks and screenshots use it, tabs the page opens have it, and a view names it when it is not 1280×720.
- CDP: `Page.setBypassCSP` (Puppeteer's `setBypassCSP`) loads documents without their policy. Before, it reported success and did nothing.
- Rust: `LoadOptions::bypass_csp` and `PageErrorKind::Policy`.
- `resizeTo`, `resizeBy`, `moveTo` and `moveBy` exist and do nothing, as in a tab of Chrome.
- Rust: `MarkdownOptions::from`, `Dump::TextPart` and `Surface::TypeScript`.
- Rust: `LoadOptions::viewport`, `Action::Resize`, `Document::set_window`, and `Viewport` is parsed from and printed as `390x844`.
- A link, a form, `location` or a new `src` or `srcdoc` sends a frame to another page, so an agent can sign in or pay in a frame. The outcome says `frame "…" went to "…"`. Before, it ended as "navigating a frame … is not supported".
- Frames with `data:` and `blob:` addresses load, and a file at the address of a frame is a download.
- `<meta http-equiv="refresh">` is followed when it is due while the page settles.
- CDP and BiDi: `Page.navigate` and `browsingContext.navigate` work on frames, and clients are told of frames that appear, change or go within a page.
- Rust: `Outcome::frames`.
- `view data` also reads microdata (`itemscope`, `itemprop`), which one website in five uses, in the form of JSON-LD. `data:` in the header and `prices_not_shown` count it too.
- Buttons with `command` and `commandfor` open and close dialogs and popovers, and the page gets the `command` event. Before, a click on them did nothing.
- `<dialog>`: `requestClose`, `closedby`, `beforetoggle` and `toggle`.
- The view says `expanded` for a button that opens a popover or a dialog.
- `setPointerCapture`, `releasePointerCapture` and `hasPointerCapture`: sliders and carousels that capture the pointer can be dragged.
- `document.open`, `write`, `writeln` and `close` work after the page has loaded, as pages use them to fill an empty frame. Before, they threw.
- `getHTML`, `setHTMLUnsafe`, `Document.parseHTMLUnsafe`, `Element.part`, `StorageEvent`, `CompositionEvent`, `navigator.maxTouchPoints`, `crossOriginIsolated`, `print`, `stop` and `currentSrc`.
- XPath 1.0: `document.evaluate`, `createExpression`, `XPathEvaluator` and `XPathResult`, `xpath` locators in Playwright, Puppeteer and BiDi, and `XPath` in `pageon-dom`.
- Images finish loading for scripts, without a request: `load` and `error` fire, and `complete`, `naturalWidth`, `naturalHeight` and `decode()` answer. Before, a page that showed something once its picture was there never showed it.
- `caches` (`Cache`, `CacheStorage`) in memory, as long as the document lives. Discord waited for it without end.
- `cssRules`, `insertRule` and `deleteRule` of `@media`, `@supports`, `@container`, `@layer` and `@keyframes` rules, at any depth, and the interface of each kind of rule. CSS-in-JS libraries (Stitches) build their styles with them.
- Customized built-in elements: `customElements.define(name, class, {extends: 'a'})`, `<a is="…">` and `createElement('a', {is})`.
- Synchronous `XMLHttpRequest`, and `importScripts` at any time in a worker's life, as Outlook uses it. One task waits for at most 500 answers, and waiting does not count to its time limit.
- `new Audio()` and `style['background-image']`.
- A module worker from a `blob:` address starts when `worker-src` allows it. Before, `script-src` had to allow it too.
- `insertRule` refuses text that is no rule, and closes a block that is left open.
- Nodes move between a page and its frames of the same origin, with their listeners and values, and `adoptedCallback` runs. Before, it was an error, so chat widgets such as Intercom's did not start and Airbnb showed a third of its page.
- Observers, `getComputedStyle`, ranges and XPath take nodes of a frame of the same origin.
- An attribute answers as a node. `createAttribute`, `setAttributeNode`, `lookupNamespaceURI`, `lookupPrefix`, `isDefaultNamespace` and `DOMRect.toJSON`.
- A page reads lists, forms, styles and storage of a frame of its origin by index and name. Before, `frame.document.forms[0]` was `undefined`.
- A redirect that says `Content-Encoding: gzip` and has no body is followed. Before, the sign-in of Microsoft failed with it.
- Web Crypto has what sign-in pages and password managers use: RSA-OAEP, RSA-PSS, RSASSA-PKCS1-v1_5, AES-CBC, AES-CTR, keys of 192 bits, PBKDF2, HKDF, ECDH, X25519, `deriveBits`, `deriveKey`, `wrapKey` and `unwrapKey`; AES-GCM takes nonces of any length and short tags. A replay sends the same bytes.
- `BroadcastChannel` between frames, workers and tabs, `storage` events, `navigator.locks`, `cookieStore`, `navigator.storage` and the `QuotaExceededError` class. A sign-out in one of the agent's tabs reaches the others.
- `--save-state` and `--state` hold the site's databases (IndexedDB) too, in Playwright's format: a sign-in with Firebase lasts. A warning names what the format has no place for.
- `--save-state` works with `pageon mcp --http`.
- "Export" buttons work: a file that a page makes itself and saves through a link with `download` (`blob:`, `data:`) is a download, with the name the page gives it. Before, the click ended in "the blob: scheme is not supported".
- A page or PDF that a page makes and opens in a window or in its place (`window.open(URL.createObjectURL(…))`) opens.
- Frames have a place in the history: after a link in a frame, `back` returns the frame to its page and leaves the page around it as it is. `history` and `navigation` work in frames, and a page that is loaded again has its frames where they were. Steps that frames make by themselves are skipped.
- `window.navigation`, the Navigation API of all major browsers since January 2026. Pages that route with `navigate` and `intercept()` change in place. The agent's `back` and `forward` tell the page, which cannot cancel them.
- Pages hear that they are left: `beforeunload`, `pagehide` and `visibilitychange` fire as in Chrome 160, also when a tab closes and for frames, so drafts that a page saves at the last moment are there when the agent returns and in the saved state. `unload` does not fire, as in Chrome.
- An outcome says when the page left behind warned of unsaved changes.
- The `formdata` and `pageshow` events, `FormDataEvent`, `PageTransitionEvent`, and the older `initMouseEvent`, `initUIEvent` and `initKeyboardEvent`.
- A page that asks for the focus with `autofocus` gets it as it opens, with and without scripts, so the view names the field and `press` goes there. Frames of other sites cannot take it.
- `document.activeElement` is the `<iframe>` when the focus is in a frame, also one of another site.
- `CompressionStream` and `DecompressionStream` (`gzip`, `deflate`, `deflate-raw`, `brotli`), so pages can unpack their data. A document may unpack 512 MiB.

### Changed

- A change on a page with rules like `html:has(dialog[open]) .page` restyles what they name, not the whole document. A recorded stripe.com loads in 0.7 s instead of 1.8 s, and tagesschau.de with `--whole-page` in 2.3 s instead of 9.2 s.
- `fetch --dump markdown --whole-page` reads the page in a window 16,384 px high after scrolling through it. Sections that a page hides off screen and long virtual lists are in the text; a list of 300 rows gave 24 before. `Env::recorded_steps` gives the steps instead of their number.
- A menu or dialog that hides the page behind it (`aria-hidden`, `inert`, modal) costs its own lines. The page is one line, `@behind e9: 88 lines …`, and its refs stay. Before, opening a Radix select sent 428 lines and closing it 411, and links got other refs.
- A diff is against the one of the last four views that makes it shortest: `@diff v3→v5`.
- Elements that something covers, or no longer covers, are one line of a diff: `@covered-by:e9: e3 e4 e5`.
- What a page has made `inert` is marked `inert`.
- The root of a React app and its portals are no longer listed as `clickable` or `droptarget`: they listen for everything. A film page has 32 lines less.
- `jsonld` of `view data` is now `structured`: JSON-LD, then microdata. `omitted` counts it by that name.
- Frames load while the clock of the page stands still, as fast as the page can see them. Before, the page's timers ran first, so a page with a time limit for its frame showed its fallback.
- The clock of a page also waits for messages between documents of different origins, so a time limit for the answer of a frame holds. `wait` lets the time pass in frames of other origins too.
- Markdown over the budget no longer gives the start and the end around a gap: the first part ends where the next begins. `view text` respects the budget.
- Advice in TypeScript names its own options, and the last lines of Markdown name those of the caller.
- `back` without an earlier page is the error `no_history`. The `error` of `browser_lookahead` has the form of the others. `browser_scroll` without a direction goes down.
- The header of `find` no longer explains its order, and a focus that moves is one line in a diff.
- For a local app, advice names `--local` before `--private-network`.
- `find` ranks and quotes a control by its table row, list item or article: `button e9 "Delete" (2 of 3, in "Bob bob@x.test")`.
- An outcome no longer says `settled idle after 0 ms`: only time that passed is told.
- An outcome names up to three requests that failed or were refused, without their query, and `view requests` lists the requests of actions.
- An unknown or mistyped argument of an MCP tool is an `isError` reply that names the arguments the tool takes. Unknown ones were ignored.
- An approval through the MCP client also covers `browser_type` with `submit`.
- Rust: `Facts::pass` and `Action::Await` are new.
- Rust: `StreamKind::WebSocket` has no fields. The subprotocols are the request header `sec-websocket-protocol`.
- BrowserGym: `dblclick`, `mouse_click`, `mouse_dblclick`, `mouse_move`, `keyboard_insert_text`, and `click` with a button and modifiers.
- `pageon-bench webstone` compares engines by pairs of the same task.
- A replay gives each request of a step its own recorded answer, whatever order they leave in, and names the request at which it stops.
- Sites built from web components open faster: components share the text and the rules of their stylesheets, and slots are found in one walk. A recorded reddit.com replays in 2.4 s of processor time instead of 12.4 s.
- The help of a command lists only options that act there. `crawl` no longer takes options for sign-ins, identity and dialogs, which it refused or ignored, and `audit`, `cdp`, `replay` and `workflow run` no longer take `--budget`.
- Rust: `verify::OpenPage` gives an open page its `Facts`, and `PasskeyCall::Create` has no `client_data_hash`.
- Rust: `Dom::adopted` gives `Arc<str>`, and `Page::defined` and `LayoutOptions::defined` must be sorted.
- Rust: `Exchange::ms` is an `Option<u64>`, and `Exchange::poll` and `Recorder::refused` are new.
- `fetch --viewport` also applies to the page's scripts and to screenshots. Before, only dumps were laid out in it.
- BrowserGym: a page opens in the window its task or the environment asks for. Before, `viewport` was ignored.
- `replay` refuses `--viewport` and `--dialogs`: the recording sets both.
- The agent view names the region again after a nested one: `## main` before the article below a breadcrumb, `## page` before what is outside every region. Before, such lines read as part of the nested region, and `audit` counted them there.
- A click or move to a point beyond the window is the error `outside_window`. Before, it went to the page's root.
- Rust: `layout`, `capture`, `ax`, `markdown`, `boxes` and `view` take no viewport: a document has its window.
- IndexedDB is pageon's own, in place of a vendored script library. A write costs what it changes, not the size of the database: 20 times less with 5,000 records.
- `--save-state` keeps the file up to date after each action, and replaces it as a whole. Before, it was written at the end, and a killed process lost it.
- Rust: `Session::set_storage_state` and `Sandbox::set_storage_state` say what they could not read; `Session::storage_state_since`, `StateFile` and `McpOptions::state_file` are new.

### Fixed

- A page that asks again each time a request is refused no longer does so a thousand times in a step. When one address keeps failing, each failure comes later on the page's clock, without real waiting. A recorded tiktok.com takes 1 s of processor time instead of 17 s.
- What is around a slot is no longer `:hover` or `:active` when the slot with the hovered or pressed element has left.
- `IntersectionObserver` and `ResizeObserver` hear of a window that gets another size, in frames too. Before, only a page with a `resize` listener or another change noticed, so lazy sections stayed away and charts kept their size after a `resize`.
- An observer that a page makes in its own callback hears of its target in the next frame, as in browsers, and sizes are told before visibility. Floating widgets that do so ran up to 100 times a frame; a step on notion.com takes 3 s instead of 9 s.
- A line through text within a line through text is one `~~…~~` in Markdown. Before, a struck link in a struck block read `~~~~[…](…)~~~~`.
- Menus that open on `pointerdown` stay open after a click: a page that cancels it gets no mouse events and keeps the focus (Radix, tldraw), and `inert` content takes neither the focus nor the pointer (React Aria).
- A `part` attribute that changes no longer ends the page (Shoelace and other web components styled with `::part()`).
- The release of a click goes to what is under the pointer then. A button that a page moves there during the press gets no click.
- The focus stays out of hidden elements and leaves what becomes hidden, disabled or inert. Tab follows positive `tabindex`, shadow trees and slots, and stops once in a group of radio buttons.
- `click`, `auxclick` and `contextmenu` are `PointerEvent`s. Pointer events have `width`, `height`, `pressure`, tilt and `getCoalescedEvents`, and mouse events their `view`. A click of the keyboard or of `element.click()` has `detail` 0, and the space bar clicks when it is let go.
- Functions of a CDP client (`exposeBinding`, `exposeFunction`) are there before the first script of a page. Before, they came after the load. Calls from a frame name that frame.
- `mouseenter` and `mouseleave` (and their pointer events) reach each element the pointer comes into or leaves. Before, only the innermost one got them, and a menu item with a link inside did not open.
- `getClientRects()` is empty for an element that is not displayed, so jQuery's `:visible` is right, and has one rect a line for an inline element. `checkVisibility()` is `false` for `display: contents`.
- Enter clicks `<input>` buttons and sends the form from a checkbox. The space bar also works file, color and image inputs.
- `popovertarget` works on submit, reset and image inputs. `tabIndex` is 0 for disabled controls and links without an address.
- `console` has `clear`, `dirxml`, `countReset`, `timeLog`, `timeStamp`, `profile` and `profileEnd`.
- `getComputedStyle` answers properties that pageon does not lay out (`writingMode`, `resize`, `scrollSnapType`, `webkitLineClamp` and 64 more) with their initial value. Before, they were `undefined`, and libraries that place menus, such as Floating UI, stopped with an error. `CSS.supports` and `@supports` still say that they are not supported.
- `back` after a jump to a `#fragment` returns to the place in the page from before the jump. Before, it stayed.
- A page's own `history.back()` happens as soon as its script is done, not when the page has come to rest, and what the page loads for it is waited for.
- A reload keeps `history.state` and its entry, and `performance` tells a reload and a return from a new visit. Following a link to the current address adds no entry.
- `history.replaceState` with a typed secret in the address no longer shows the secret in the tab's history.
- `browser_view` with `kind: data` keeps to `--budget`. Before, it always had 4,000 tokens.
- `pageon replay --help` no longer lists `--viewport` and `--dialogs`, which a replay refuses.
- A press that moves a little inside a button clicks it. `click` goes to the nearest element that holds press and release.
- Frames that a script fills are in the view, and an editor in such a frame takes typed text.
- `DOMParser` leaves declarative shadow roots as templates, as browsers do.
- The answer to a request could get lost while a frame of another origin, or another tab, waited for one too: a script or `fetch()` then never finished.
- The timers and connections of a frame end when it goes to another page or its `<iframe>` is removed.
- A picture whose `max-width` or `max-height` is smaller than its border keeps the size of its border, as in Chrome.
- Scripts in the markup of a page get their `load` and `error` events. Before, only inserted ones did.
- CDP `Emulation.setDeviceMetricsOverride` and BiDi `browsingContext.setViewport` change the width and height of the page. Before, they reported success and did nothing.
- `change` of a media query comes before animation frames and observers.
- `screen.orientation` is portrait in a window that is higher than wide.
- Text that `::before` and `::after` add inside nested inline elements, such as an icon in a link in a paragraph, is laid out and read. Before, it was missing.
- Generated text with `visibility: hidden` is no part of a name: `link "Code Code"` is `link "Code"`.
- An element that wraps the regions of a page is no `droptarget`, and the name of one holds only text that is shown.
- A workflow can be saved after a second `open`.
- A takeover ends when its client goes away, and the CLI ends quietly when its reader has gone (`| head -1`).
- An input that is no address is not called a local file.
- Python: `expect="…"` and `act("…")` take one string.
- A diff no longer reports as removed what only the budget left out: its last line, `@left-out`, names it.
- An error that a reply told is not repeated in the next observation.
- `select` with several options on a dropdown that takes one is an error.
- Controls inside an element with `aria-disabled` show as `disabled`.
- `click 120,40` and `hover 120,40` work in the shell and in `browser_click`.
- `WebSocket.close()` closes with a handshake and `close` fires, with 1006 when the server does not answer within 5 seconds.
- `page.html?x=1` and `file:///…/page.html?x=1` open the file.
- A refused write to an allowed origin asks for an approver, not for the origin.
- Preloaded addresses with `&amp;` are requested once, decoded.
- `pageon replay` and `browser_reset` work on sites whose requests overtake each other: answers come in the recorded order and as late as they came.
- Requests that the policy refused are in the recording and are refused again in a replay.
- A page that sends an `Authorization` header, or a credential in an address, can be reset and replayed. The recording holds neither.
- A reset that fails changes nothing: page, storage and recording are as before the call.
- Messages between documents of different origins are delivered in the order they were sent. Before, the order changed from run to run, and those sent in a `load` handler waited for the next action.
- A workflow parameter whose value holds `{{name}}` is put in as it is.
- Links in transformed, scaled or scrolled boxes are where Chromium has them, and clicks on them land.
- Menus that leave a box which clips its overflow are seen when their containing block is further out. A fixed menu moved out of the window by its own width is not.
- Boxes with a `z-index` inside boxes that clip are painted and hit in the right order.
- Form controls have the default size, font and label of Chromium: `date`, `time`, `range` and `color` fields were 6×6 px, and `type=SUBMIT` had no label.
- Table rows and cells under `display: contents` have their text.
- Lists follow `start`, `reversed`, `value` and `type` in screenshots, with letters, Roman and Greek numerals.
- Markdown keeps what a list holds outside an `<li>`: links, text, and items in elements that group them.
- A changed attribute that `attr()` reads changes the content it generates.
- Pages with thousands of siblings, options or radio buttons no longer take time that grows with the square of their number.
- TypeScript: a call that waits for its turn ends with its `signal` and is not sent. Before, it ended when the calls before it had.
- Styles that a script sets are parsed as in Chrome: an invalid value changes nothing, a value cannot add a second declaration, shorthands and longhands agree, and the first script of a page may use every property. Gradient text that a script styles was missing from views.
- Attributes that scripts write take effect: `iframe.srcdoc` and `sandbox`, `button.formAction`, `output.value`, `progress.value`, `style.disabled` and more. `insertRow`, `insertCell`, `cells` and `cssRules[n].style` exist.
- Scripts, modules and stylesheets load from `data:` and `blob:` URLs.
- `iframe.contentWindow` is the same object from the insertion of the frame on, and frames inside inserted frames load.
- `Temporal.Now` and `Intl.DateTimeFormat` without a date tell the time of the page, so replays match.
- `XMLHttpRequest` decodes text with the charset of the response or of `overrideMimeType`.
- Custom element reactions run in the realm of their element and in Chrome's order, also for `dataset`.
- `pageon https://example.com` names the two commands that take an address.
- `pageon open --approve=client` is refused: a named session has no client to ask, and every write was declined without a word.
- An `<input>` with an unknown `type` is the text field that HTML makes of it: it takes typed and pasted text. Before, it stayed empty. `fetch --no-sandbox` ends the requests of an action after `--timeout`.
- One operation gives one mutation record, propagation stopped before a dispatch stays stopped, and `localStorage` keeps any string.
- `sessionStorage` belongs to a tab. Before, all tabs of a site had the same.
- `localStorage[0] = 'x'` keeps the item, and an item named like a method (`getItem`) no longer hides it.
- Relative addresses work in `srcdoc` and scripted frames, and `document.baseURI` follows `<base>`.
- `frames[0]` and `frames.length` know a frame as soon as its `<iframe>` is there, in document order. An `<iframe>` that is moved loads again, as in browsers.
- A request with a cookie or header that is not ASCII is sent. Before, it failed.
- The constructors of the platform say how many arguments they need (`Event.length` is 1).
- Frames, workers and tabs of a site share one IndexedDB, with `versionchange` and `blocked`. Before, each document had a copy and the last to write won, so records were lost.
- What a page drops is given back: elements, rectangles, lists, events and what hangs on them. A page that replaces 1,000 elements 400 times takes 73 MB instead of 648, one that measures 800,000 rectangles 56 instead of 804. Before, a long data grid filled the memory of the page, its script was stopped and rows stayed empty, and replays of it differed.
- `performance.now()` counts from the start of the navigation, for each frame from its own, and `responseEnd` and `domLoading` tell when the document came. Before, the first script read 0, and dingtalk.com called itself without end.
- `pageon replay`, `reset` and `browser_reset` work for sessions with screenshots. Before, they stopped where a screenshot had loaded an image, which no step asks for. A page that sends something after the last step no longer makes its recording unusable ("surplus after final step").
- `fetch --replay --whole-page` scrolls as far as the recording did. Before, it went further and showed rows that were never loaded.
- `postMessage`, `structuredClone` and databases take `ImageData`, `DOMRect` and `CryptoKey`.
- A listener object with a `handleEvent` that throws or is no function reports the error.
- A click that a script dispatches acts like `click()`: it follows links, ticks boxes, presses buttons and opens `<summary>`. Before, only its listeners ran.
- `new MouseEvent('click', {view: window})` works. Before, it threw and ended the script.
- A link with `download` to a file of its site saves the file. Before, the tab left the page.
- Two labels that name each other no longer end the page process.
- Animation frames run after the rendering update of the same frame. Before, their order with `IntersectionObserver` and `ResizeObserver` could depend on the time of day at which a page opened.

## [0.15.0] - 2026-12-27

### Added

- What a script made clickable has a ref: `clickable e4 "Berlin"`. Elements with a listener or handler for a click or press, and those where the hand cursor starts, are listed: table rows, column headers, cards, accordion headings, icons and items of a list that listens for them. A card's content follows below its line. Before, only an `onclick` attribute counted.
- Messages that come and go are not missed: an action's outcome quotes text that its scripts showed and took away again, `shown briefly (page data) "Could not save"`; `outcome.briefly` in Python.
- Text with a line through it stands between `~~` in the agent view and in Markdown: `~~$99~~ $79`.
- A control without a name has a hint from its markup, `button e7 hint:cart`, and `find` matches it. Of several alike, the one that only a class marks reads `class:active`. `aria-current` reads `current`.
- Pictures, video and sound are said: `image e3 alt:"Revenue by quarter"`, `video e5 captions:en,de`, `audio e6`, `canvas e4`. A screenshot of the ref shows a picture or canvas. Markdown links the files of players and their captions, and counts pictures without a text.
- Caption files (WebVTT, SubRip) open as text with times.
- `--convert 'audio/*=COMMAND'`: a program of yours reads files that pageon does not and prints Markdown. `Browser(convert=…)` in Python, `Config::convert` and `Converters` in Rust.
- A package for TypeScript and JavaScript: `Browser` and `Tab` on Node 24 and newer, without dependencies. The types of extracted records follow from the schema. `npm install pageon`.
- The view header names the structured data of a page: `data:Product`. The `data` view also has `languages`, `markdown`, `llms_txt` and `api` addresses, from the page and its `Link` header, and `prices_not_shown`: stated prices that the visible page does not hold.
- The view header names where a site's search is, `search:/find?q=`, when no box for it is visible: append the words and open the address.
- What the policy withheld is said: `held:algolia.net` in the header of the agent view and of Markdown, and in outcomes, names the sites whose requests by the page were refused. Before, a search that loads its results from another site read "0 results" and nothing else.
- The shapes of an inline SVG are elements. A bar, a region of a map, a seat or a link in a drawing has a ref when it can be clicked or has a name (`aria-label`, `<title>`), and is clicked where it is painted. Scripts measure shapes as in Chromium (`getBBox`, `getScreenCTM`, `getTotalLength`, `viewBox.baseVal` and others), so D3 charts with zoom, tooltips and transitions work.
- `window.event` and `SVGPathElement`.
- `:scope` in an extraction schema is the item itself. Before, it gave nothing.

### Changed

- Pages show what they show in a browser's tab: before the agent first acts, in a session without the user's identity, a page may send writes to any public site, not only to its own. Search results, lists and live channels that load by `POST` are there. With `--local` or the private network allowed, only writes to the page's own site leave. What the agent causes is held as before.
- What an agent searches for arrives: `QUERY` (RFC 10008), GraphQL requests of `query` operations and the search calls of Algolia, Meilisearch, Typesense and Elasticsearch are reads, although most are sent by `POST`.
- An act of the agent holds the writes of the sites loaded until then. A page of another site that opens later is untouched. Before, one click held every write of the session.
- Rust: `mime_type` is `media_type`.
- The `data` view lists the objects of `@graph` one by one, and `omitted` counts by kind: `{"languages": 40, "jsonld": 2}`.

### Fixed

- `innerHTML` of a `<script>`, `<style>` and other elements with raw text gives the text as it is. Before, it was escaped, and pages that keep templates in a `<script>` (Mustache, Handlebars, Underscore) showed markup as text or stayed empty.
- The scores of `crawl --query` no longer read `-0.00`.
- An icon button named only by the `<title>` of its SVG has that name: `button "Cart"`.
- `var length = 5`, `screenX = …` and other names of window attributes that a page may replace keep the page's value.
- `--profile chrome`: requests of frames have Chrome's header order for navigations, and `fetch` and XHR requests its `priority` header.
- A comma in an address of a `Link` header no longer ends it.
- An `<audio controls>` takes its 300 by 54 pixels.
- Python: `browser.tabs` has the page that a vendor toolset opened first.
- Python: the wheel also installs on free-threaded CPython 3.14 and 3.15 (`3.14t`, `3.15t`). `uv` can pick these by itself; before, it installed pageon there without the browser.

## [0.14.0] - 2026-12-27

### Breaking changes

- `--timeout`, `--time`, `--idle` and `takeover --timeout` need a unit: `30s`, `10m`, `2h`.
- `fetch --crop REF` is now `--ref REF`. The hidden `--cookies` alias of `--state` is gone, and `--scripts` cannot be combined with `--no-js`.
- Python: `tab.crop(ref)` is now `tab.screenshot(ref=…)`, and `tab.scroll(ref=…)` without a direction brings the element into view.
- Rust: `Profile::BrowserCompatible` is `Profile::Chrome`, `Live::browser_compatible` is `Live::chrome`, `cross_site_writes(bool)` is `refuse_cross_site_writes(bool)`, and `MarkdownOptions::whole` is `whole_page`. The profile name `browser-compatible` is gone: use `chrome`. `Passkeys::in_memory` is gone.
- `browser_crawl` refuses a `time_s` outside 1 to 3600 instead of adjusting it.
- A window that the agent's click opens loads as a background tab. Before, it was only reported.
- Rust: `Reason::Covered` has `choices` and `Reason::NoPointer` has `keyboard`.

### Added

- `pageon mcp --local ADDRESS` and `pageon cdp --local ADDRESS` open one app on this machine and no other private address.
- Python: `Browser(detail=…, timeout_s=…, max_bytes=…)` and `browser.open(url, expect=…)`; `local=` works together with `origins=`.
- `hidden` in `browser_crawl`.
- Nothing is left out silently. A collapsed control names what it holds, `button e1 "Products" collapsed {"Lamps"|"Chairs"|+9}`, and `find` looks into it. Markdown reads what one click opens (accordions, closed `<details>`, tabs) in place, between `@collapsed "Name"` and `@end`, and ends with a line that counts what it does not hold.
- `whole_page` for the Markdown of a session: `view markdown --whole-page`, `browser_view` and Python's `tab.view`.
- "Sign in with …" windows work: `window.open` returns a window, the two pages exchange messages, and when the window closes itself the page that opened it is current again. `Tab::popup` in Rust, `outcome.opened` and `outcome.closed` in Python.
- A click under a cookie banner or dialog is refused with the names and refs of its buttons. A button that only takes keys says so.
- A disabled control shows its tooltip, often the reason: `disabled title:"Choose a colour first"`.

### Fixed

- Text that a person sees is `text` also when `aria-hidden` takes it from screen readers.
- Markdown cut to its budget goes on after the cut at the start of a line.
- `--whole-page` keeps the first part of pages whose `<body>` is as tall as the window and has an `overflow`, such as many wikis. Scrolling there moves the window, as in browsers.
- Pages with `anchor()` or `anchor-size()` in their styles, such as github.com, are laid out again. Before, one such value in use left the whole page without boxes. pageon has no anchor positioning, and `@supports` now says so.
- A closed dropdown no longer takes the clicks of what lies below it: the section toggles of Wikipedia were refused as covered.
- `pointer-events: all` and the other SVG values work; a button with one inside an element of `pointer-events: none` was refused.
- A `GET` that asks for another method in `X-HTTP-Method-Override` or a header like it is a write: it needs the grant, the guard and the approval of one.
- A secret with an emoji is found when a page sends it as JSON escapes.
- `data:` pictures that are not base64 are painted, and a stray `%` in a URL no longer damages the text after it.
- Pages may send their own `Signature` headers. With an identity, pageon's replace them.
- `pageon open` started by a program with several threads no longer makes that program wait until the session ends.
- Python: `cross_site_writes="allow"` reaches the browser, and hints in errors name Python options.

## [0.13.0] - 2026-12-27

### Breaking changes

- `pageon_dom::Dom::get_mut` is no longer public; use the setters. `StyleChange::Children` names the child.
- `Document::dom_mut` detaches the document from its page's scripts: from then on it is the holder's own.
- `Document::capture` returns an `Rc<Capture>`: the same one while the page has not changed.
- `LoadOptions::default()` opens no local files. Use `LoadOptions::default().for_target(path)` for a file you name yourself; `pageon fetch ./page.html` works as before; `replay --live` and `workflow run` need `--allow-files` for local pages.
- `Layout::clipped` is now `Layout::out_of_sight`.
- `pageon_agent::visibility::HitIndex` and the paint orders and `pointer-events` of a capture are gone: the capture says for each control what covers it (`DomNode::covered_by`), as layout finds it.
- `LoadError::RedirectLoop` is gone: a redirect back to an address seen before is followed, as in browsers. More than 20 redirects are still an error.
- `Dump::MarkdownLinks`, `MarkdownInline` and `MarkdownPage` and `Document::markdown_links` are one `Dump::Markdown(MarkdownOptions { links, whole, hidden })`; `Read::Markdown` takes the same options, and `crawl_facts` a `CrawlRead`.
- Request rules are gone: `--request-rules`, `--rules-mode`, `request_rules=` and `rules_mode=` in Python, `RequestRules` and `RulesMode` in Rust, and `rules` in the session usage. Use `--block FILE` with a list in Adblock Plus syntax: `{"host": "ads.example"}` becomes `||ads.example^`. There is no report mode.
- `pageon_transport::Transport::preconnect` takes an `Arc<Transport>` and counts from the call, not from the first poll of its future.
- Python: `secrets=` takes `Secret` values and `files=` takes `File` values, also in `PageonEnv`; `browser.usage()` and `browser.permissions()` are methods; `call_tool(name, {...}, dialog=…)` and `workflow_run(workflow, {...})` take a mapping; `extract` reads several records (`items=`) and `extract_one` one; an async toolset is awaited. `pageon.browser` is no longer a module: import from `pageon`.

### Added

- `--block FILE` for every command that opens pages, `block=` in Python and `Config::block` in Rust: requests that an ad block list such as EasyList names are not sent. The `requests` view names the rule.
- `Config::filter` in Rust: a closure or a `RequestFilter` that refuses requests the policy would allow.
- `AsyncBrowser` in Python: everything `Browser` does, on asyncio. Cancelling a call leaves the browser usable.
- Canvas: transforms, clips, `Path2D`, gradients, patterns, dashes and line joins, `ellipse`, `arcTo`, `roundRect`, hit tests, shadows, all compositing modes, and `drawImage` with canvases and `ImageBitmap`s. Chart libraries draw, and PDF.js shows its pages. `OffscreenCanvas`, `createImageBitmap`, `ImageBitmap`, `toBlob` and `convertToBlob`, also in workers.
- `FontFace`, adding to and listing `document.fonts`, and `fonts` in workers.
- Python reads records into dataclasses and pydantic models: `tab.extract(Lamp, items="article")`. `local="localhost:3000"` opens an app on this machine. Answers have types, down to the keys of a receipt.
- `:has()` and `:nth-child(… of …)` in script selectors and stylesheets. Before, such a rule was dropped and such a query threw a `SyntaxError`.
- `:hover`, `:active`, `:focus`, `:focus-within` and `:target` in stylesheets: a menu that a stylesheet opens on hover opens when the agent hovers it.
- CSS animations and transitions: elements show where they end, and `animationstart`, `animationend`, `transitionrun`, `transitionstart` and `transitionend` fire on the virtual clock. Dialogs and toasts that wait for them now close.
- `getComputedStyle(element, "::before")` and `"::after"` answer for the pseudo-element, where many pages keep the name of their breakpoint.
- Container queries: `@container` rules match the size their container is laid out with, so components show the variant that fits. `container`, `container-name` and `container-type` apply, with size containment.
- `performance.timing`, `performance.navigation` and the `navigation` entry, on the page's clock; analytics beacons that read them no longer throw.
- `DOMMatrix`, `DOMPoint` and `DOMQuad` (`WebKitCSSMatrix`), which carousels and drag code use.
- `:indeterminate`, `:default`, `:in-range`, `:out-of-range` and `:lang()`, and `HTMLInputElement.indeterminate`. An indeterminate checkbox shows as `mixed`.
- XML in `DOMParser`, `XMLHttpRequest.responseXML`, `createDocument` and `createProcessingInstruction`, with namespaces, prefixes and entities; `XMLHttpRequest` answers as `blob` and `document`.
- Streams as request bodies, `Blob.stream()`, `Response.formData()` and `Request.formData()`; `fetch` and `XMLHttpRequest` read `blob:` and `data:` URLs.
- `structuredClone` and `postMessage` copy `Blob`, `File` and `DOMException`.
- `Range.createContextualFragment`, `stepUp` and `stepDown`, `HashChangeEvent`, `HTMLImageElement.complete`, `select[i]`, and writing `select.length`, `options.length`, `options.selectedIndex` and `options[i]`.
- The interfaces `HTMLDocument`, `XMLDocument`, `CDATASection` and `ProcessingInstruction`.
- `WebAssembly.compileStreaming` and `instantiateStreaming`.
- The view shows the text of rich text editors as their value, `pressed`, `unpressed` and `readonly`, progress bars and meters, the text of SVG pictures, and checkboxes, radio buttons and file fields that show only their label.
- `type` sets sliders and colours.
- Grids built of `role="grid"`, `row` and `gridcell` are tables in Markdown, with the columns past their edge.
- `--hidden` for `fetch --dump markdown`, `view markdown` and `crawl` (`hidden` in MCP and Python): after the visible text, what the page holds but does not show, such as closed menus and dialogs, after a mark that says so.

### Changed

- SVGs are painted as shapes at the resolution of the screenshot, so they are as sharp as the text beside them at any scale. Masks, filters and patterns look as in Chromium.
- Pages, canvases and SVGs share one rasterizer, `vello_cpu`: a chart's lines draw 8 times faster, text and images 2 to 5 times, and curves are within a thirtieth of a pixel.
- A canvas holds a bitmap only once something is drawn on it, and the canvases of a page hold at most 256 MiB together.
- A script stopped by the time limit is reported with its source, line and column.
- Pages take about 7 % less CPU on nine recorded sites (up to 15 % on github.com): `getElementById`, `window[name]`, id selectors and `compareDocumentPosition` no longer walk the document, and calls from scripts reach it faster.
- The next page of a site runs the scripts it shares with the pages before it from compiled code: on nine recorded sites a second visit takes about 18 % less CPU, a third 24 %.
- A page is laid out once: views read the layout the page's scripts measure with. Opening the nine sites takes about 6 % less CPU (up to 11 %), an action in a session about 29 % less (up to 46 %), and memory falls by up to 17 %.
- The page is captured for the agent once per state, not again to find an action's target and to write its reply: an action takes about another 34 % less CPU (up to 50 %).
- `pageon fetch` exits once its output is written, without freeing the page first.
- One rule decides what a person can see, for every view, `see` expectations, extracted data and actions. Text placed off-screen, clipped to nothing, filtered away or painted in no colour is marked `hidden-text`, headings and status messages included, and left out of Markdown; gradient text stays.
- A hidden control with a visible label can be used, such as a checkbox drawn by its label.
- Views, actions, screenshots and `elementFromPoint` agree on what lies on top, with clipping, rounded corners, stacking contexts and `z-index` as in browsers. A control is covered only when no part of it can be clicked, and one under a sticky bar is scrolled out from under it. A control with `pointer-events: none` is refused with that reason.
- Alerts are kept before other text when the budget is small, and a page nested too deeply for the view says so.
- WebMCP: `effectHint`, `outputTrustHint` and `audienceHint` of the newer draft count like the hints they replace. A tool description longer than 750 characters is withheld instead of cut.
- Tasks run in one order, as in browsers: timers, messages of windows, ports and workers, and network answers by when they are due. A page that keeps posting messages to itself still reaches its timers; timers nested five deep wait 4 ms.
- A script inserted with its code runs before the insertion returns, and `document.currentScript` names it.
- `error` events fire when the exception happens, also in workers; an error a `Worker` object does not handle reaches the page's window. `unhandledrejection` comes in a task of its own, so a promise handled by then is not reported.
- `Env` wrappers written in Rust return the environment they wrap from `Env::wraps` and forward only what they change.

### Fixed

Screenshots:

- Frames show what they hold, not only their background.
- A canvas is painted in the order of the page, also under a transparent layer (PDF.js, uPlot, maps), in frames and cut by rounded corners.
- No size a page chooses costs the screenshot: huge borders, dashes, transforms and SVG coordinates never ended, or ended the page's process, and a page of large SVGs took gigabytes. What is left out is in the notes.
- `background-clip: text` is painted, so gradient headlines show. Inline elements have their background images and rounded corners.
- `position: sticky` boxes stay in view, `<progress>` and `<meter>` are painted, `-webkit-text-fill-color` applies, backgrounds keep their position under a transform, repeat more than 500 times, and scaled images keep clean edges.
- `fetch --viewport` with `--screenshot` is refused; the size was ignored.

Views, Markdown and `extract`:

- The `text` view, the default of `pageon fetch`, leaves out what the page does not show, as the other views do.
- Content that fades in with a CSS animation is read; it counted as invisible. So is text shown inside an element of `visibility: hidden`.
- A word made of several elements is one word (`con<b>firm</b>ed` read "con firm ed"), and raised cents are no digits of the price (`$4<sup>99</sup>` read "$499" in Markdown). `extract` never reads two numbers as one.
- Markdown places cells that span rows or columns under their headers, joins a table with a header of its own (Ant Design), and reads tables that only lay out the page as text.
- Markdown keeps icon links with their accessible name, slides behind their tabs, the numbers of lists, line breaks in code and the space at the edge of an element. Empty list items are left out.
- A home page that marks only its lead story as `<article>` is read whole.
- Pages nested thousands of levels deep are read; they lost text or ended the page's process.
- An empty rich text editor has the height of a line, so it can be typed into.

Pages and scripts:

- `new URLSearchParams(new FormData(form))` holds the form's fields, as every constructor that takes an iterable; forms were sent empty.
- Aborting a `fetch` rejects its promise at once, and `XMLHttpRequest.timeout` and `abort()` work.
- `innerText` follows the HTML standard, also for elements that are not rendered. Next.js sites that read their data this way open.
- Stylesheets named by `@import` load and apply. `getComputedStyle` and layout read the new value of a property with a `transition`, and follow changes of `hidden`, `width` and other legacy attributes.
- `:checked`, `:disabled` and other state selectors in `querySelector` and `matches` read the live state, and `:scope` is the element asked. Selectors ignore case in quirks mode.
- Loops that wait for `Date` or `performance.now()` to change go on, and `WebAssembly.compile` and `instantiate` settle.
- Form controls sanitize values, keep to limits and steps, and select options as browsers do. A page with many thousand options opens.
- Custom elements, mutation observers, event listeners and handler attributes run when and with what the standards say.
- A frame sees a window of its own size and gets `resize`. `offsetTop` and its kin do not depend on scrolling and transforms.
- A change of `location.hash` fires `popstate`, then `hashchange` with both URLs. Reading `url.searchParams` no longer rewrites the URL.
- Canvas: the transform shapes a line's width, `fillStyle` takes every CSS colour and reads as browsers write it, and a new `width` clears the canvas.
- `setAttributeNS` and the other namespace methods keep the namespace and prefix; `createDocument(namespace, null)` has no element, and `style.setProperty(name, null)` removes the property.
- A table with a huge `colspan` or `rowspan` no longer makes layout fail.
- Errors in workers are listed with the errors of their page.

Sessions and interfaces:

- Python: after Ctrl+C during a call, every later call returned the answer of the call before it. Ctrl+C no longer ends the browser, threads that share one take turns, and `~` works in every path.
- A form posted to `http://` is sent once; it could be sent twice when the `https://` attempt failed late.
- On macOS a page's process that is busy ends with its browser.
- A connection opened ahead for a page's other origins carries the first request. Sometimes a second one was opened, and a server that answers one connection at a time held the page for 15 seconds.
- A recording with a `Vary: *` response replays.
- A passkey file that cannot be read is an error; the session used to start without its passkeys.
- BiDi `browsingContext.navigate` answers `invalid argument` to a `javascript:` URL.

### Security

- The broker refuses `file:` requests of the page process unless the operator allowed local files.
- `isSecureContext` is judged by the host: `http://localhost.example.com` is not secure.
- `Authorization` headers set by a script are dropped when a redirect leaves their origin, and cross-origin redirects must pass the CORS check.
- A page's own write is sent unasked only when the document that sends it is of the target's site too; a third-party frame could write to the page's site.
- Calling a page tool over CDP (`WebMCP.invokeTool`) counts as the agent acting, so later writes of the page are held.
- Sandboxed frames with an opaque origin send no `SameSite` cookies, and a page cannot replace or shadow an `HttpOnly` cookie. `HttpOnly` cookies set over BiDi stay with the broker.
- When one secret contains another, the longer one is redacted first; the rest of it stayed readable.

## [0.12.0] - 2026-12-25

### Breaking changes

- Single pages no longer check robots.txt by default, as in browsers. `--robots respect` (Python `robots="respect"`, `LoadOptions::robots`) turns the check on. Crawls respect it by default; `--robots ignore` (`CrawlOptions::robots`) now works for them too, but not from `browser_crawl`.
- `SandboxOptions::lookahead` (default off; `pageon mcp`, shell sessions and Python turn it on) decides whether the content process may fork. One-shot commands and crawls deny it, and `lookahead_tab` fails without it.
- A page's own writes to its own site are sent before the agent first acts, if the session has no vault, passkeys or imported state. Guards and approvers see them labelled `background`. After the first action, and in crawls, every write is held as before.
- HTTPS trusts the bundled Mozilla roots, not the system keychain. `SSL_CERT_FILE` names a PEM bundle to use instead, such as a corporate CA.
- `http://` navigations to public hosts try `https://` first and fall back when it cannot connect, as Chrome does.
- macOS builds and wheels require macOS 13.

### Added

- `pageon fetch URL --dump layouts` lists what made a page compute styles and layouts, and how often.
- `--dump requests` ends each line with the request's duration and when it was sent.
- Web Animations: `Animation.startTime` and `timeline` can be set. Sections that Framer Motion fades in on scroll now appear.
- Canvas pixels: `createImageData`, `getImageData`, `putImageData` and `ImageData`.
- Media elements: `canPlayType`, `play`, `pause` and the playback state, answering as a browser without the codec; `textTracks`, `addTextTrack()` and `VTTCue`.
- `IntersectionObserver`: `scrollMargin`.

### Changed

- Network answers reach the page as they arrive, not in request order. Inserted scripts run when they load unless `async` is `false`. Recordings keep each answer's delay; older recordings still replay.
- The settle window bounds timers, not the network: a request, or a frame whose server sends nothing, gets 5 s, then the page is read without it and the request is listed under `errors`.
- A request fails after 15 s without progress; one that keeps receiving may use the whole `--timeout`, as may a navigation's response head.
- A script task may run for 10 s (was 2 s).
- Markdown list items that hold blocks, such as result cards, keep a line for each block. Headings inside items carry no `#`.
- Canvas pixel calls and `AbortSignal.timeout()` throw a `TypeError` for integers out of range.

### Fixed

- `IntersectionObserver` applies `rootMargin`, clips targets by the scrolling and clipping boxes around them, and reports `isIntersecting` only from the smallest threshold. Invalid margins and thresholds throw.
- Markdown keeps the link target of cards built from floated or positioned blocks or a single image, and content that overflows a box with no height. Text hidden inside code blocks stays out.
- Pages whose root has no height of its own are read whole.
- Icon links whose image has alternative text but no size stay visible and clickable.
- Element boxes include CSS transforms, so content centred with `translateX(-50%)` counts as on screen.
- Inline-flex, floated and absolutely positioned flex containers fit the available width.
- A stalled preconnect no longer holds its origin's requests for longer than a second.
- Recordings load again when requests vary on headers such as `RSC` or `X-Requested-With`, or end with a request still open.
- Setting `document.domain` to the page's host or a parent domain does nothing instead of throwing.
- A form posted into a named iframe no longer navigates the page.
- A page that loads the same stylesheet text twice no longer crashes styling.
- A host whose address the resolver returns twice is dialed once per address.

### Performance

- Stylesheets, scripts, module imports, frames and a script's `fetch()` calls load side by side, and `POST`s no longer wait in line. qq.com's first view takes 3.5 s instead of 17–20 s.
- V8's Maglev is the top compiler tier; TurboFan is off. qq.com replays in 0.75 s of CPU instead of 1.40 s; a numeric loop can be 15 % slower.
- One watchdog thread keeps the script time limit instead of a thread per task (yahoo.com replay: 0.87 s → 0.66 s).
- Pages start from a V8 startup snapshot. A context takes 0.4 ms instead of 1.4 ms; the binary grows by 1.3 MB.
- A stylesheet change restyles only the elements it can reach (half as many on bbc.com), and a child added or removed restyles only its neighbours and later siblings.
- Observers share one layout, unchanged stylesheets are not read again, and inline SVGs are written without copies: 10 % fewer instructions on github.com and mui.com replays, 2–4 % on three other sites.
- Processes start faster: the binary no longer links CoreFoundation and Security, and one-shot commands skip checks their cage does not need. A sandboxed fetch of a 1 KB page takes 12.6 ms (macOS, Apple silicon).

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

[Unreleased]: https://github.com/hupe1980/pageon/compare/v0.15.0...HEAD
[0.15.0]: https://github.com/hupe1980/pageon/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/hupe1980/pageon/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/hupe1980/pageon/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/hupe1980/pageon/compare/v0.11.0...v0.12.0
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
