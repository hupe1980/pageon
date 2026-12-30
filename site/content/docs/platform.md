+++
title = "Web platform"
description = "What pages can use on pageon: scripts and modules, the DOM and CSS, forms, web components, frames, networking, streams, Web Crypto, files and drag and drop."
weight = 53
[extra]
group = "Reference"
seo_title = "Web platform support: what pages can use"
+++

This page lists which web APIs work in pageon and which are missing. Supported APIs follow the
standards. A missing API is absent rather than stubbed, so feature detection works. To see what a
page tried to use, run `pageon fetch URL --dump errors`.

## Supported

| Area | What pages get |
| --- | --- |
| Scripts | Classic and module scripts (an inserted inline script runs at once), `defer`/`async`, import maps, dynamic `import()`, top-level `await`, JSON modules, script loaders and bundler chunks (Vite, esbuild, webpack) |
| DOM | The DOM standard's tree, events (capture, bubble, handlers in the order they were set; `new EventTarget()` and classes that extend it), `error` and `unhandledrejection` at the window (errors of other origins' scripts muted, as in browsers), selectors (with `:has()`, `:nth-child(… of …)` and `:scope`), `innerHTML`, attributes as nodes, live collections, `Range.createContextualFragment`, `MutationObserver`, `IntersectionObserver` (`rootMargin`, `scrollMargin`, thresholds, element roots; scrolling and clipping boxes between target and root count) and `ResizeObserver` (both once per frame of the virtual clock, when browsers render), `TreeWalker`, `NodeIterator`, XPath 1.0 (`document.evaluate`), `DOMParser` (HTML and XML), `createHTMLDocument` and `createDocument` (inert: nothing in them runs or loads), `innerText` as rendered, `window.event` |
| CSS and layout | The cascade (Stylo), block, flex, grid and [table layout](@/docs/benchmarks.md#how-accurate-is-the-layout) with top and bottom captions (Taffy), horizontal block fieldsets with a legend in the top border, text (Parley, with dictionary line breaking for Chinese, Japanese, Thai, Lao, Khmer and Burmese) and bundled fonts, computed style, also of `::before` and `::after` (kept up to date from the document's changes, no layout for values that are not sizes), pseudo-classes that follow the pointer, the focus, the URL and the controls (`:hover`, `:focus-within`, `:target`, `:checked`, `:indeterminate`, `:invalid`, `:user-invalid`, `:in-range`, `:placeholder-shown`, `:read-write`, `:open`, `:modal`, `:defined`, `:state()`, `:popover-open`, `:lang()`), geometry (`getBoundingClientRect`), `matchMedia`, `CSS.supports`, `CSS.escape`, scrolling of the page and of containers (the root's overflow, and the body's when the root's is `visible`, belongs to the viewport; absolutely positioned boxes with no positioned ancestor extend the page) |
| Input and focus | A click is `pointerdown`, `mousedown`, the focus, `pointerup`, `mouseup` and `click`, and what the page does in between counts, as in Chrome: cancel, cover, remove, pointer capture. Hidden, disabled and `inert` elements take no focus, and Tab follows `tabindex`, shadow trees, slots and radio groups. The pointer is a mouse; there is no touch and no pen |
| Editing | `Selection` and live `Range`s, `contenteditable` with the browser's edits through `beforeinput`/`input` (typing, Enter, Backspace and Delete by character or word, paste, cut), caret keys, text-field selection (`selectionStart`, `setSelectionRange`, `setRangeText`), `caretPositionFromPoint` and range rectangles from layout, `execCommand` for the editing commands (`insertText`, `delete`, `insertParagraph`, …; formatting commands return `false`). Editors such as ProseMirror, Lexical and Quill work |
| Forms | Every control as form state, `autofocus` as the page opens (not for frames of other sites), named access (`form.email`, `form.elements.plan.value` for radio groups, `form[0]`), `action`/`method`/`enctype`, `valueAsNumber`, `stepUp`/`stepDown`, values sanitized by input type, constraint validation with Chrome's messages, `:invalid`/`:user-invalid`, form-associated custom elements, `FormData`, multipart submission |
| SVG | The shapes of an inline SVG are elements with their geometry: `getBoundingClientRect`, `getBBox`, `getCTM`, `getScreenCTM`, `getTotalLength`, `getPointAtLength`, `isPointInFill`, `createSVGPoint`, `getComputedTextLength`, `viewBox.baseVal`, `transform.baseVal`, and hit testing by shape. D3 charts with zoom, tooltips and transitions work |
| Popovers and dialogs | `<dialog>` with a modal top layer, `requestClose`, `closedby`, `beforetoggle` and `toggle`. Buttons with `command` and `commandfor`, and the `command` event. The Popover API (`popover`, `showPopover`/`hidePopover`/`togglePopover`, `beforetoggle` and `toggle`), `popovertarget` buttons, Escape and outside clicks close open popovers, `:popover-open`. Views show only what is open, and whether a button's popover or dialog is `expanded` |
| Canvas | 2D drawing on `<canvas>` and `OffscreenCanvas`, in pages and workers: transforms, clips, `Path2D`, gradients, patterns, line styles, shadows, compositing, hit tests, and canvases and `ImageBitmap`s as images; text with the bundled fonts, so metrics are the same everywhere; `createImageBitmap` from canvases, `ImageData` and blobs; `ImageData` (sRGB, 8 bits a channel, at most 16384 pixels a side and 64 MiB); PNG from `toDataURL` and `toBlob`. The canvases of a page hold at most 256 MiB together; past that they draw nothing and `isContextLost()` is `true` |
| Stylesheets | `document.styleSheets`, `style.sheet` and `link.sheet`, `cssRules`, `insertRule`/`deleteRule`: rules a script inserts (styled-components, emotion, Stitches) reach layout, also in `@media`, `@supports`, `@container`, `@layer` and `@keyframes` rules at any depth. `element.style`, `cssRules[n].style` and `selectorText` take what Chrome parses and refuse the rest. Sheets named by `@import` load with the sheet that names them, also in sheets a script adds. `@container` size queries follow the layout, also when a script resizes the container; container units (`cqw`, `cqi`) are not supported. Inserted `<link>` stylesheets, `preload` and `modulepreload` load and fire `load` or `error`. A `<link>`'s rules are not readable |
| Web components | Shadow DOM (open, closed, declarative; `getHTML`, `setHTMLUnsafe`), slots, `part`, custom elements, also customized built-in ones (`extends`, `is`), `ElementInternals`, adopted stylesheets |
| Frames and messaging | Same- and cross-origin iframes, also those scripts create (an `about:blank` window at once, the same object after the `src` has loaded; a sandbox without `allow-same-origin` gives an opaque, cross-origin window). Links, forms, `location`, `target` and a new `src` or `srcdoc` send a frame to another page. `data:` and `blob:` documents load. The page's clock stands still while a frame loads, and its `load` comes after its frames. A page loads at most 16 frames, 3 levels deep. `postMessage`, `contentWindow`/`contentDocument` across same-origin frames (nodes move between their documents and keep listeners and values), `window.open` and `opener` between tabs (messages, `closed`, `close()`, `location`; no access to the other document, and none at all when `Cross-Origin-Opener-Policy` or `noopener` asks for it), `<iframe sandbox>` (`allow-same-origin`, `-scripts`, `-forms`, `-popups`, `-modals`), `MessageChannel` within a document (ports are not transferable) |
| Networking | `fetch`, `XMLHttpRequest` (also synchronous: at most 500 answers a task), scripts, modules and stylesheets from `data:` and `blob:` URLs, `AbortController`, CORS, cookies (`SameSite`, CHIPS), `document.cookie` |
| Storage | `localStorage` (5 MiB) and IndexedDB (50 MiB) per origin, shared by the frames, workers and tabs of a session and [kept between sessions](@/docs/cli.md#saved-state) if you want; `sessionStorage` per tab, copied to a window the page opens. `storage` events reach the other documents of the site, in every tab. A frame below another site has its own storage, channels and locks for each site around it, as in Chrome. `caches` in memory: it ends with the document and holds at most 64 MiB. `navigator.storage` tells what is used |
| Between tabs | `BroadcastChannel` reaches frames, workers and the other tabs of the site; a tab that is not in use acts on it when the agent goes on. `navigator.locks` work within a tab. `cookieStore` with its `change` event |
| Streams | `ReadableStream`, `WritableStream`, `TransformStream`, `TextDecoderStream`, `TextEncoderStream`, `CompressionStream` and `DecompressionStream` (a document may unpack 512 MiB), `Response.body` (a body arrives whole, in one chunk), `arrayBuffer()`, `bytes()` |
| Web Authentication | `navigator.credentials.create()`/`get()` for passkeys (ES256, `none` attestation) with keys held by the broker, `PublicKeyCredential` and its JSON helpers; see [passkeys](@/docs/secrets.md#passkeys) |
| Web Crypto | `crypto.subtle` on secure pages: SHA digests; HMAC, ECDSA P-256, Ed25519, RSA-PSS and RSASSA-PKCS1-v1_5 signatures; AES-GCM, AES-CBC, AES-CTR and RSA-OAEP encryption; `deriveBits` and `deriveKey` with PBKDF2, HKDF, ECDH P-256 and X25519; `wrapKey` and `unwrapKey`. Keys, salts and padding come from the session's randomness and ECDSA signs deterministically, so replays match. One call runs at most 10 million PBKDF2 rounds or generates an RSA key of 4096 bits. P-384, P-521 and AES-KW reject with `NotSupportedError` |
| Workers | Dedicated workers, classic and module, on the page's virtual clock: `postMessage` with `ArrayBuffer` transfer, `importScripts`, timers, `fetch`, IndexedDB and the rest of the worker global; `blob:` worker scripts from `URL.createObjectURL`; at most 16 per page |
| Realtime | `WebSocket` and `EventSource`, held by the broker, under the same policy as requests |
| Leaving a page | `beforeunload`, `pagehide`, then `visibilitychange` with `hidden`, in the order of Chrome, also for frames and when a tab closes. What the page saves then is kept; it cannot stay, open a window or ask. No `unload`, which Chrome no longer fires, and no back/forward cache |
| Files | `Blob`, `File`, `FileList`, `FileReader`, file inputs and drop zones (with staged files only), downloads, also of `blob:` and `data:` addresses and links with `download` |
| Drag and drop | Trusted pointer drags, pointer capture (`setPointerCapture`), HTML drag and drop, `DataTransfer`, `DragEvent` |
| Clipboard | One clipboard per session, never the host's: copy, cut and paste events with `clipboardData`, `navigator.clipboard.writeText` after a click or key; `readText` is refused, so pages read only what the agent pastes |
| History | `history.pushState`, `popstate`, fragments (`popstate`, then `hashchange`), `back`/`forward` with saved state. A tab has one history for its page and all frames in it, so `back` undoes the last move, wherever it was. The Navigation API (`window.navigation`): entries, the `navigate` event with `intercept()`, `navigate()`, `reload()`, `traverseTo()`. A page is told of the agent's `goto`, `back` and `forward`, but cannot cancel them. |
| Animation and scheduling | CSS animations and transitions show where they end, and `animationstart`, `animationend`, `transitionrun`, `transitionstart` and `transitionend` fire when they would in a browser. Web Animations (`Element.animate`, `getAnimations`, `Animation`, `document.timeline`) and `scheduler.postTask`/`yield` with `TaskController`, on the virtual clock: a 300 ms exit animation finishes without waiting. `startTime` can be assigned, as animation libraries do to start a batch at one instant. Animated styles are not interpolated between keyframes; `commitStyles` writes the end state |
| Permissions | `navigator.permissions.query` and `Notification.permission`: nothing is ever granted (`prompt`, or `denied` after a request), except `clipboard-write` for the focused page as in browsers |
| Navigator and screen | `userActivation`, `sendBeacon` (a POST under the session's network policy), `hardwareConcurrency` (8), `pdfViewerEnabled` with the PDF viewer plugin list the HTML standard prescribes, `screen.orientation`, `screenX`/`screenY`. Pages see UTC |
| Other | Timers and `requestAnimationFrame` on the virtual clock, which `Date`, `Intl` and `Temporal.Now` tell, `crypto.getRandomValues`/`randomUUID`, `TextEncoder`/`TextDecoder`, `URL`, user timing (`performance.mark`/`measure`, `PerformanceObserver`), navigation timing on the virtual clock (no `resource` or `paint` entries), `screen`, `document.visibilityState`, `InputEvent`, `reportError`, `structuredClone` (also of `Blob`, `File` and `DOMException`), `document.write` while the page parses, and `open`, `write` and `close` later (at most 16 MiB and 64 documents a page), `select.add`/`remove` and writing `options`, `DOMRect`, `DOMMatrix`, `DOMPoint`, `DOMQuad`, `document.fonts` (the bundled fonts, always loaded), WebMCP (`window.toolManager`, `document.modelContext.getTools`, `Tool.execute`, the legacy `registerTool` and form tools), `SubmitEvent` with `submitter` |

## Which fonts does pageon use?

Layout and canvas use bundled fonts, so installing a font on the host has no effect.
Liberation covers common web families; IBM Plex Sans Arabic, M PLUS 1p and Noto Emoji cover
Arabic, Japanese and emoji in part. Shared Han characters use Japanese forms, and some emoji
variants share a monochrome glyph. Line breaks and button sizes can differ from Chromium.

## How do missing images render?

An inline `<img>` with nonempty `alt` and no source shows a square marker and its alternative text. An empty `src` can still use a `srcset` candidate. Images with a source keep their image box while loading or if decoding fails.

## Not supported

- **Workers and messaging:** shared, service and nested workers, transferring anything but `ArrayBuffer`s and `ImageBitmap`s, `transferControlToOffscreen`.
- **Storage:** the private file system (`navigator.storage.getDirectory`), storage buckets, `requestStorageAccess`.
- **Frames:** `loading=lazy` (they load at once).
- **Content security policy:** `style-src`, `font-src`, `media-src`, `frame-ancestors`, `sandbox`, trusted types, the own policy of a worker script, and sending reports. The rest [applies](@/docs/security.md#page-policy).
- **Editing and clipboard:** IME composition, undo (`historyUndo`), formatting commands, `designMode`, `ClipboardItem`.
- **Documents:** XSLT.
- **Fonts:** pages use the [bundled fonts](#which-fonts-does-pageon-use). `document.fonts` reports them as loaded, and a `FontFace` with a URL too. A `FontFace` made from bytes does not load.
- **Images:** only a [screenshot](@/docs/screenshots.md) loads them. Scripts are told that each image has loaded, without a request, so no `error` fires for a missing one. `naturalWidth` is exact for `data:` pictures; else it is the size in the attributes, the size of the box or 300×150.
- **Media playback:** `<video>` and `<audio>` answer as a browser without the codec: `canPlayType()` is `""` and `play()` rejects. `textTracks` and `addTextTrack()` hold the tracks and cues a player adds, but no cue becomes active and a `<track>` file is never loaded.
- **CSS:** `content-visibility` is ignored, so controls inside a subtree marked `hidden` can still appear in views and receive action refs; anchor positioning (`anchor()`, `position-area`), so `@supports (anchor-name: --a)` is false and sites use their fallback; vertical writing modes.
- **SVG:** no animations (SMIL); lists such as `transform.baseVal` are read-only copies. `<use>` that points into another file (`sprite.svg#icon`): the icon is not painted. Sprites in the page itself work.
- **Graphics and audio:** `<img>` and `<video>` drawn on a canvas (they draw nothing), `filter` on a canvas, WebGL, Web Audio.
- **Credentials and notifications:** `PasswordCredential`, `FederatedCredential`, showing notifications.
- **Network:** WebRTC, WebTransport, HTTP/3.
- **Automation:** WebDriver classic and request interception (use origin sets or a recorded session instead).

## Honest identity

By default `navigator.webdriver` is `true` and the user agent names pageon. Crawls honour
robots.txt. See
[identity](@/docs/identity.md).
