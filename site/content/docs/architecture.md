+++
title = "Architecture"
description = "Follow a page from HTML parsing through V8, layout and accessibility to the agent view. See how sandboxed requests and replay work."
weight = 51
[extra]
seo_title = "Architecture of an agent-first browser engine"
group = "Reference"
+++

pageon is a browser engine written in Rust, not a Chromium wrapper. It owns the parts that
decide what an agent sees and what a page can do, and reuses proven components for the rest.

## Owned and reused

| pageon owns | pageon reuses |
| --- | --- |
| The DOM (an arena with handles that never alias) | html5ever (HTML parsing) |
| The bindings, generated from the WebIDL standards | V8 (JavaScript) |
| The event loop, on a virtual clock | Stylo, Taffy, Parley (style, layout, text) |
| Networking semantics: Fetch, CORS, cookies, storage, the HTTP cache | wreq-proto and http2 (HTTP/1.1, HTTP/2), rustls and BoringSSL (TLS) |
| The box tree, its layout and paint, the accessibility tree and the agent views | vello_cpu (pixels) |
| The transport: vetted dialing, pooling by site, proxies, socket counters, preconnect | procage (the sandbox) |
| The process model, policy and vault | |

## The crates

| Crate | Role |
| --- | --- |
| `pageon` | Sessions and tabs, actions, the sandbox broker, policy and vault, the site crawler, the MCP, CDP and BiDi servers, the CLI |
| `pageon-js` | V8, bindings generated from pinned WebIDL, the HTML event loop and script model |
| `pageon-style` | Stylo on pageon's own document: computed styles kept beside the nodes, updated from the document's change log |
| `pageon-layout` | pageon's box tree laid out with Taffy and Parley on bundled fonts, visibility, cover, hit-testing, paint |
| `pageon-ax` | Roles (HTML-AAM, ARIA), names (AccName 1.2), states |
| `pageon-agent` | The `ax` view: refs, quoting, marks, budgets, diffs |
| `pageon-net` | Fetch, CORS, cookies (RFC 6265bis, PSL, CHIPS), storage, the session's HTTP cache and compiled scripts, preconnect hints, preloads sent side by side, HTTPS-Upgrades, the egress policy, the request log |
| `pageon-pdf` | PDFs read in the content process: content streams, fonts to Unicode, tagged reading order, columns, hidden text, bounded per page |
| `pageon-dom` | The document model, parsing and serialization |
| `pageon-env` | The single seam for network, clock and randomness: live, recorded, replayed; the persistent HTTP cache |
| `pageon-transport` | One transport for both profiles: TLS, HTTP/1.1 and HTTP/2, pools partitioned by grant and site, proxies, WebSockets, byte counters |

## Design principles

- **An honest platform.** A Web API is implemented with its specified semantics or left out, so
  feature detection works. No stubs that pretend.
- **One seam for nondeterminism.** Network, time and randomness come only through `Env`, and a
  lint enforces it. That is what makes byte-identical replay, reset and offline tests possible.
- **One thread runs the page.** Scripts, style and layout share one thread, with no async runtime
  in the page process: simple to sandbox, and safe to fork for lookahead. The only other thread
  stops scripts that run too long.
- **A JavaScript tier that fits one thread.** V8 compiles on the page's own thread, so pageon
  stops at Maglev, the mid-tier optimizer. TurboFan, the top tier, rarely wins its compile time
  back within a page's life. Long numeric loops run up to 15 % slower.
- **Layout that keeps up with scripts.** Pages that change themselves and measure in a loop
  lay out only what changed: unchanged subtrees, shaped text and layout results carry over
  between layouts. A stylesheet change restyles only the elements its rules can reach; a changed
  `@keyframes` restyles the page. The agent's views read that same layout, so a page is laid out
  once, and they share one capture of the page until it changes. Tests compare each step with a
  fresh layout.
- **Safety in code, not in prompts.** Policy, secrets and approvals live in the broker, outside
  the page process and outside the model.
- **Bindings from standards.** The DOM surface is generated from the specifications' WebIDL;
  hand-written members are listed and checked at compile time.
- **Start from a snapshot.** Every page's JavaScript context starts from a V8 snapshot built
  into the binary, with the interfaces already installed; per-page state (clock, seed, origin)
  is attached after.

## What pages can use

The [web platform](@/docs/platform.md) page lists what pages get and what is absent.
