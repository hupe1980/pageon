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

`Date`, `performance.now()`, timers and animation frames read the page's own clock. When nothing
is due now, the clock jumps to the next timer instead of waiting, so a 5-second spinner or a
debounced search settles in milliseconds of wall time, and always in the same order.

Pages see UTC, caged and in-process, on every machine: replays agree, and pages learn nothing
about where you are. (A program embedding the Rust library keeps its process's time zone.)

After every action pageon runs the page until it is idle (timers, requests and microtasks done)
or a time window passes, then reports how it settled (`settled idle after 120 ms`). `wait 500`
lets 500 ms of page time pass.

## One seam for the outside world

Network responses, the clock's starting point and random numbers come only through one
interface, `Env`, and a lint enforces it in the engine. Live, it talks to the world; recording,
it keeps everything it served; replaying, it serves only the recording. That is what makes
[replay, reset](@/docs/replay.md) and [lookahead](@/docs/lookahead.md) exact, and tests offline.

## When real time passes

Three things depend on the world rather than the page:

- **Network answers.** Requests, reads and writes alike, go out side by side (a write is sent
  exactly once; a document's frames are requested together), and each answer is delivered as it arrives,
  in the order answers came, not the order requests were made. While the page has nothing to do
  but wait for answers, pageon waits for real and the page's clock moves on as long, so a slow
  response holds up only what needs it: timers, other scripts and other responses go on. The
  settle window bounds the page's timers, not its network. A request still on its way after 5 s
  no longer holds the page up; it is listed under `errors` and arrives later if it comes. A frame's document
  is waited for while it loads, so one whose server sends nothing for 5 s fails with a timeout. A
  recording keeps how long each answer took on the page's clock, and a replay delivers it as
  late, so replays agree.
- **Realtime connections.** With a `WebSocket` or `EventSource` open, an action that sent a frame
  waits up to one real second for the first reply, and `wait` lets real time pass until a message
  arrives. Messages are delivered at the virtual time they arrived, so a replay delivers them at
  the same points.
- **Protocol clients that poll.** A Puppeteer or Playwright client that polls sees page time pass
  as the wall clock does; one that awaits a promise lets the page's time run ahead.

A person in a [takeover](@/docs/mcp.md#handing-over-to-a-person) works in real time too; their
input is theirs and is not replayed.
