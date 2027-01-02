+++
title = "Actions and outcomes"
description = "Click, type, upload files and scroll with pageon. Learn how to check the result, handle dialogs and recover from failed browser actions."
weight = 21
[extra]
seo_title = "Browser actions for AI agents: outcomes and errors"
group = "Working with pages"
nav = "Actions"
+++

An action names an element by its ref and does what a person would: trusted pointer, keyboard
and input events, then the browser's default behaviour (following links, submitting forms,
toggling labels).

## The actions

| Action | Example |
| --- | --- |
| Click an element, or a viewport point; another button, a double or triple click, modifiers | `click e5` · `click 120,40` · `click e5 right` · `click e5 double` · `click e2 ctrl` |
| Type into a field, key by key; or at the end of the focused one | `type e3 hello world` · `type e4 secret://shop` · `type "hello"` |
| Set a slider, a colour, a date or a time, in the format of the field | `type e6 70` · `type e8 #ff0000` · `type e9 2027-03-05` · `type e10 14:30` |
| Set a slider or a divider that the page made itself | `type e6 350` |
| Write into a cell of a sheet: it is selected, typed into with the keys, and Enter keeps the text | `type e12 17` |
| Upload staged files into a file input, the chooser a button opens, or a drop zone | `upload e9 cv` · `upload e9 cv,photo` · `upload e9 download:1` |
| Press a key, a chord or a sequence on the focused element | `press Enter` · `press ctrl+a` · `press shift+Tab` · `press Down Down Enter` · `press Tab x3` |
| Hold a key (ms of virtual time, with key repeat) | `hold shift 2000` |
| Select options or a radio button by label, or text in any element | `select e7 Germany` · `select e5 quick brown` |
| Paste text into an element, or at the focused caret | `paste e9 Thanks for the review` · `paste "text"` |
| Hover, which also opens menus that a stylesheet opens (`:hover`) | `hover e2` · `hover 120,40` |
| Drag an element onto another, or onto a named region, group, list or heading | `drag e3 e7` · `drag e3 region "Done"` |
| Drag an element by a distance: pixels to the right and down | `drag e3 by 120,0` |
| Scroll the page, a container, what is at a point, or to an element | `scroll down` · `scroll down 300` · `scroll e5 down` · `scroll 640,380 down 300` · `scroll e12` |
| Let time pass | `wait 500` · `wait 3s` |
| Give the window [another size](#window-size) | `resize 390x844` |
| Navigate | `goto https://example.com` · `goto download:1` · `back` · `forward` |
| Call a page tool ([WebMCP](@/docs/webmcp.md)) | `tool searchFlights {"from": "TXL"}` |

`pageon fetch --act` and [lookahead](@/docs/lookahead.md) take these strings. Shell commands, MCP tools and the Python and TypeScript methods take the same as arguments (`pageon paste "text" --ref e9`), on refs; `click` and `hover` also take a point (`pageon click 120,40`).

Another click is `pageon click e5 right` in the shell and `how` elsewhere: `browser_click {"ref": "e5", "how": "right"}`, `tab.click("e5", how="double")`, `tab.click("e5", { how: "ctrl" })`. The view says which elements [take one](@/docs/views.md#quoting-and-marks).

`hold` and, in the shell and MCP, `resize` work only as strings, for example in `pageon do "hold shift 2000"`, and in the [vendor toolsets](@/docs/toolsets.md).

## Several steps in one call

When the next steps are clear, as in a form, send them together: one reply instead of one per field.

```sh
pageon do 'type e1 "Ada"' 'type e2 "ada@shop.example"' 'select e3 Germany' 'click e4' --expect 'url /thanks'
```

Over MCP it is `browser_act {"steps": [...]}`, in Python and TypeScript `tab.act([...])`. A call takes up to 16 steps. Each passes the policy, the guard and the approval as if it came alone, and is a step of its own in the recording. The run ends early when

- a step fails, which makes the reply an error,
- a request of a step is refused or held (a beacon does not count),
- a form is not sent because a field is invalid,
- another page loads, or the page closes its tab.

Steps with nothing to report share a line (`ok steps 1–3`). When a run ends early, the reply says why and what did not run:

```text
stopped after step 2 of 3: POST "shop.example/cart" held
not run: click e7
```

In JSON it is `run` (`steps`, `ran`, `stopped`, `not_run`), in Python `outcome.stopped` and `outcome.not_run`, in TypeScript `outcome.stopped` and `outcome.notRun`. An [approval](@/docs/security.md#approvals) goes on from the step that asked.

## Targets

A ref (`e4`) is never ambiguous. An element's exact name works in its place, which saves a view when you know it:

```console
$ pageon click "Add to cart"
$ pageon click 'button "Pay"'
$ pageon do 'type "Email" "ada@shop.example"' 'click "Continue"'
```

A word that a page drew on a canvas has no ref, only its name: `click "Revenue"` and `hover "Revenue"` go to where it is drawn. When it is there twice, the error gives both points.

Case and extra whitespace do not matter; every other difference does. When several elements have the name, or none, nothing is done and the error (`ambiguous_name`, `no_such_name`) lists the candidates with their refs. In action text, a name stands in quotes. The outcome and a recording hold the ref.

## Answer a page dialog

Pass `--dialog accept` for a confirmation or plain text for a prompt; text accepts confirmations too. It applies to one action, and the next uses the session default (dismiss). The result of an action whose question was dismissed says so, and how to agree. Answers can be recorded, so never put credentials in them. A recording with `--dialog` answers does not compile to a workflow.

## Recover from input errors

Keys do what they do in a browser: arrows, Home, End and the paging keys change a radio group, a range, a number field or a `<select>`, and Enter submits a form only if a browser would.

If an outcome says `no click on it`, the element moved or went away between press and release, for example because leaving a field changed the page. Observe, then click again.

pageon checks every key in a sequence before sending the first one. If `pageon press "Tab Enterr"` suggests `Enter`, retry with `pageon press "Tab Enter"`. Use `+` for the plus key and `ctrl++` for Control and plus together.

To replace a textbox value use `type e4 Alice`. 
`select e4 Germany` chooses an option by its label, in a `<select>` (there also by value) and in a dropdown or list the page made itself: pageon opens it, types to narrow it when the option is not shown, and clicks the option. Given any radio button of a group, `select e5 Express` clicks the one so named. An option that is not there is an error that lists those that are. A menu is no list of options: click it, then its item. On ordinary text, `select` highlights an existing substring.

## Scrolling

Every element in the view is reachable: an action on one below the fold first scrolls it into
view, centred, through any scroll containers, as a person would (`ok click e40 · scrolled to
0,2640 · …`). Scroll yourself to load more of a feed or a lazy section, or to look further
down in a screenshot:

- `scroll down` (or `up`, `left`, `right`) moves one page, 87.5% of what scrolls, as Page Down
  does; `scroll down 300` moves 300 CSS pixels;
- `scroll e5 down` scrolls the container `e5`; `scroll e12` brings `e12` into view;
- the page gets a trusted `wheel` event first, and a page that cancels it is not scrolled.

The outcome says where it went, `already at the end`, or `the page prevented scrolling`. Keys
scroll too (`press End`, `press PageDown`), and in-page links scroll to their target. The view's
header shows the position (`scroll:2640/5000`).

## Before acting: actionability

pageon checks the target against real layout first. An element that is hidden, disabled,
covered by another element, `inert` or outside an open modal dialog, without clicks (`pointer-events: none`)
or not editable is not acted on; the error says which and what to do instead. A hidden control
with a visible label can be used, such as a checkbox drawn by its label.

What covers the target may go by itself, such as a toast or a spinner. pageon waits up to 3 seconds of the
page's time for that, and the outcome says `waited 2250 ms until nothing covered it`. When a banner or
dialog stays, the error names its buttons:

```text
error: e31 is not actionable: covered by e40
answer what covers it first: e41 "Accept all", e42 "Only necessary"
```

An element counts as covered only when no part of it can be hit: pageon clicks the part that is
free, and scrolls an element out from under a sticky bar first. What is painted on top is judged
as browsers do, with clipping, rounded corners, stacking contexts and sticky positions.

## After acting: settling

The page runs on a [virtual clock](@/docs/time.md): after an action pageon runs it until it is
idle or a time window passes, then reports how it settled. A 5-second spinner settles in
milliseconds of wall time. A request still unanswered after 5 s does not hold the page up; it is
listed under `errors`. Pages with open realtime connections also get
[real time](@/docs/time.md#when-real-time-passes).

## Outcomes

```text
ok click e12 · navigated to "https://shop.example/confirm" · 2 request(s) · settled idle after 120 ms
```

An outcome reports what actually happened, not what was attempted:

- the navigation, if any, and refusals by the site (`refused: challenge by …`); single-page
  apps that change the URL in place (`history.pushState`, fragments) report
  `navigated to "…" (same page)`;
- frames that show another page now, e.g. after a form in them was sent:
  `frame "https://id.example/in" went to "https://id.example/check"`;
- dialogs the page opened (answered by the dialog policy), downloads, and
  [popups](@/docs/mcp.md#popups-and-sign-in-windows), which open as tabs;
- that the page left behind warned of unsaved changes: go `back` if they matter;
- what the action put on the clipboard, as page data (`copied (page data) "sk-…"`);
- messages that were gone again when the action returned, at most three, as page data
  (`shown briefly (page data) "Could not save"`). Read them: the action itself can still be `ok`;
- requests made, and up to three that failed or were refused, by method, address without the
  query, and reason: `2 request(s) (1 blocked or failed: POST "shop.example/cart" 500)`.
  Beacons (`navigator.sendBeacon`, used for statistics) that were not sent are only counted;
- new script errors;
- a form the page refused to submit, with each invalid field's ref, name and reason;
- the text fields that a form was sent without: `sent with empty "User"`;
- a tool's result, for tool calls (dropped with an error if reading it navigates the page);
- [challenge widgets](@/docs/identity.md#challenge-widgets) the page shows (`challenge: turnstile widget in …`);
- how settling ended.

When an action changed nothing yet and a timer it set (directly or through its own timers) is
still due, within 10 seconds of virtual time, the outcome is `unknown` instead of `ok`, with
the wait that lets the page finish (`status: "unknown"`, `due_ms` in JSON):

```text
unknown click e4 · nothing changed yet; the page set a timer due in 3000 ms
```

Wait once and inspect the result before repeating the action. Use `pageon wait 3000`
in the shell, `browser_wait {"ms": 3000}` over MCP or `tab.wait(3000)` in Python.

Timers the page set before the action (carousels, polling) never make an action unknown, and
an action that sent a request or changed the page is `ok`.

A slider, number or divider that the page made itself (`role="slider"`, `spinbutton` or `separator` with `aria-valuenow`) is set with arrow, Page and Home/End keys, at most 300. When a slider ends at another value than the one typed, the outcome names it:

```text
ok type e6 "347" · it is at 350, the nearest to 347 by keys
ok type e6 "900" · it is at 500, its most
```

When an action changed nothing at all, the outcome says so (`no_effect: true` in JSON,
`outcome.no_effect` in Python): no navigation, request, dialog, popup, download, DOM change,
change to the layout, console message or due timer, and focus did not leave the page. When only the focus moved, it says that. Try another control:

```text
ok click e7 · no effect: nothing on the page changed
ok click e7 · no effect but the focus: nothing else on the page changed
ok click e7 · no effect: it takes a right click
```

Forms validate as in Chrome: a required field left empty, an email without `@` or a number out
of range blocks the submission, and the outcome says which fields and why (at most five):

```text
ok click e9 · not submitted: e3 "Email" (Please fill out this field.), e5 "Password" (Please lengthen this text to 8 characters or more (you are currently using 5 characters).)
```

Messages a page sets itself (`setCustomValidity`, a component's `setValidity`) are marked
`(page data)` and quoted, like other page text. From then on the next observation marks those
fields `invalid` and shows error text the page reveals with CSS; a form the agent has not
touched shows no errors. Component libraries' form controls (form-associated custom elements)
take part like native ones.

`back` and `forward` move through the tab's history like a browser's buttons. An address that is
opened in a tab is a step of it. Within a
single-page app they stay in the page (the app gets `popstate`), elsewhere they load the page
with its saved state. After a link in a frame, `back` returns only the frame. Entries a page
added without a click or key from you are skipped, as in Chrome, so a page cannot trap the
agent with `history.pushState`.

## Expectations

An action can say what it should do. pageon checks each expectation after the action, against
what the engine knows, and answers with evidence. One that does not hold yet gets up to 5 s on
the [page's clock](@/docs/time.md), so there is no need to wait first. `wait` takes one too: `pageon wait 20000
--expect 'see "Paid"'` ends as soon as it holds. Use it for what the server decides: when the
page asks its server meanwhile, the wait gives it [real time](@/docs/time.md#when-real-time-passes).
A `wait` without an expectation is page time only.

```text
✓ request POST /orders 2xx: POST https://shop.example/orders → 201
✓ url /done: at https://shop.example/done
✗ see "Order confirmed": not on the page (it says "Payment declined")
```

| Expectation | Holds when |
| --- | --- |
| `url /orders` | The page is there: a path, or a URL; `*` matches anything; query and fragment ignored |
| `see "Order confirmed"` | The page shows the text, or showed it after the action (case and spacing ignored; hidden text does not count) |
| `see button "Pay"` | An element with that role and name is on the page, beyond the view's budget too |
| `no "Error"`, `no button "Pay"` | It is not on the page, and no such text appeared after the action, even briefly |
| `gone "Loading"`, `gone button "Pay"` | It is not on the page; waits until it goes |
| `request POST /orders 2xx` | The action sent it, and it answered so (status optional: `201`, `2xx`) |
| `download *.pdf` | The action downloaded a file whose name matches |

Requests and downloads come from the engine's own log of the action, which a page cannot
write: check a payment by its request, not by the words on the page. Over MCP, acting tools
take `expect: [...]`, the answers lead the reply, and a failed one makes it an error; the CLI
takes `--expect` (exit 8 when one fails), on session commands and `pageon fetch --act`; Python
takes `expect=[...]` and raises `ExpectationError`; TypeScript takes `{ expect: [...] }` and throws it. Expectations given while acting are kept in
the workflow a session saves, and every run checks them ([workflows](@/docs/workflows.md)).

If a strict path check such as `url /orders` fails at `/orders/42`, the result suggests `url /orders*`. Use the prefix only if every matching path is acceptable.

## Write receipts

A click can go through even when the form rejects the input. A server can also accept an order and lose the connection before replying. In a live sandboxed session, use the action’s `receipt` to decide what to do next.

```sh
pageon click e9 --expect 'request POST /orders 2xx' --json
pageon receipt RECEIPT_ID --json
```

Replace `RECEIPT_ID` with `receipt.id` from the first reply. Lookup reads the session’s history without sending another request. A failed action can also return a receipt.

| Field | How to interpret it |
| --- | --- |
| `interaction` | `skipped` for rejected input such as a stale ref. `partial` means a drag stopped after input began. `executed` means the browser ran the action. |
| `decision` | `held` needs authorization, `denied` was refused, `allowed` passed the policy. A held request expires with the call. |
| `dispatch` | `none` means no observed write went out. `responded` includes HTTP errors. `attempted` covers a queued frame and a write whose answer had not come when the action returned. `unknown` means the outcome is uncertain. |
| `verification` | `verified` applies only to your explicit expectations. A matching message or HTTP response alone cannot establish that an order was committed. |
| `advice` | `reselect` a target, `wait` for outstanding work, `inspect` the destination or `stop`. |

For `unknown` or `attempted`, check the order history or another trusted record before repeating the action. A page can show a confirmation even after losing a response.

A receipt counts HTTP writes and WebSocket sends during the action, including a background request that overlaps it, and nothing later. It holds no URLs, headers or bodies. A lookup returns up to 32 entries; if `truncated` is true, the history is incomplete. The latest 64 actions are kept.

Receipts cover live sandboxed action tools in CLI sessions, MCP, Python and TypeScript. Opening pages, one-shot fetches, workflows, replay and in-process sessions have no receipt. Reset clears the history.

## Errors

When an action cannot be done, the error has a kind and guidance the model can follow:

| Kind | Example guidance |
| --- | --- |
| `unknown_ref` | use a ref from the latest observation (observe first) |
| `stale_ref` | Observe again and select the intended control in the current document. |
| `ambiguous_ref` | Check the surrounding row or section before choosing a fresh ref. |
| `interrupted_drag` | Input may already have changed the page. Inspect the result before doing anything else. Never retry automatically. |
| `not_actionable` | wait until it is enabled (complete the required fields) or pick another element |
| `invalid_key` | correct the key or modifier and retry the full sequence |
| `no_such_text` | select existing text or use `type` on an editable control |
| `no_such_option` | use one of: "Small", "Medium", "Large" |
| `malformed_value` | the field takes one format: write it as 2027-03-05 |
| `navigation` | the page did not load: why, and what to try |
| `secret` | bind the secret to this page's origin |
| `password_requires_secret` | type the password as `secret://NAME`, with a configured secret |
| `no_page` | open a page first |
| `outside_window` | a point beyond the window: take a new screenshot, or scroll to it first |
| `no_history` | `back` or `forward` with no page there: open one by its address |
| `file` | stage the file for this site (`--file NAME@ORIGIN=PATH`) |
| `tool` | the page's tool failed: its message, quoted |
| `script` | an `eval` (the toolsets' `javascript_exec`) threw: its message, quoted |
| `challenge_widget` | ask the person to clear it: `pageon takeover "Clear the challenge"` |
| `refused` | a [plugin](@/docs/plugins.md) refused it, or failed: its reason, quoted. Nothing was done |
| `unsupported` | use another action |
| `bad_arguments` | MCP: an unknown or mistyped argument. Nothing ran; the message names the arguments the tool takes |
| `schema` | fix the [extraction schema](@/docs/extract.md#extract-with-a-schema); the message names the field |
| `engine` | the page's process failed: open the page again |

## Window size

A tab opens with a window of 1280×720 pixels, or the size in `--viewport 390x844` (`viewport` in Python and TypeScript). `resize 390x844` changes it on the open page: media queries apply, `resize` fires, and the reply shows what moved, such as a menu that folds away on a phone.

```sh
pageon open https://shop.example
pageon do "resize 390x844"
pageon screenshot phone.png
```

Scripts, views, clicks and screenshots all use this size. It stays over navigation, tabs that the page opens have it too, and no page can change it. A view of a tab with another size than 1280×720 says so in its header (`viewport:390x844`). A side is 1 to 16,384 pixels.

Only the size changes: the user agent, touch and the pixel ratio (1) stay those of a desktop. A site that picks its phone version by user agent still sends the desktop one.

## Editing

`type e3 text` selects what the field or editor holds and types over it, key by key, through
`beforeinput` and `input` as a keyboard does, so rich-text editors (ProseMirror, Lexical, Quill)
update their own documents. `type "text"` types at the caret. The keys edit as in Chrome: the
arrows (with Shift to select), Home and End, Backspace and Delete (with Ctrl, by word), Enter
for a new paragraph, Shift+Enter for a line break, `ctrl+a`, and the editor's own shortcuts.

`press ctrl+z` takes the last edit back, `press ctrl+shift+z` does it again. One `type` is one
step. What the vault typed is in no step.

The page gets time between the keys, and each key goes to the field that has the focus then, so a
code typed into the first of six boxes fills all of them. Typing stops at a password field, or
when no field has the focus, and the outcome says so: `2 of 6 characters typed: …`.

Each paragraph of an editor has a ref: `type e7 text` replaces that paragraph alone, and a click
on it puts the caret there.

`select e5 quick brown` selects that text inside `e5` (on a `<select>` it chooses options). Write
it as the view shows it; it may run over several paragraphs. When `e5` holds it more than once, the
first is taken and the outcome says so: `the first of 2 places`. Name a paragraph to choose. The view then has
`selected:"quick brown"`. `press ctrl+b`, `ctrl+i` and `ctrl+u` make it bold, italic and underlined, `type "…"` replaces it, `press ctrl+c` copies it.

The clipboard is the session's, shared by its tabs and never the host's. `paste e9 text` puts the
text on it and pastes; `press ctrl+v` pastes what is there. Pages receive pasted data in their
`paste` event. With `navigator.clipboard.readText`, after a click or key, they get only what a
page of their own origin copied. Password fields and secrets are never
copied.

### Code editors

Monaco, Ace, CodeMirror 5 and editors like them draw their lines themselves. Each line on the screen has a ref:

```text
textbox e5 "Editor"
line e6 "{" nr:1
line e7 "  \"retries\": 3," nr:2
```

Click a line to put the caret there, then use keys: `click e7`, `press End`, `press Shift+Home`, `type "  \"retries\": 5,"`. `type` without a target writes where the caret is. Many editors close brackets and quotes by themselves, so look at the line afterwards. Scroll the editor for more lines.

## Files

Files are uploaded by name, never by path: the operator stages each one for the sites it may go
to (`--file cv@https://jobs.example=./cv.pdf`; `files=` in Python), and the broker hands it out
only for the agent's own `upload` naming it. A click that opens a file chooser says so
(`file chooser for e9 (upload e9 NAME)`). Downloads come back as handles (`download:1`, with
the file's name, type and size) and can be uploaded again to the site they came from.
`goto download:1` or `goto download:prices.csv` reads one in a tab of its own. An address that
you open and that sends a [document](@/docs/documents.md) as a file is read at once. A web page
that came as a file runs no scripts. Files that
the page makes itself, as most "Export" buttons do, come back the same way, up to 20 files and
128 MiB for each action.

With `--downloads DIR` (`downloads` in Python and TypeScript) each file is also saved in that
folder, and the outcome names it:

```text
ok click e4 · download:1 "invoice.pdf" ("application/pdf", 48 kB) · 1 request(s)
saved download:1 as "/home/ada/invoices/invoice.pdf"
```

Without the option nothing is written until you ask for one file:
`pageon save download:1 [PATH]`, or `tab.save("download:1", path)`. A saved file never replaces
another: in a folder, a name that is taken gets a number. The site chose the name, so characters
that lead out of the folder or hide the file's true ending are taken out. Only you can read it.

## Drag and drop

`drag e3 e7` presses on e3, moves in a few steps and releases over e7, as a person does,
and the page can draw between the steps. When the target moves, because a list scrolls for
example, or lies out of sight in one, the pointer goes after it. Pages
that drag with pointer events (sortable lists, sliders) see trusted events, and draggable
elements (`draggable`, links, images) run HTML drag and drop, with the data readable in
`dragstart` and `drop` only. Elements that accept drops are listed as `droptarget eN "Done"`,
so columns and drop zones have refs. `drag e3 by 120,-40` goes 120 pixels to the right and 40
up, for dividers, handles, free boards and maps, and the outcome tells how far the element
itself moved: `it moved by 80,0`. The outcome says what happened: `dragged (dropped)`,
`dragged (not accepted: no drop)` when the target never accepted it, or `pointer drag`.
`upload e9 cv` on a drop zone drops the staged file there. Drags stay within one frame and are
not part of [workflows](@/docs/workflows.md).

If the target disappears, never stands still, or is covered by the press already, pageon stops the drag without a
release. HTML drag and drop also stops when something else covers the target later.
A live receipt reports `interaction: partial` and `advice: inspect`. Check the board before
continuing. A handler may have already moved the card.
