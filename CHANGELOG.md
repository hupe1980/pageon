# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), and the project adheres to
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- CDP: every session on a page gets the events of the domains it turned on, as in Chrome: Playwright's `newCDPSession` and Puppeteer's `createCDPSession` can listen to requests, frames and the console.
- `data:` addresses open as a page for whoever drives the tab: the command line, tools and automation clients. Pages still cannot send the tab to one. Views and replies leave out what the address holds.
- `--remember NAME`: cookies and storage kept under a name from one session to the next, for `fetch`, `open`, `mcp` and `cdp`, and as `remember` in Python and TypeScript. A person clears a check once, not once a session. `pageon forget` lists the names and deletes one.
- `fetch` hands a page with a check to a person and goes on with it: in a terminal, or with a plugin that takes handoffs. Rust: `Config::hand_over`.
- Words that a page writes on a canvas are in the view as `drawn-text`, row by row: the axes and labels of charts, the cells of sheets. `find` searches them, and `click "Revenue"` goes to the word. Words nobody can make out are `hidden-text`.
- Service workers, as in a person's browser: pages that install one work, and a site shows what it kept when the network is gone. They install behind the page and never hold a view. A kept page is marked `offline-copy`, and opening it again asks the site first. `caches` last as long as the session. `fetch` and crawls install none. Rust: `LoadOptions::service_workers`; CDP: `Network.setBypassServiceWorker`.
- Undo and redo in fields and editors: `press ctrl+z`, `press ctrl+shift+z`, and `execCommand`. One `type` is one step.
- Bold, italic and underline in editors without a script of their own: `press ctrl+b`, `ctrl+i`, `ctrl+u`, `execCommand` and `queryCommandState`.
- The view names the links, checkboxes and buttons in an editor below the paragraph that holds them.
- `pageon identity check` says whether the key directory of a signed identity is reachable, holds the key and verifies its signature.

- `Content-Security-Policy: sandbox` holds a page as `<iframe sandbox>` holds a frame.
- `XMLHttpRequest.upload` and its events, and `cache`, `integrity` and `keepalive` of `fetch` and `Request`.

### Changed

- Checks that end by themselves are waited for, up to 30 s of page time. Before, they were reported as a refusal.
- The user agent names the operating system: `pageon/0.18.0 (Macintosh; Intel Mac OS X 10_15_7; automated agent; +https://github.com/hupe1980/pageon)`. Without it, sites left out downloads and parts of their navigation. Recordings keep the system they were made on. Rust: `Profile::agent()` in place of `Profile::Agent`.

### Fixed

- A request still on its way when the next action starts is sent once. Before, one click could send a form or an order twice.
- CDP and BiDi: a page on a local address may load more while the client waits, as during its commands.
- Workers from an address follow the policy their script came with, not the page's.
- `postMessage` and `structuredClone` carry a port that lies inside the message.
- Handoffs: what a person sends with a click in the live view to the site they see, such as a sign-in form, is no longer held as a write of the agent.
- Editors: the first character typed after Enter replaces the placeholder `<br>` of the new paragraph, as in Chrome.
- A `<meta http-equiv=refresh>` without an address is read: a check that loads its own page again is followed.
- The scripts of a page with more than 16 frames, or with frames nested more than 3 deep, no longer end with the next change to its frames.
- A frame of another site that fills its memory stops itself, not the page around it. A script call to a page that reached its memory limit says so.
- CDP: a frame that could not load has an id of its own. Playwright stopped with an assertion on such pages.
- Markdown: a fixed header in a collapsed box is read, as in the accessibility view.
- `fetch --whole-page` scrolls back to the top before it reads, in steps: headers that leave on the way down are there again.

## [0.18.0] - 2027-01-02

### Highlights

- **Your own code.** Functions in Python, TypeScript or Rust take handoffs, approve writes, give secrets and change requests. A person can solve a CAPTCHA from a phone or in your app.
- **Names in place of refs.** `click "Add to cart"` works, and errors name the candidates.
- **More controls.** Sheets, sliders, dividers, code editors, rich text, dropdowns that a page made itself, and right and double clicks.
- **The view says more.** Tables are one line a row; what shows only under the pointer, what an icon is called and why a page is empty are in it.
- **Files.** `--downloads DIR` keeps what pages download, and the reply names each file.

### Breaking changes

