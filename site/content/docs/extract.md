+++
title = "Structured data and extraction"
description = "Extract structured data from web pages as typed JSON with CSS selectors: metadata, JSON-LD, microdata and repeated records, with refs to act on, no model call."
weight = 27
[extra]
seo_title = "Extract structured data from web pages without an LLM"
group = "Working with pages"
nav = "Extract"
+++

Two reads return JSON instead of text. The `data` view gives the page's metadata. A schema of CSS selectors turns repeated items, like products, search results or table rows, into records. Neither calls a model, and both are page data, never instructions.

## The data view

```sh
pageon fetch https://shop.example/shoe --dump data
pageon view data                     # in a session
```

```json
{"url": "https://shop.example/shoe", "title": "Trail shoe", "lang": "en",
 "description": "Light trail shoe", "canonical": "https://shop.example/shoe",
 "meta": {"og:title": "Trail shoe", "og:image": ["/a.png", "/b.png"], "product:price:amount": "89"},
 "feeds": [{"href": "https://shop.example/feed.xml", "type": "application/rss+xml", "title": "New"}],
 "languages": {"de": "https://shop.example/de/schuh", "x-default": "https://shop.example/shoe"},
 "markdown": "https://shop.example/shoe.md", "llms_txt": "https://shop.example/llms.txt",
 "structured": [{"@type": "Product", "name": "Trail shoe", "offers": {"price": "89.00"}}]}
```

`meta` holds the `og:`, `twitter:`, `article:` and `product:` properties, plus `author` and `keywords`. A repeated property becomes a list. `invalid_jsonld` counts the JSON-LD blocks that do not parse, and strings stop at 2,000 characters. Past 4,000 tokens, languages and then whole objects of structured data are left out, counted in `omitted`: `{"languages": 40, "structured": 2}`.

`structured` holds what the page states about its content, whichever way it is written: JSON-LD blocks, those in a list or `@graph` as objects of their own, then microdata (`itemscope`, `itemprop`) in the same form. Microdata that JSON-LD states too is left out, as are items that only name a header, footer or menu.

`languages`, `markdown`, `llms_txt` and `api` (an API description) are addresses that the page or the `Link` header of its response names. pageon sends no request to look for them.

`prices_not_shown` lists prices from the structured data that the visible page does not hold, in any notation: `[999]` when the page shows `1.299,00 €`. Trust what the page shows, and ask before you buy. A price can also be missing because it appears only after a choice, such as a size.

## Extract with a schema

```sh
pageon extract '{"items": "article.product", "fields": {
  "name": "h2",
  "price": {"css": ".price", "type": "number"},
  "url": {"css": "a", "type": "url"},
  "add": {"css": "button", "type": "ref"}}}'
pageon click e41     # the "add" ref of the third record
```

```json
{"records": [{"name": "Trail shoe", "price": 89.0, "url": "https://shop.example/p/1", "add": "e17"}, …], "count": 29}
```

`items` selects each record and `fields` names its values. Leave out `items` for one record from the whole page. A field is a CSS selector, or an object:

| Key | Means |
| --- | --- |
| `css` | The element in the item (default: the item itself) |
| `attr` | Read this attribute instead of the text |
| `type` | `text` (default), `number`, `url` or `ref` |
| `all` | A list of every match instead of the first |
| `items`, `fields` | A nested schema, at most 4 levels |

- Selectors match inside the item, and `:scope` is the item itself: `:scope > a`.
- `text` is the visible text with whitespace collapsed.
- `number` is the first number in the text. When both `,` and `.` appear, the last one is the decimal point, so `1.001,50 €` gives 1001.5 and `$2,002.25` gives 2002.25. A lone separator before exactly three digits groups thousands (`1.000` is 1000), except after a lone `0` (`0.125`). Two numbers are never read as one: `4.5 1,234 reviews` gives 4.5.
- `url` resolves `href` (else `src`) against the page and keeps only http(s), `mailto:` and `tel:`.
- `ref` is the element's agent ref: extract, then act on what you found.

Only visible items count, and a password field's value is always `null`. A schema can hold up to 64 fields in 16 KiB. A reply stops at 1,000 records or 256 KiB and says which in `stopped`. A bad schema is refused with the path of the field at fault (`schema.fields.price.type: unknown type 'money' (text, number, url, ref)`) and exit code 2.

From a file: `pageon fetch URL --extract @schema.json`.

## MCP and Python

`browser_view` with `{"kind": "data"}` returns the data view, and with a `schema` it returns the records. The text is `@data` or `@records` and the JSON, between [page-data markers](@/docs/security.md#what-the-model-sees). `structuredContent` holds the same JSON.

```python
tab = browser.open("https://shop.example/")
tab.data()["structured"]
products = tab.extract({"fields": {"name": "h2", "add": {"css": "button", "type": "ref"}}}, items="article")
tab.click(products[2]["add"])
```

Python also reads records [into dataclasses and pydantic models](@/docs/python.md#records-from-a-page). In [TypeScript](@/docs/typescript.md#records-from-a-page) the types of the records follow from the schema.

## While crawling

[`pageon crawl --extract SCHEMA`](@/docs/crawl.md#extract-records) writes the records of every saved page to `data.jsonl`.
