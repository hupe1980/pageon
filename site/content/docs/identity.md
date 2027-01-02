+++
title = "Identity and robots.txt"
description = "pageon says it is an agent: honest user agent, Web Bot Auth signatures, robots.txt for crawls, refusals reported instead of CAPTCHAs solved."
weight = 32
[extra]
seo_title = "Agent identity, Web Bot Auth and robots.txt"
group = "Safety"
nav = "Identity"
+++

By default, pageon identifies itself as an agent, in its user agent and `navigator.webdriver`. The user agent also names the operating system, because sites choose what they offer by it: `pageon/<version> (X11; Linux x86_64; automated agent; +https://github.com/hupe1980/pageon)`. Sites can verify its requests when you sign them with Web Bot Auth. Crawls respect robots.txt by default; single pages do not check it unless asked to.

## Robots policy

robots.txt (RFC 9309) addresses crawlers. Like a browser, pageon does not check it when an agent opens a page a person asked for. A [crawl](@/docs/crawl.md) checks it, as `pageon-crawler`, unless the operator passes `--robots ignore`.

To honour it for single pages too, start a session with `--robots respect` or Python `Browser(robots="respect")`. The product token is then `pageon`. If robots.txt cannot be read (DNS, connection, TLS, timeout, HTTP 429 or 5xx), the page is not requested.

## Handling a refusal

When a site refuses access, the CLI exits with 6 and the kind is in `refusal.kind` (CLI JSON), the outcome line (MCP) or `outcome.refusal` (Python). A refused page may still contain readable text.

| Kind | Next step |
| --- | --- |
| `challenge` | The check did not end by itself. Pause. Ask the operator before [takeover](@/docs/mcp.md#handing-over-to-a-person) on a live tab. |
| `blocked` | Stop and report the refusal. |
| `rate_limited` | Respect `retry_after` seconds. If `retry_capped` is true, stop. The site requested more than the displayed hour. |
| `signature_required` | Ask the operator to verify the site and tag before selecting credentials. |

Many checks need nobody: the page looks at the browser for some seconds and then loads the site. pageon gives such a page up to 30 s of its own time, and reports a challenge only when that did not help or a widget waits for a person.

After handoff, observe the page and check the result before continuing. In a terminal a one-shot `fetch` hands its page over by itself; `--remember NAME` keeps the clearance for the next time.

## Challenge widgets

A CAPTCHA widget inside an ordinary page is not a refusal. pageon reports it in the view header (`challenge:turnstile`) and in every outcome (`challenge: turnstile widget in https://challenges.cloudflare.com`) as soon as the page loads, before the agent fills a form it could not submit. Detection reads only where the widget's script and frame come from (Turnstile, reCAPTCHA, hCaptcha, AWS WAF, Arkose, Friendly Captcha). Page text and class names never count.

- `(no person needed yet)`: an invisible or score-only widget. Carry on; it may still ask later.
- `(cleared)`: the widget holds its token. The token itself is replaced by `[challenge token]` in every view.
- `the policy refused its vendor: grant it with --read-origin https://…`: the task's origins keep the widget from loading. Add the named origin (or `--origin` for a vendor that also receives writes) if the operator agrees.

The agent's own clicks and keys never reach a widget: they fail with `challenge_widget`, which names takeover. A person clears it in [takeover](@/docs/mcp.md#handing-over-to-a-person). When they press Done, pageon checks the page again and reports `challenge cleared`, `challenge still present` (do not submit) or the refusal the site still serves. A page still refused with a challenge is loaded once more, because an interstitial that a person cleared may not reload by itself. Nothing else is sent.

A passed check is a cookie. It lasts for the session; with [`--remember NAME`](@/docs/cli.md#remember-a-site) also for the next ones, so a person is asked once.

To be admitted without a challenge, sign requests with Web Bot Auth (below) and register the key with the site's bot manager, for example as a Cloudflare signed agent. For automated tests of your own site, use the vendors' test keys in a separate environment: Turnstile [`1x00000000000000000000AA`](https://developers.cloudflare.com/turnstile/troubleshooting/testing/) clears by itself, and reCAPTCHA [`6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI`](https://developers.google.com/recaptcha/docs/faq) and hCaptcha [`10000000-ffff-ffff-ffff-000000000001`](https://docs.hcaptcha.com/#integration-testing-test-keys) show their checkbox to a person.

## Signed requests: Web Bot Auth

With an identity, every request carries an HTTP Message Signature (RFC 9421, Ed25519) that
sites and CDNs can verify against a key directory you host.

```sh
pageon identity new --agent https://bot.example         # writes pageon-identity.json (0600)
pageon identity directory > http-message-signatures-directory   # host it; headers on stderr
pageon identity check                                     # does it work? directory, key, signature
pageon mcp --identity pageon-identity.json                # or PAGEON_IDENTITY=…
```

Documents, scripts, styles, frames, `fetch` and redirects are all signed, in the sandbox too.
A page cannot add signature headers of its own to a signed request.
Signatures never end up in recordings.
Keep the key on machines you operate, never in a program you hand out: whoever has it can speak as your agent.

A [crawl](@/docs/crawl.md) signs with a separate key: `pageon identity new --crawler --agent https://crawler.example`. Each identity is made for one purpose. Crawls refuse a session key, and sessions refuse a crawler key. A site that verifies both can therefore treat a crawl differently from a person's agent. Crawls also use their own user agent, `pageon-crawler/<version>`, and the robots.txt token `pageon-crawler` (falling back to `pageon`, then `*`).

Signatures carry the tag `web-bot-auth`. An agent program that verifies another tag (Visa's
Trusted Agent Protocol uses `agent-browser-auth` and `agent-payer-auth`) gets it with
`--signature-tag TAG`, or a `"tag"` in the identity file.

A site that wants a signed agent and gets none answers with `Accept-Signature`; the outcome says
`refused: signature required (HTTP 403, tag "…")` and how to configure an identity. pageon
never signs where you did not configure it.

## Browser compatibility

Some sites only work with a mainstream browser. `--profile chrome` presents one, on pageon's own engine; it does not guarantee that a site accepts you. Release binaries and wheels include it.

The profile is one pinned Chrome version, 159.0.8154.113. It is coherent across the TLS
ClientHello, HTTP/2 settings, header order, client hints, `navigator.userAgent` and
`userAgentData`, and `navigator.webdriver` is `false`. Everything else scripts see is pageon's
own, the same in both profiles: nothing is invented to look like a particular machine. It names
the machine's own platform; `--platform windows|macos|linux` picks another. Use it for sessions a
person stands behind. Signing works with either profile.

Documents, subresources, `EventSource` streams and WebSockets present the same client. One
difference from Chrome remains: the WebSocket upgrade offers no `permessage-deflate`.

Build the optional profile with `cargo build --release -p pageon --features chrome` from the checkout. This requires cmake and clang.