- `browser_lookahead` is no longer in the default tools of `pageon mcp`: add it with `--tools core,lookahead`. Without it the page process cannot fork.
- Rust: `Config::guard` takes a function, as `Policy::guard` does (it was `host_guard`), and `Config::guard_command` a program. `McpOptions::tools` decides whether pages may fork.
- `goto download:N` (`browser_open` with `download:N`) opens the file in a new tab and goes there. The page it came from stays as it was. In Rust, `Tab::popup` gives the new tab.
- `select` compares with the label an option shows before its value, and refuses a label that several options have.
- The view names a file field `file` (was `button`) with the names of its files, a time field `time` and a date with a time `datetime` (both were `date`).
- MCP over HTTP answers a message that is no JSON-RPC request, notification or response with status 400, a batch too. It was 202.
- Rust: `mcp::serve` and `mcp::serve_with` own their input and output (`Send + 'static`): give `BufReader::new(std::io::stdin())`. `McpOptions::on_stdin` is gone.
- Structured replies (`pageon mcp --structured`, Python and TypeScript `outcome.data`) give a download's `size` in place of its `bytes`.
- A state directory that belongs to another user is refused.
- Rust: `Download` has a `path`.
- Python: `tab.markdown(…)` replaces `tab.view("markdown", …)`, and `tab.view(kind)` needs its kind.
- TypeScript refuses an option it does not know.
- Rust: `Outcome::instead` says what would have an effect, in place of `select_instead`.
- `pageon audit` scores only the page: `robots.txt`, `llms.txt` and Markdown are no longer asked for and no longer count. In Rust, `Report::new` takes the tokens of the view without scripts, and `SiteFacts` is gone.
- A view describes at most 40 page tools and names others; after the first view of a page it lists only new, changed and withdrawn ones.
- `find` lists elements that match only some of the words only when nothing matches them all.
- Rust: `takeover::Live::start` takes `LiveOptions`, `Live::wait` an answer from elsewhere, and `takeover::Ended` has `Refused` and is no longer `Copy`.
- The Playwright test export of workflows is gone: `pageon workflow export`, the `playwright` argument of `browser_workflow_save`, `playwright_test()`, `playwrightTest()` and `workflow::playwright`. Playwright over CDP and `replay --trace` stay.
- `Capture` has no `baselines` (Rust and Python).
- A table row is one line of the view: `row link e1 "#101" | "Ada" | "open" | button e2 "Edit"`, under `columns "Order" | "Customer" | "State"`.
- In a diff, an added line that follows the line above it has no `after:` (was `after:·`), and refs that went share a line.
- A wait and its steps are one line of the reply: `ok wait 4500 · 4 request(s)`. They were one line each.
- `browser_open`, `pageon open` in a session and `browser.open` load the address in the current tab as its next step: `back` returns to the page before, and refs go on counting instead of starting at `e1`. An address that is a download leaves the page where it is, and a document (CSV, PDF, text) is shown in a tab of its own.

### Added

