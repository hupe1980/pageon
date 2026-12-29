+++
title = "Screenshots and set-of-marks"
description = "Take viewport, full-page and element screenshots with pageon, label controls with refs (set-of-marks) for vision models, and mask third-party frames."
weight = 22
[extra]
seo_title = "Screenshots and set-of-marks for vision models"
group = "Working with pages"
nav = "Screenshots"
+++

`pageon fetch URL --screenshot page.png` captures the viewport; `--full-page`, `--ref REF` and `--marks` capture the whole page, one element, or controls labelled with their refs. If the page changes, capture it again before acting.

```sh
pageon fetch https://shop.example --screenshot page.png               # the viewport, where it is scrolled to
pageon fetch https://shop.example --screenshot all.png --full-page    # below the fold too
pageon fetch https://shop.example --screenshot phone.png --viewport 390x844
pageon fetch https://shop.example --screenshot som.png --marks        # set-of-marks
pageon fetch https://shop.example --screenshot pay.png --ref e9      # one element
pageon fetch https://shop.example --screenshot safe.png --mask        # untrusted content masked
```

| Interface | Call |
| --- | --- |
| Shell session | `pageon screenshot page.png --marks` |
| MCP | `browser_screenshot {"marks": true}` |
| Python | `tab.screenshot(marks=True)` |
| TypeScript | `tab.screenshot({ marks: true })` |
| CDP, BiDi | The standard screenshot commands |

## Set-of-marks

`--marks` outlines every visible control and labels it with its ref from the `ax` view; the
legend goes to stdout (`button e7 "Log out"`). A vision model can answer `click e7`, and the
action resolves to the same element.

Labels sit beside controls when space permits. On crowded pages labels can overlap: check the legend, or crop a control.

## Crops with provenance

`--ref e9` paints one element and says where its pixels come from: this page, or a
third-party frame and its origin.

## Masks

`--mask` paints over third-party frames and text a person could not read (too small, or too
little contrast): common carriers of injected instructions aimed at vision models. The notes say
what was masked.

## What is painted

Boxes, text, images (PNG, JPEG, GIF, WebP, JPEG XL, SVG), canvases, inline `<svg>` and frames. SVGs are
sharp at any `--scale`.

- **Inline SVG colours.** `currentColor` and a `fill` or `stroke` set on the `<svg>` by the
  page's CSS apply, and `<use>` reaches symbols anywhere in the document (icon sprite sheets).
  CSS rules aimed at the shapes inside an `<svg>` are not applied.
- **Inline SVG size**, as in Chromium: its CSS, else its `width`/`height` attributes, with the
  `viewBox` giving the ratio. One with only a `viewBox` fills the width of its line; one with
  neither is 300×150. As a flex item, a `viewBox`-only `<svg>` starts from 300 px wide where
  Chromium fills the row.
- **Not painted:** video, `<object>`, `<embed>` and characters the [bundled fonts](@/docs/platform.md#which-fonts-does-pageon-use)
  lack (some CJK and emoji). The notes say so.

A viewer that draws on a canvas and lays transparent words over it, as PDF.js does, is read as
[`drawn-text`](@/docs/views.md#quoting-and-marks). It holds only the pages the viewer has drawn;
for the whole document, [open the file itself](@/docs/documents.md).

## How secret fields appear

A field filled with a `secret://` handle paints as dots, like a password field, whatever its
type.
