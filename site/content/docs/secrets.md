+++
title = "Secrets"
description = "Sign an AI agent in without putting passwords in prompts: origin-bound secret handles, TOTP one-time codes and broker-held passkeys in pageon."
weight = 31
[extra]
seo_title = "Password handles, TOTP and passkeys for agents"
group = "Safety"
+++

To sign an agent in without showing it the password, set the password in pageon's environment and give the agent only a handle, `secret://NAME`. Bind the handle to the exact origin that should receive it.

```sh
# Set PAGEON_SECRET_SHOP through your secret manager before starting pageon.
pageon mcp --origin https://shop.example --secret shop@https://shop.example --approve
```

```text
type e4 secret://shop
```

Typing or pasting a literal password returns `password_requires_secret` and leaves the field unchanged. The error names the handles that work on this site, so an agent that has the password from elsewhere finds the right one. An empty replacement clears it. Ordinary fields, individual key events, shell history and process arguments lack this protection. Treat recordings as sensitive.

## How it works

- **Bound to origins.** `shop@https://shop.example` may only be typed into pages of that
  origin. A sign-in used on two origins names both: `shop@https://shop.example,https://login.example`. Typing it into another frame or site fails with a `secret` error.
- **Resolved in the broker.** The value lives outside the page process and outside the model's
  context. The page receives it at once, as a password manager fills a field (`input` and
  `change`, no key events), so the page never holds part of it.
- **Never shown.** Views show the field as `="•••"`, screenshots paint dots, and outcomes,
  page tool results, recordings, logs and CDP and BiDi messages carry the handle instead of the
  value when the page echoes it, in every tab of the session, also after the tab that typed it
  closed. A page that transforms the value before echoing it (reverses or splits it) is not
  caught; see the
  [threat model](https://docs.rs/pageon/latest/pageon/threat_model/) (P-07).
- **Refused at egress.** If a page tries to send the secret to any origin outside its binding,
  the request is refused. The check finds the raw value and its base64 form in URLs, headers and
  bodies, and the URL-encoded, form-encoded and JSON-escaped forms in URLs and in bodies up to 1 MiB. Requests that
  carry it to its own origin are labelled `secret:shop` for the [guard](@/docs/security.md#guard).

A session with a secret or passkeys carries your identity, so [a page's own writes](@/docs/security.md#page-writes) are held too: they need the same grant and approval as the agent's.

## One-time codes

```sh
export PAGEON_SECRET_OTP='JBSWY3DPEHPK3PXP'      # the TOTP seed
pageon mcp --secret otp:totp@https://shop.example
```

`type e5 secret://otp` types the current code. The variable may also hold the `otpauth://totp/` address from the site's QR code, with its digits, period and algorithm.

## From a password manager

A [plugin](@/docs/plugins.md#secrets) gives a value when the agent types `secret://PLUGIN/NAME`. `pageon plugin new vault --from vault` makes one that reads an export of Bitwarden.

## Passkeys

```sh
pageon mcp --passkeys ~/.config/pageon/passkeys.json
```

The agent clicks a site's "Sign in with a passkey" (or "Create a passkey") button, and the
site's WebAuthn call is answered from the store: ES256 credentials, discoverable, created with
the `none` attestation.

- **Held by the broker.** Private keys never enter the page process, a recording, an outcome or
  a view. The store is a JSON file created with mode 0600; passkeys a site creates are added.
- **Bound to the site.** A credential signs only for its relying party, checked against the
  page's origin in the broker, and only after a click or key the agent sent.
- **What sites see.** A platform authenticator that has verified its user. There is no
  autofill picker (`isConditionalMediationAvailable()` is false), so sites show their button;
  with several passkeys for a site, the newest signs.

Passkeys on a person's own phone or security key are not the agent's: hand those sign-ins to a
person with a [takeover](@/docs/mcp.md#handing-over-to-a-person), and the session keeps the
signed-in state.

## In code

```python
from pageon import Browser, Secret

Browser(secrets=[Secret("shop", "https://shop.example")])  # the value from PAGEON_SECRET_SHOP, or value=
Browser(passkeys="~/.config/pageon/passkeys.json")
```

```rust
let env = Secrets::new(Live::default())
    .with("shop", Secret::value(password).origins(["https://shop.example"]));
```