- Copy buttons that use `navigator.clipboard.write()` with a `ClipboardItem` work, and the reply says what was copied. `read()` gives a page what its own origin copied. They ended in a script error.
- The names `TouchEvent`, `Touch`, `TouchList`, `MediaError`, `CSSAnimation` and `CSSTransition`, which scripts use without asking. There is still no touch input.
- `select` on a radio button clicks the button of its group that has the name: `select e5 Express`.
- A `confirm` or `prompt` that was dismissed because nobody answered says how the same action agrees.
- `browser_click`, `pageon click`, Python and TypeScript take other clicks: `right`, `double`, `triple`, `middle` and keys to hold (`how`). The view marks an element that listens for one `right-click` or `double-click`, a plain click without effect names it, and a canvas that takes clicks says `canvas`.
- An element that takes clicks and has no text is named by its `aria-label`: `clickable e4 "Seats" canvas`.
- Controls that a page shows only under the pointer (row actions, carousel arrows) are in the view, marked `on-hover`, and an action on one moves the pointer there first. They were left out. What no pointer shows stays hidden.
- A control with a menu that opens under the pointer names its entries: `link e4 "About" hover:{"Applications"|"Quotes"|+3}`.
- A rich text editor shows its paragraphs, each with a ref: `line e5 "the key" item`. `click`, `type` and `select` take one.
- The view shows what is selected in a field or an editor: `selected:"Monday"`. `select` finds a passage across paragraphs as the view writes it, and says when the text is in several places.
- A control that the page has turned off (`inert`) has no ref, and a name finds the one that works: `click button "Confirm"` was refused when a step that is off had such a button too.
- A page that can be read no longer waits 15 s for a `defer` or `async` script whose server is silent: after 5 s it goes on, and the view names the script.
- `find` shows a text of a table with its row, below the names of the columns, and finds a row whose cells and column names hold all the words: `capital R-36811`.
- Code editors that draw their own lines (Monaco, Ace, CodeMirror 5) can be written to: the view lists the field and each line, `line e7 "let a = 1;" nr:12`. Click a line, then `press End` and type.
- A field without a label is named by the text beside or above it (with a placeholder: beside it): `textbox e1 by:"First name"`. Actions (`type "First name" Ann`), `find` and workflows take it like a name.
- `wait 3s` and `wait 500ms`; `hold` takes such times too.
- `navigator.clipboard.readText` gives a page, after a click or key, what a page of its own origin copied in this session. Anything else is refused as before, and the outcome says so.
- A control without a name hints at a class that says what it does (`hint:modal-close`), and `class:` also shows `on`, `sel`, `cur` and `here` on the chosen one of several.
- The page behind a consent dialog is one line of the view, `@behind e1: 844 lines until it closes; markdown shows them now`, also when the site only says that the dialog is modal (`aria-modal`) and covers the page with it. The front page of a news site went from 53,000 to 2,700 characters.
- The header of a view and of Markdown names scripts of the site that did not load (`missing:"/app.js HTTP 404"+2`) and says why a page that shows nothing is empty (`empty:"TypeError: x is null"`).
- The last line of Markdown counts the words of an open dialog as `open dialog`.
- `button Refresh` needs no quotes where a ref is asked for.
- Controls of component libraries that had no ref have one: lists whose field is transparent (Ant Design selects and cascaders), dividers and column edges that can only be dragged (`separator e7`), meters that take clicks, and the arrow that opens a tree item.
- Radio buttons with the same name say which one they are (`radio e4 "star" 4 of 5`), and a control without a name hints at the colour it is filled with.
- A drag and typing give the page time between their parts. Boards and lists that draw while an item is dragged (dnd-kit) get each move, and a code typed into the first of several boxes fills them all. Typing stops at a password field and says how many characters were typed.
- A download is opened by its file name too (`goto download:prices.csv`), and the reply to the click that downloaded it says how to read it. A name that no download has is the error `no_download`.
- `open URL` is a step, the same as `goto URL`.
- A refused password is answered with the logins that a plugin named for this site, too.
- A wait for something on a page that has no timer left says so, and that the address can be opened again.
- A list of up to 12 options is named whole in the view, and a longer one when it is observed alone, up to 300. A click on a `<select>` says to choose with `select`.
- `type` writes into a cell of a sheet (`role="gridcell"`): it selects the cell and types with the keys, or in the editor that opens, and presses Enter.
- An outcome names the text fields that a form was sent without: `sent with empty "User"` (`outcome.sent_empty`).
- A refused password, or a handle that is none, is answered with the handles that work on this site.
- `type REF NUMBER` sets sliders, numbers and dividers that a page made itself, by keys. The outcome says when a slider ended at another value.
- Controls name their limits: `range:0..500 step:10`. A divider that takes the focus has a ref.
- A feed that grows and a list that turns its page are told by their new entries, not by the whole view.
- Cells of a sheet (`role="grid"`), also empty ones, are lines with a ref, and so are elements that the Tab key reaches (but not paragraphs and headings) or that can be dragged.
- A `clickable` line is named by the pictures in it too (`clickable e4 "Red shoe 29 €"`), and no longer by text that nobody sees.
- `--downloads DIR` (Python and TypeScript `downloads`) saves what pages download, and the outcome names each file. `pageon save download:1 [PATH]` and `tab.save("download:1", path)` write a single one. No file is ever replaced.
- Python and TypeScript: `outcome.downloads`.
- Actions take an element's exact name in place of a ref: `click "Add to cart"`, `click button "Pay"`. A name that no element or more than one has is an error with the candidates.
- `find` also searches the page's tools.
- `drag e3 by 120,0` drags by a distance in pixels, and the outcome tells how far the element moved (`outcome.drag.moved`). In MCP, Python and TypeScript `to` is `by 120,0`.
- `drag` also drops on a region, group, list or heading by its name: `drag e7 region "Done"`.
- `select` chooses in dropdowns and lists that a page made itself.
- `pageon observe REF`, `browser_observe {"ref"}` and `observe(ref=…)` read one part of the page.
- `find` finds plain text, with its heading and the next ref.
- JSON, XML, YAML and other text are read as pages, CSV and TSV as tables.
- [Your own code](https://hupe1980.github.io/pageon/docs/handlers/) in a session: functions for requests, responses, pages, actions, secrets, approvals and handoffs in Python (`Browser(on={…})`), TypeScript (`new Browser({ on: { … } })`) and Rust (`Config::extension`, `Config::on_handoff`).
- Plugins handle `approve` and `handoff` too, and an `action` handler may answer `{ ask: true }`.
- Rust: plugins and extensions take part in tabs of this process (`Session`) and with a network of your own (`Config::run_on`), as they do in the sandbox.
- The live view of a handoff works on phones, can be reached through a proxy of yours (`--live-port`, `--live-url`) and shown in your app (`--live-embed`). A person can say that they cannot help.
- An action waits up to 3 seconds of the page's time for what covers its target to go by itself, such as a toast. The outcome says how long.
- `--secret NAME@ORIGIN,ORIGIN` binds a secret to several origins. A name given twice is an error; it was the last one that counted.

### Changed

- The parts of a long page cost a few milliseconds each: the text is made once for all of them (18 parts of a table of 3,000 rows: 40 ms, was 760 ms). Views count their tokens faster.
- Pages whose scripts ask for styles load faster: 16 recorded heavy pages need 13 % less CPU time, reddit.com 40 %. A computed `overflow`, `gap` or `border` needs no layout.
- `view layouts` has no column `styles`. In Rust, `LayoutOptions::styles_only`, `Layout::has_boxes` and `LayoutCause::styles` are gone.
- `browser_reset`, approvals and replays work with several tabs. Each step of a recording says in which tab it ran, and a reset gives tabs their handles back.
- Rust: `replay::Driver` has `begin` and `close`.
- A frame whose site forbids framing (`frame-ancestors`, `X-Frame-Options`) is not loaded, and the view says which address to open.
- Requests follow `Referrer-Policy` from headers, `<meta>`, elements, `fetch()` and redirects. `document.referrer` has its value.
- Scripts and styles of a wrong type are refused as in browsers (`X-Content-Type-Options: nosniff`).
- `Sec-Fetch-User` is sent only for navigations that an action caused.
- A crawl that has used up its session's requests or bytes ends and says which.
- `browser_crawl` and `Browser.crawl` count towards `--max-requests` and `--max-payload-bytes` of their session, with their requests for robots.txt and sitemaps. They were not limited at all. In Rust, `crawl::run` takes no environment, and `Pages` sends the crawl's own requests.
- A beacon that is not sent (`navigator.sendBeacon`) no longer stops the steps of a call, asks a person or marks the page as incomplete. The outcome counts it.
- A click that only moves the focus says `no effect but the focus`.
- Hints about dates give the format and an example. Hints about options say that a running session keeps its own.
- `pageon do --help` lists the steps, and `pageon goto` is `pageon open`.
- Text in the colour of what lies behind it (white on white) and text smaller than 4 px is `hidden-text` in the view, and Markdown, plain text and extracted data leave it out. Text over a picture, a gradient or a half-transparent colour counts as seen.
- `--mask` no longer paints over white text on a picture.

### Fixed

- Text that a page cuts is cut: a box with `-webkit-line-clamp` ends after its lines, scripts that ask whether to show "Show more" see it, and a screenshot ends cut text in "…", also for `text-overflow: ellipsis`. The view keeps the whole text.
- An observation that names a `detail` shows the page. It said "no change" when the page was as before.
- The error of `select` on a control without text to select names `type` or `click`.
- In an editor the focus stays with the editor, as in Chrome: a click gave it to the paragraph, and buttons such as Bold, which ask who has the focus, did nothing.
- `type` and `paste` into a part of an editor change that part. They replaced, or went to the end of, the whole text.
- Up and Down in an editor go to the next line over the gap between paragraphs, and keep their column. They stopped at the gap.
- A link in an editor is text: a click on it does not leave the page.
- A step that only selects text or moves the caret no longer says "no effect".
- A replay names a failed request as the live run did: `timed out after 5s` was `could not reach the server: timed out after 5s`.
- The text and Markdown of a long table took time with the square of its rows: 10 s and more for 3,000.
- A page goes on while nobody uses it: a look at a tab gives the page the time that passed since the last command, at most 60 s, so counters count, jobs finish and messages arrive. Actions still act on the page that was shown. Recordings have a step `meanwhile MS` for it. In Rust, `Env::uptime_ms` is the clock.
- `<meta http-equiv="refresh">` is followed when its time is over, not only if that is while the page loads.
- Two fields with the same id: the labels belong to the first, as in browsers. Both had the words of both.
- A drag follows its target: when a list scrolls by itself or the target is out of sight in it, the thing is dropped on the target. It ended with an error.
- A box to tick in a tree entry, link or button of the same name has a line with its state.
- A reply after an interrupted drag says that the recording ends there. It said the recording was full.
- A required file field is valid once a file is chosen.
- A download that a page made itself (`blob:`) opens with `download:N`, also after the page took its address back.
- A field that suggests what fits the typed text (`aria-autocomplete="list"`) no longer lists the suggestions of an earlier text while its list is closed.
- A slider that gets its role from `ElementInternals` takes `type REF NUMBER`.
- `Range.getClientRects` and `getBoundingClientRect` of a text end before the field or picture that follows it. They included it.
- A secret that a page writes into a long name or its title is hidden before the view cuts the text. Its first part could be seen.
- `type "Name" text` types the text into the field called Name. It typed all of it, quotes too, into the element with the focus.
- An element whose `title` repeats its text is `clickable e3 "Canada"`, not `title:"Canada"`, and `click "Canada"` finds it.
- Signs are typed with the key codes of a US keyboard. `.`, `(` and `'` had those of Delete and the arrow keys, and editors such as Monaco and Tiptap lost them.
- An HTML list that moves the dragged element under the pointer (SortableJS) no longer interrupts the drag, and a drag that is interrupted ends for the page too (`dragend`).
- `getComputedStyle` of an element inside a hidden one gives its values, as in Chrome. Every value was an empty string, so scripts that open menus could go wrong.
- A script that read a style (`overflow`, `clientTop`) after a change moved every scrolled element back to its start.
- A name behind a dialog is answered with what covers it and how to close it, and a name with the wrong role says so (`no button on the page is named "Search"`). Both said that nothing has the name.
- Security: the page process of a crawl started with `browser_crawl` was allowed to fork.
- Security: a web page that a site sends as a file (`Content-Disposition: attachment`) ran as a page of that site when the agent opened it with `download:N`. It runs no scripts now and has no origin.
- A page that polls its server gets real time while an expectation is waited for. Its clock ran ahead before: 20 requests went out in one burst, and the wait gave up after some milliseconds.
- A saved workflow has a wait as one step, with at least 30 s for what it waits for. It had a step for each part, and 5 s.
- Cookies without a name cannot pass as `__Host-` or `__Secure-` ones, and a script cannot shadow an `HttpOnly` cookie because another site has a readable one of its name.
- Answers with several content codings are decoded.
- Every IPv6 address outside the public ranges is refused as private.
- A crawl pattern with many `*` is matched in linear time.
- A cancelled MCP call begins no further step, page or question, and the next reply says what had run. Over HTTP, a client that hangs up cancels its call and closes the live view.
- `ping` is answered while a call runs.
- A pause in the viewer holds the calls of vendor toolsets.
- The preview that a chat makes of a link no longer takes the live view from the person.
- Connections that send nothing no longer delay other clients of `pageon mcp --http`.
- Screenshots and traces can be read by their owner only, and no file with session data is left half written.
- Two sessions that use one passkey store keep each other's passkeys.
- A recording no longer holds a secret that a site sent back in base64 or URL encoding, or inside a file.

## [0.17.0] - 2026-12-31

### Highlights

- **Plugins.** Extend pageon with a folder of your own JavaScript: requests, pages, actions, secrets and tools for the agent.
- **Approvals show what is sent.** The person asked sees the fields and files of a write, and `--allow-writes` skips the question for your own test server.
- **Cleaner Markdown.** The main content and nothing else, with a last line that names what was left out.
- **Sessions go on.** A page that hangs or crashes no longer ends the session, and there is no request limit unless you set one.
- **Pictures an agent can click.** A point of any screenshot, crop or scaled picture is a point to click.

### Breaking changes

- A session has no limit on requests and payload unless `--max-requests` or `--max-payload-bytes` sets one, and `limit` in `usage` is `null` then. One step may send 10,000 requests and load 256 MiB; past that its requests fail and the session goes on.
- A line of a diff without a ref says what it was and after which line it stands: `~ text "Sent" was:"Open" after:"Order 2"`. `after:·` is the line above.
- MCP replies hold text and pictures only. Claude Code gave its model the fields in their place, without the marks around page text. `pageon mcp --structured` adds the fields for programs; the Python and TypeScript packages have them as before.
- `no X` in `--expect` fails when X appeared after the action, even briefly, and no longer waits for it to go: write `gone X` for that.
- `--json` gives a download's `size` in place of its `bytes`.
- Rust: `Engine::click` returns whether the click reached the element, and `Engine::select` returns a `Result`.
- Rust: `Allowance::limit` is an `Option<usize>`, and `Recorder::window_loaded` takes where the window's loading was cut.

### Added

- [Plugins](https://hupe1980.github.io/pageon/docs/plugins/): a folder of your own takes part in requests, responses, pages, actions and secrets, or gives the agent tools (`--plugin DIR`, Python and TypeScript `plugins`, Rust `Config::plugin`). `pageon plugin new` begins one, `pageon plugin check` names what is wrong. A password vault and an ad blocker come as examples.
- `--secret NAME:totp` takes an `otpauth://totp/` address, with codes of 6 to 8 digits, other periods and SHA-256 or SHA-512.
- The agent is told once per site which secrets it can type there.
- An approver sees what a write sends: the fields of forms and JSON, uploaded files by name and size, in the MCP client's dialog, the viewer and the terminal. Vault secrets show as handles. Rust: `Effect::sends`, `Effect::question`.
- `--allow-writes ORIGIN` (Python `allow_writes`, TypeScript `allowWrites`, Rust `Config::allow_writes`): the agent's writes to your own test server are sent without asking anyone.
- The first held write of a session says how the person who runs pageon can allow writes.
- When a page's process ends (no answer in time, out of memory, a crash), the next `open` starts a new one in the same session and says what is gone. A crawl goes on with its next page. Rust: `Sandbox::restart`.
- Controls inside a tree item, menu item, tab, link, button or summary have their own lines, one level deeper. The name of a tree or menu item no longer holds its whole submenu.
- Text that a stylesheet generates (`::before`, `::after`) is in the view where a person sees it.
- Areas of image maps are links and can be clicked.
- Arrow keys, Home, End and the paging keys change radio groups, ranges, number fields and `<select>`s.
- `gone "TEXT"` and `gone ROLE "NAME"` in `--expect` wait until something is no longer on the page.
- The text of a reply names the receipt of an unconfirmed write, the permissions in `browser_tabs` and the addresses `browser_crawl` found with `map`, and says once when the recording of a session is full.
- `missed` in an outcome: the element moved or went away while the button was down, so it got no click.
- `busy` in an outcome: the page was still working after 30 s, and goes on in the next step.

### Changed

- A guard program that failed denies that request only and is started again for the next one; after three failures in a row it denies everything.
- Every picture whose points are not click points says how they become them. `browser_screenshot` takes a `region` and a `scale`; a `ref` or a `region` comes sharp, with a small overview of the viewport, and no picture is so large that a model's vendor would make it smaller. Python and TypeScript have `shot.point(x, y)`.
- Rust: `Tab::crop` takes `&ScreenshotOptions`, so masks and marks hold for one element too.
- Tokens of pictures follow the rule of current OpenAI models (patches of 32 px): 1,104 for the usual viewport, about half as many as before for small pictures.
- Markdown holds the main content and nothing else: related articles, comments below an article, share and newsletter boxes, filters and tables of contents are left out. The last line names each with its size, and `--whole-page` reads them. On the 511 test pages of an independent benchmark, scored once at the end, F1 rises from 0.82 to 0.87.
- A page works for at most 30 s in one step, between two tasks. A page that needs longer no longer ends the session, `fetch --timeout` holds for scripts too, and a replay stops at the same task.
- The time a person takes to approve a write does not count for the step, up to ten minutes.
- Scripts may use 512 MiB of memory (256 MiB before): heavy pages such as ant.design's tables were stopped with `memory-limit`.

### Fixed

- A GraphQL query that also names a stored document by hash counted as a read, although the server may run the stored one. It is a read only when the hash is that of the query.
- `see "Saved"` failed when the message was gone before the check, and messages shown while an expectation was waited for were lost.
- `--budget` of the views also made screenshots smaller, unsaid. In the vendors' computer-use tools, whose points are those of the full viewport, clicks then landed elsewhere.
- Without scripts (`--no-js`, the first try of a crawl) pages were blank whose text waits for a script: `<noscript>` is read, content streamed by React stands in its place, and a page that waits to be faded in is read and marked `faded:N`.
- A `<main>` with next to nothing in it was taken for the content.
- What stands after a script that measures the page (`offsetHeight`, `frames[0]`) was missing from the view when no later script changed the page.
- Content that a script fades in with `Element.animate` and `fill: 'forwards'` is in the view.
- A form or link that a script sends into a frame while the page is read arrives there.
- `String(link)` and `new URL(link)` give the address, and `document.name` the named form, image or frame.
- A `MutationObserver` costs the same for each change: removing thousands of nodes in one task took time with the square of their number.
- As in Chrome: `getComputedStyle(e).transform` is a matrix, an element that becomes hidden loses the focus, `innerText` makes `<br>`, a closed `EventSource` has `readyState` 2, `reportError` fires at once, `_charset_` is filled in.
- Backticks in inline code stay in Markdown.
- A link around an image of unknown size was missing from the view. Such an image takes 16 × 16 px now.
- `change` did not fire when a field changed with `press` was left. It fires before `blur`, and before Enter submits.
- Enter sent forms that a browser does not send: without a submit button and with more than one text field. A submit button outside the form that names it by `form` is found.
- `select` took disabled options and did not find an option by its `label`.
- Text no one sees was listed: the content of `<canvas>`, `<video>` and `<audio>`, and bare text in a closed `<details>`.
- `<br>`, images and icons joined the words around them in a name: `securethan local`.
- `focus` fired on an element although a `blur` listener had moved the focus on.
- A document that had made 10,000 requests could send no more, also in later steps.
- In pictures, a line through or under a block goes on in the blocks inside: `<del><p>old price</p></del>` looked valid. Inline elements beside a block no longer show the backgrounds of the boxes around them.

## [0.16.0] - 2026-12-30

### Highlights

- **Frames work.** An agent can sign in or pay in a frame, `back` returns it to its page, and nodes move between a page and its frames.
- **Several steps in one call.** `browser_act`, `pageon do` and `tab.act([…])` fill a whole form and stop at the first surprise.
- **Shorter views.** An open menu or dialog costs its own lines, and a diff is against the view that makes it shortest.
- **Whole pages.** `--whole-page` reads what a page hides off screen, and long pages come in parts that say how to read on.
- **`npm install pageon` brings the browser.** `npx -y pageon mcp` starts the MCP server.
- **Pages keep their rules.** `Content-Security-Policy` and `integrity` apply as in Chrome.
- **Faster.** Recorded on the same machine: stripe.com 0.7 s instead of 1.8 s, reddit.com 2.4 s of processor time instead of 12.4 s.

### Breaking changes

- `jsonld` of `view data` is `structured`: JSON-LD, then microdata. `omitted` counts it by that name.
- Markdown over the budget ends where the next part begins, in place of the start and the end around a gap. `view text` respects the budget.
- An unknown argument of an MCP tool is an `isError` reply that names the arguments the tool takes.
- `back` without an earlier page is the error `no_history`, and a click beyond the window is `outside_window`.
- `crawl` has no options for sign-ins, identity and dialogs, and `audit`, `cdp`, `replay` and `workflow run` have no `--budget`. They had no effect there.
- `replay` refuses `--viewport` and `--dialogs`: the recording sets both. `pageon open --approve=client` is refused: a named session has no client to ask.
- Rust: a document has its window, so `layout`, `capture`, `ax`, `markdown`, `boxes` and `view` take no viewport.
- Rust: `Env::recorded_steps` gives the steps, `Exchange::ms` is an `Option<u64>`, `Dom::adopted` gives `Arc<str>`, `StreamKind::WebSocket` has no fields, `PasskeyCall::Create` has no `client_data_hash`, and `Page::defined` and `LayoutOptions::defined` must be sorted.
- Rust: `Session::set_storage_state` and `Sandbox::set_storage_state` say what they could not read.

### Security

- The sandbox is procage 0.17.1. On Linux, a hijacked page process can no longer end your other processes, and in tier T1 it cannot change the permissions of your files.
- The `Content-Security-Policy` of a page applies as in Chrome, from the header and from `<meta>`. Before, a script injected into a page of a site that forbids it ran.
- A script that is not what its `integrity` attribute says does not run.
- A typed secret no longer leaves its site as a WebSocket subprotocol or in a close reason, and what a guard, an approver, a refusal or the history shows holds `secret://name` in its place.
- A `POST` whose address names an operation or a method (`?query=`, `?_method=DELETE`) is a write. Before, it could leave without a decision.
- After a person signed in during a takeover, writes of the session's pages are held.
- A proxy variable that cannot be read fails the request. Before, the request went direct.
- `HttpOnly` cookies of a WebSocket or EventSource handshake stay in the broker, and recordings hold them redacted.
- A frame below another site has its own storage for each site around it, and a worker of a sandboxed frame an opaque origin.
- `fetch` with `mode: 'no-cors'` sends only headers that a form could send.
- `browser_crawl` refuses host names that would write outside `--crawl-dir`.
- PDF: nested forms and large character maps no longer keep the reader busy, and text that is transparent or clipped away is not given as visible.

### Added

- `browser_act`, `pageon do STEP…` and `tab.act([...])`: up to 16 steps in one call. The run ends at a failed step, a refused request, an invalid form or a new page, and says what did not run.
- A window for each tab: `--viewport 390x844`, `viewport` in Python and TypeScript, and the step `resize 390x844`. A view names it when it is not 1280×720.
- Long Markdown and text in parts: `@more 62 % of the text is left: --from 15204`.
- An expectation that does not hold yet gets up to 5 s of page time, and `wait` ends as soon as it holds.
- `type` fills date, time, month, week and date-and-time fields. Text of another format is the error `malformed_value` with an example.
- The view says `expanded` for a button that opens a popover or dialog, `inert` for what a page made inert, `drawn-text` for words that a PDF viewer lays over its canvas, and `@writes …` for a site whose writes are held.
- `view data` reads microdata too.
- An outcome says where frames went, which requests failed or were refused, and when the page left behind warned of unsaved changes.
- Files that a page makes itself (`blob:`, `data:`) are downloads, and pages and PDFs that it makes open.
- `--save-state` holds databases (IndexedDB) in Playwright's format, is kept up to date after each action, and works with `pageon mcp --http`.
- Python and TypeScript: `browser.tools()` gives a model the browser in any SDK, and `stderr="ignore"` keeps the browser's messages out of yours.
- CDP and BiDi: navigation of frames, frames that come and go, `Page.setBypassCSP`, `xpath` locators, and window sizes that change the page.
- BrowserGym: `dblclick`, `mouse_click`, `mouse_dblclick`, `mouse_move`, `keyboard_insert_text`, and `click` with a button and modifiers. A page opens in the window its task asks for.
- Navigation: the Navigation API, `beforeunload`, `pagehide`, `pageshow`, `autofocus`, and `<meta http-equiv="refresh">` that is due while the page settles.
- Scripts: XPath 1.0, `document.write` after the load, synchronous `XMLHttpRequest`, `importScripts`, customized built-in elements, attribute nodes, `CompressionStream`, `caches`, `BroadcastChannel`, `navigator.locks`, `cookieStore`, `new Audio()`, and `waitForToolsUntil` of WebMCP.
- Interface: `command` and `commandfor` buttons, `requestClose` and `closedby` of dialogs, and pointer capture, so sliders and carousels can be dragged.
- Web Crypto: RSA, AES-CBC, AES-CTR, PBKDF2, HKDF, ECDH, X25519 and key wrapping.
- CSSOM: `cssRules`, `insertRule` and `deleteRule` at any depth.
- Images finish loading for scripts, without a request: `load` fires and `naturalWidth` answers.
- Rust: `Outcome::frames`, `Facts::pass`, `Action::Await`, `Action::Resize`, `LoadOptions::{viewport, bypass_csp}`, `Document::set_window`, `MarkdownOptions::from`, `Dump::TextPart`, `Surface::TypeScript`, `PageErrorKind::Policy`, `Session::storage_state_since`, `StateFile`, `McpOptions::state_file`, `Exchange::poll`, `Recorder::refused` and `verify::OpenPage` with its `Facts`.

### Changed

- A menu or dialog that hides the page behind it turns the page into one line, `@behind e9: 88 lines …`, and its refs stay. Before, opening a Radix select sent 428 lines.
- A diff is against the one of the last four views that makes it shortest (`@diff v3→v5`). What something covers is one line (`@covered-by:e9: e3 e4 e5`), and so is what only the budget left out (`@left-out`).
- `--whole-page` scrolls through the page and then reads it in a window 16,384 px high. A virtual list of 300 rows gave 24 before.
- `find` ranks and quotes a control by its row, list item or article: `button e9 "Delete" (2 of 3, in "Bob bob@x.test")`.
- The root of a React app and its portals are no longer listed as `clickable` or `droptarget`.
- The view names the region again after a nested one, so no line reads as part of the wrong region.
- Frames load, and messages between origins arrive, while the clock of the page stands still. Before, a page with a time limit for its frame showed its fallback.
- A change on a page with rules like `html:has(dialog[open]) .page` restyles what they name, not the whole document.
- Components share the text and the rules of their stylesheets.
- IndexedDB is pageon's own. A write costs what it changes: 20 times less with 5,000 records.
- What a page drops is given back. One that replaces 1,000 elements 400 times takes 73 MB instead of 648.
- A page that repeats a refused request at each failure hears of each later on its clock. Before, it did so a thousand times in a step.
- Advice names the options of the interface in use, and `--local` before `--private-network`.
- An approval through the MCP client also covers `browser_type` with `submit`.
- `pageon-bench webstone` compares engines by pairs of the same task.

### Fixed

- Menus that open on `pointerdown` stay open after a click (Radix, React Aria), and menu items with a link inside open on hover.
- A press that moves a little inside a button clicks it, and the release goes to what is under the pointer then.
- The focus stays out of hidden, disabled and inert elements. Tab follows positive `tabindex`, shadow trees and slots, and stops once in a group of radio buttons.
- `click` and `contextmenu` are `PointerEvent`s with the fields of Chrome. A click that a script dispatches acts like `click()`.
- Enter and the space bar work on every kind of button, checkbox and file input.
- `IntersectionObserver` and `ResizeObserver` hear of a window of another size, and run in the order of the standard, once a frame.
- What is around a slot is no longer `:hover` or `:active` when the slot has left.
- A changed `part` attribute, and two labels that name each other, no longer end the page.
- `getComputedStyle` answers properties that pageon does not lay out with their initial value, so Floating UI works. `CSS.supports` still says that they are not supported.
- Styles that a script sets are parsed as in Chrome, and attributes that it writes take effect.
- `getClientRects()` is empty for what is not displayed, so jQuery's `:visible` is right.
- Generated text inside nested inline elements is read, and generated text that is hidden is no part of a name.
- Clicks land on links in transformed, scaled or scrolled boxes, and boxes with a `z-index` are hit in the right order.
- Form controls have the default size, font and label of Chromium, and lists follow `start`, `reversed`, `value` and `type`.
- An `<input>` with an unknown `type` is a text field.
- Markdown keeps what a list holds outside an `<li>`, and a line through text is told once.
- `history`: `back` after a jump returns to the place before it, a reload keeps `history.state`, and a page's own `history.back()` happens as soon as its script is done.
- A link with `download` to a file of its site saves the file. Before, the tab left the page.
- Scripts in the markup get `load` and `error`, and scripts, modules and stylesheets load from `data:` and `blob:` URLs.
- Frames: `contentWindow` stays the same object, `frames[0]` is there at once, relative addresses work in `srcdoc`, and timers end with their frame.
- Storage: `sessionStorage` belongs to a tab, frames and tabs of a site share one IndexedDB, and `localStorage` keeps any string.
- `performance.now()` counts from the start of the navigation. Before, dingtalk.com called itself without end.
- `WebSocket.close()` closes with a handshake.
- Requests: an answer no longer gets lost while two frames wait, a redirect without the body it announces is followed, and a cookie that is not ASCII is sent.
- Replays and resets work with screenshots, `Authorization` headers and requests that overtake each other. Refused requests are refused again, and a reset that fails changes nothing.
- CDP: `exposeBinding` functions are there before the first script of a page.
- `browser_view` with `kind: data` keeps to `--budget`, and `fetch --no-sandbox` ends the requests of an action after `--timeout`.
- `select` with several options on a dropdown that takes one is an error.
- Python: `expect="…"` and `act("…")` take one string. TypeScript: a call that waits for its turn ends with its `signal`.
- A workflow can be saved after a second `open`, and a parameter whose value holds `{{name}}` is put in as it is.
- A takeover ends when its client goes away, and the CLI ends quietly when its reader has gone (`| head -1`).
- Pages with thousands of siblings, options or radio buttons no longer take time that grows with the square of their number.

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

[Unreleased]: https://github.com/hupe1980/pageon/compare/v0.18.0...HEAD
[0.18.0]: https://github.com/hupe1980/pageon/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/hupe1980/pageon/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/hupe1980/pageon/compare/v0.15.0...v0.16.0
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
