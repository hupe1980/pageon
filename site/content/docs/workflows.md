+++
title = "Workflows"
description = "Compile a solved task into a workflow that reruns without a model, survives cosmetic changes, stops where a site drifted, is repaired by hand, and exports as a Playwright test."
weight = 42
[extra]
seo_title = "Workflows: rerun solved tasks without a model"
group = "Reproducible sessions"
+++

Once an agent has solved a task, it should not need a model to do it again. pageon compiles a
recorded session into a workflow: readable JSON that names elements the way the agent saw them.

```sh
pageon fetch https://shop.example/login --origin https://shop.example --secret shop@https://shop.example --approve \
  --act "type e3 ada" --act "type e4 secret://shop" \
  --act "click e5" --act "click e9" --record ep.json
pageon workflow compile ep.json -o report.flow.json
pageon workflow run report.flow.json --param user=bob --origin https://shop.example --secret shop@https://shop.example --approve
```

Set `PAGEON_SECRET_SHOP` in the operator environment. A vault submission leaves a
withheld request in the v2 recording. Compilation reads the steps and preserves
`secret://shop`. Offline replay refuses that recording. Running the workflow
requires a fresh grant and a new decision for each write.

{% raw %}
```json
{
  "workflow": 1,
  "start": "https://shop.example/login",
  "params": [{ "name": "user", "default": "ada" }],
  "steps": [
    { "do": "type", "target": { "role": "textbox", "name": "User" }, "text": "{{user}}" },
    { "do": "type", "target": { "role": "textbox", "name": "Password" }, "text": "secret://shop" },
    { "do": "click", "target": { "role": "button", "name": "Sign in" },
      "expect": "https://shop.example/account" },
    { "do": "click", "target": { "role": "link", "name": "Reports" } }
  ]
}
```
{% endraw %}

- **Locators** use the role and accessible name. A recorded position cannot resolve a tie.
- **Typed values become parameters**; secrets stay `secret://` handles.
- **Navigating steps say where they should land.**
- Runs use the session’s sandbox, policy and vault.

## Checks

Each step can carry `check`: [expectations](@/docs/actions.md#expectations) a run verifies
after the step, so a replay proves what each step did, not only where it led:

```json
{"do": "click", "target": {"role": "button", "name": "Place order"},
 "check": ["request POST /orders 2xx", "see \"Order confirmed\""]}
```

Expectations an agent gave while acting (`expect`) are saved into the workflow. A check that
fails stops the run at that step as `drifted`, with the evidence: `check failed: ✗ request POST
/orders 2xx: POST https://shop.example/orders → 500`.

## When the site changes

| Change | What the run does |
| --- | --- |
| Refs shifted or fields reordered | Continues when the role and name still identify one element. |
| Two links named Report during recording or replay | Stops before clicking either link. Choose a unique target and save the repaired workflow. |
| A label was renamed ("Sign in" → "Sign in now") | Follows it and reports **soft drift** |
| A target is gone, or a step lands elsewhere | Stops at that step: **drifted** (exit 7), with what the page offers instead |

## Repair

After a drift the tab stays where the run stopped. Finish the task by hand (or let the agent),
then save: the session compiles into the repaired workflow. Over MCP that is
`browser_workflow_run` then `browser_workflow_save`; in Python `tab.workflow_run(...)` and
`tab.workflow_save()`. Workflows travel as JSON in tool arguments; the server never reads or
writes files a model names.

## Export to Playwright

A workflow exports as a Playwright test, so a task an agent solved in pageon becomes a
regression test that runs in Chromium, Firefox and WebKit in CI:

```sh
pageon workflow compile ep.json | pageon workflow export - -o checkout.spec.ts
PAGEON_SECRET_SHOP=… npx playwright test checkout.spec.ts
```

{% raw %}
```js
test("workflow from https://shop.example/login", async ({ page }) => {
  await page.goto("https://shop.example/login");

  // 1. type textbox "User"
  await page.getByRole("textbox", { name: "User", exact: true }).fill(params["user"]);

  // 2. type textbox "Password"
  await page.getByRole("textbox", { name: "Password", exact: true }).fill(secret("PAGEON_SECRET_SHOP"));

  // 3. click button "Place order"
  const response3 = page.waitForResponse((r) => r.request().method() === "POST" && path(/^\/orders$/)(r.url()));
  await page.getByRole("button", { name: "Place order", exact: true }).click();
  expect(String((await response3).status())).toMatch(/^2\d\d$/);
});
```
{% endraw %}

- Each step becomes one statement on `getByRole(role, { name, exact: true })`.
- Checks become assertions with pageon's meaning: URL patterns ignore query and fragment,
  `see`/`no` ignore case and spacing, `request` and `download` waits start before the step.
- Parameters read `PAGEON_PARAM_<NAME>` (the recorded value is the default); secrets read only
  `PAGEON_SECRET_<NAME>` and never appear in the file.
- Steps without a faithful Playwright form fail the export, naming the step: a recorded ref
  without role and name, an ambiguous target, a WebMCP tool call, an upload of a download.
- A pageon run follows a renamed label and reports soft drift; the exported test fails instead.

Over MCP, `browser_workflow_save` with `{"playwright": true}` adds the test to its reply; in
Python, `tab.playwright_test()`; in Rust, `pageon::workflow::playwright(&workflow)`.

## Sign-ins that renew

Sign-ins expire mid-task. Record the sign-in once and name it with `--sign-in`:

```sh
PAGEON_SECRET_PORTAL=… pageon fetch https://portal.example/login --origin https://portal.example --secret portal@https://portal.example --approve \
  --act "type e1 ada" --act "type e2 secret://portal" --act "click e3" --record login.rec.json
pageon workflow compile login.rec.json -o login.flow.json

pageon mcp --origin https://portal.example --secret portal@https://portal.example --approve --sign-in login.flow.json
```

The workflow's start page is the site's sign-in page. When an agent's action is redirected from
another page of that site to the sign-in page, or answered 401, pageon runs the workflow (the
password from the vault, a TOTP code if the secret is `:totp`) and opens the page again:

```text
signed out of portal.example (redirected to the sign-in page); signed in again with login.flow.json (3 steps), reopened /orders
ok open https://portal.example/orders · …
```

- Only engine facts count (where a page request went, its status), never page text.
- A write is never sent again: after a POST met 401, the reply says `the POST was not sent
  again: do it again`.
- The sign-in runs as the agent's own actions: origins, guard, approver and recording apply.
- Three renewals of a site in a row that do not hold, and pageon stops (`not signing in
  again`), so a wrong password cannot lock the account.
- The reply carries `signed_in` (origin, workflow, why) in its structured content.

`--sign-in` works on `pageon mcp` and `pageon open` (repeatable, one per site); Python:
`Browser(sign_ins=["login.flow.json"])`.
