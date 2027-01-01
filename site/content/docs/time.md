+++
title = "Time and determinism"
description = "How pageon runs pages on a virtual clock so actions settle in milliseconds, when real time still passes, and why every session can be replayed exactly."
weight = 24
[extra]
group = "Working with pages"
seo_title = "Virtual time and deterministic browser sessions"
+++

pageon runs every page on a virtual clock and takes the network, time and randomness through one
seam, so the same session gives the same answer twice.

## The virtual clock

`Date`, `performance.now()`, timers and animation frames read the page's own clock, which starts
with the navigation. When nothing is due now, the clock jumps to the next timer instead of waiting,
so a 5-second spinner or a debounced search settles in milliseconds of wall time, and always in the
same order.

Within one task the clock stands still, except for a script that waits for it: after 10,000 reads
in a task, each further read moves it by 1/128 ms, and so does each message a page posts to
itself. Reads are counted, not real time, so a replay sees the same times.

The clock also stands still while a frame loads and while a message to a document of another
origin is on its way. A page that gives its payment frame 100 ms to answer gets the answer.

Pages see UTC, caged and in-process, on every machine: replays agree, and pages learn nothing
about where you are. (A program embedding the Rust library keeps its process's time zone.)

After every action pageon runs the page until it is idle (timers, requests and microtasks done)
or a time window passes, then reports how it settled (`settled idle after 120 ms`). `wait 500`
lets 500 ms of page time pass, in every frame. A script task that runs for 10 s of real time is stopped;
the error names its source and line.

## Pages that stay open

pageon frees the elements and objects a page dropped once neither its scripts nor the engine can
reach them. When it looks depends on how many the page made, not on real time, and no script can
tell. The script memory of a page is limited to 512 MiB; a script that needs more is stopped with
the error `memory-limit`.

## One seam for the outside world

Network responses, the clock's starting point and random numbers come only through one
interface, `Env`, and a lint enforces it in the engine. Live, it talks to the world; recording,
it keeps everything it served; replaying, it serves only the recording. That is what makes
[replay, reset](@/docs/replay.md) and [lookahead](@/docs/lookahead.md) exact, and tests offline.

## A page that never rests

After 30 s of real work in one step no further task of the page starts. The step answers with the
page as it is, and says that the page is still busy; what is left runs in the next step, such as
`wait 1000`. A recording keeps after which task that was, so a replay on a faster or slower
machine stops at the same one.

## While nobody uses a page

A page does not stand still while an agent thinks. When a tab is looked at (view, Markdown, find,
screenshot) 250 ms or more after its last command, the page first gets the time that passed: its
timers run, its refresh is followed and messages that came are delivered. A counter counts on, and
a job is done when the agent looks again. An action gets no such time: it acts on the page that
was shown.

A look gives a page at most 60 s of its clock, and at most one second of work; a page that has
nothing to do costs nothing. A recording keeps the time as a step (`meanwhile 4200`), so a replay
shows the same.

## When real time passes

Four things depend on the world rather than the page:

- **Network answers.** Requests go out side by side, each write exactly once, and answers arrive in
  their own order. While the page only waits for the network, its clock moves in real time. After
  5 s the page is read without a request that is still open: it is listed under `errors` and
  arrives later if it comes. A frame whose server sends nothing for 5 s fails, and so does a
  `defer` or `async` script when the page already shows a heading, a link, a button or a field. Any
  other request without progress for 15 s fails. The page's own navigation may wait for the whole
  `--timeout`.
  A replay delivers each answer as late as it was recorded.
- **Realtime connections.** With a `WebSocket` or `EventSource` open, an action that sent a frame
  waits up to one real second for the first reply, and `wait` lets real time pass until a message
  arrives. Messages are delivered at the virtual time they arrived, so a replay delivers them at
  the same points.
- **A page that asks its server.** While an [expectation](@/docs/actions.md#expectations) is
  waited for, and the page has sent a request and has a timer set, page time runs no faster than
  real time: a page that checks an order every second does so once a second. A replay does not
  wait.
- **Protocol clients that poll.** A Puppeteer or Playwright client that polls sees page time pass
  as the wall clock does; one that awaits a promise lets the page's time run ahead.

A person in a [takeover](@/docs/mcp.md#handing-over-to-a-person) works in real time too; their
input is theirs and is not replayed.
