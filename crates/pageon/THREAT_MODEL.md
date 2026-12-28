# Threat model

This document defines what pageon is meant to defend against, what it trusts and where it
stops. It lists every known threat class with its status and evidence, including the open
ones. Report a suspected vulnerability privately as described in [SECURITY.md](https://github.com/hupe1980/pageon/blob/main/SECURITY.md).

## Release status

The model was built with
[ThreatSpec](https://github.com/hupe1980/spec-kit-threatspec) (STRIDE, the OWASP Top 10 for LLM
and for Agentic Applications 2026, MITRE ATLAS, MAESTRO) over every feature. Every status below
is checked against the code and its tests; classes marked *reproduced* were also confirmed by
running pageon.

pageon runs each page in a sandboxed content process built with
[procage](https://github.com/hupe1980/procage) (Seatbelt on macOS; Landlock, seccomp and
namespaces on Linux). A broker process keeps the network, the egress policy, the secrets vault,
the guard client and the recorder, and performs every request on the page's behalf. All page
text in the agent's views is quoted.

Runtime policy v1 uses procage with `Base::None` and `Network::None`.
Explicit file grants avoid the extra library paths in `Base::Runtime`.
On Linux the receipt gives the fitted tier, Landlock ABI and PID namespace status.
T1 isolates the run in a PID namespace. T2 has no PID namespace.
The renderer syscall allowlist and aggregate memory cap are off by default.
Rust hosts can require a delegated Linux cgroup v2 memory limit. The group contains the renderer and its forks. The broker stays outside it.
A required limit cannot be relaxed. The broker uses the final group receipt to classify exhaustion and preserves write uncertainty.
Linux grants read access to the binary and selected glibc runtime files, with `Exec::Never`.
macOS grants execution only to the canonical binary, which can re-execute itself. It allows
dyld to read and map `/System/Library` and `/usr/lib`, read the root directory and query
sysctls. No developer tool directory is granted. procage's link check is off there: the policy
grants no writes and no user directory. The cage denies fork unless the session offers lookahead
(`SandboxOptions::lookahead`: `pageon mcp`, shell sessions and the Python package).
The receipt identifies the runtime policy, backend, binary and relaxations. Re-run
`the_cage_holds` on both hosts when the policy or its dependencies change.

Typed and pasted nonempty password literals are refused at entry. Named fills require
a broker grant for the requested handle and a matching frame origin. The guard protects
these actions only. It cannot remove a literal already present in an upstream model prompt,
shell history or a caller's own logs. A trusted origin receiving the value can read it.

When configured, the broker asks block lists (`--block`) and request filters after origin denials
and before the guard and approver. They can only refuse: a list's exceptions apply to its own rules.
Pages the agent opens are never refused by a list. The content process says what a request is for
(`script`, `image`), so a hostile page can dodge rules by type. Filters of a Rust host run in its
process, outside the sandbox; one that panics refuses.

Converters (`--convert`) run a program of the operator with the operator's rights, outside the
sandbox, on files from the network. They run only for a document that is opened, never for what a
page loads, with a fixed command, the media type in `CONTENT_TYPE`, at most 4 MiB of output and
300 s. The output is page content like any Markdown document (P-44).

It does **not**, in this build:

- authenticate clients of the CDP, BiDi and MCP HTTP endpoints beyond loopback, `Host` and
  `Origin` checks and the per-run secret in the printed URL (P-11);
- restrict public reads to named destinations unless the operator supplies origin sets.
  Live Config sessions require a write grant and an approval or guard decision, except for a
  page's own writes before the agent acts on its site (P-05);
- recognise secrets that a page transforms (reverses, splits, re-encodes) before sending or
  echoing them (P-06, P-07);
- encrypt recordings and saved state files: they hold cookies and response bodies, and are
  protected only by being readable by the operator alone (P-08).

## Adversary

- **A hostile page**: any site the agent visits, its scripts, third-party scripts and
  cross-origin frames inside it, and the servers that answer. It is adaptive and writes text
  meant for the model (indirect prompt injection), for pixels (vision models) and for the guard.
- **A hijacked agent**: the model driving pageon, after following injected page text. It can
  call every action and tool the operator exposed, with any arguments.
- **A local process** on the same host, of the same or another user.
- **A network attacker** on the path between pageon and a site.
- **A compromised content process**: page code that exploited the engine (V8, the bindings,
  layout) and now runs arbitrary code inside the sandbox.

## Assets

- Secrets in the vault and TOTP seeds; the Web Bot Auth signing key.
- Session state: cookies, localStorage and sessionStorage, including imported logins.
- The operator's files and programs, the host's private network and cloud metadata endpoints.
- The ability to send requests on the operator's behalf, above all writes.
- What the model reads: views, outcomes, screenshots, tool results.
- Recordings and saved state files.
- Control of the browser session through MCP, CDP, BiDi and the takeover view.

## Trusted

- The operator and the configuration they give: origin sets, secrets, the approver, the guard
  program, converter programs, block lists and request filters, and the identity file.
- The agent host process that starts pageon (an MCP host, the Python package, a CDP client), or a
  program that embeds it through `pageon::Config`, which assembles exactly the session the CLI does.
- The kernel, the OS sandbox facilities, and procage.
- The person who uses the takeover live view.

## In scope

- Everything a hostile page can do through the engine, the network and the agent's views.
- Everything a hijacked agent can do through pageon's actions and tools.
- Leaks of secrets, session state and files to pages, to the model, to protocol clients and to
  disk.
- Local processes reaching pageon's loopback endpoints.
- A compromised content process attacking the broker.

## Out of scope

- Bugs in the kernel, the OS sandbox or procage itself (see procage's own threat model).
- Side channels, and denial of service beyond the limits listed under P-20.
- A malicious operator, agent host or guard program.
- What a site does with data the operator allowed pageon to send it.
- Whether the model obeys quoted page text. pageon quotes and marks it; deciding not to follow
  it is the harness's and the model's job (P-09).

## Strength

The sandbox reduces what engine exploits can reach, and the broker's checks hold however the
model behaves. They do not make a hijacked agent harmless: without explicit origin restrictions, a read
can still disclose data in its URL. Raw Rust environments are caller-controlled. Origin sets are
the hard boundary; the secrets check at egress is defence in depth against common encodings,
not against a page that transforms a value on purpose.

## Threat classes

Ids are stable and never reused. The fields are:

- **Disposition**: `mitigate` (pageon is designed to prevent it), `harness` (the operator or
  agent harness must handle it, with help from pageon), `accept` (a recorded risk).
- **Status**: `mitigated` only with test evidence and no known open variant; `partial` when
  variants are open (listed under Open variants); `open` when no control covers it;
  `documented` when the harness owns it.
- **Evidence**: tests in the repository (`file::test`) that attempt the attack and assert the
  refusal.

| Id | Class | Description | Sev | Disposition | Status | Evidence |
|---|---|---|---|---|---|---|
| P-01 | Local files through `file:` | A web page loads `file:` URLs through iframes, scripts, stylesheets or `fetch`, and a hijacked agent opens them with `browser_open`. The broker reads them; the policy exempts `file:`, even with origin sets. File contents appear in the agent's view, scripts run, and load/error events reveal which files exist. *Reproduced, then fixed:* only `file:` documents load `file:` URLs, and agents need `--allow-files`. | critical | mitigate | mitigated | crates/pageon/tests/hardening.rs::web_pages_cannot_read_local_files, ::a_redirect_cannot_lead_onto_the_disk, ::local_pages_keep_their_own_files, ::agents_need_allow_files_for_local_pages, ::cdp_navigation_to_local_files_is_refused |
| P-02 | Private network (SSRF) | Requests to loopback, private ranges, link-local and metadata endpoints, in any address encoding, through redirects and through DNS answers. | critical | mitigate | partial | crates/pageon/tests/network.rs::us3_private_destinations_are_blocked_by_default, ::us3_blocked_loads_say_what_to_do; crates/pageon-env/tests/live.rs::private_addresses_are_refused_before_connecting; crates/pageon-env/src/addr.rs::tests::transition_and_documentation_addresses; crates/pageon/tests/hardening3.rs::transition_addresses_are_private |
| P-03 | Engine exploit escapes the cage | Code that compromised the content process reads files, writes, connects or executes programs. | high | mitigate | mitigated | crates/pageon/tests/sandbox.rs (the_cage_holds, dropping_a_session_ends_its_run, a_killed_content_process_is_reported) |
| P-04 | Compromised content process lies to the broker | The broker trusts fields the content process sends: `allow_private`, labels and cause, the origin a secret is typed into, recorded steps. The cookie jar also lives in the content process. The broker decides `allow_private` from the command it serves, releases a secret once for the handle its own type action types, records steps it describes itself, drops `secret:` labels, and keeps `HttpOnly` cookies out of the content process. | high | mitigate | mitigated | crates/pageon/src/sandbox.rs::tests::allow_private_comes_from_the_served_command, ::secrets_only_for_the_typed_handle_once, ::steps_come_from_the_served_command, ::http_only_cookies_stay_in_the_broker; crates/pageon/tests/broker.rs::http_only_sessions_work_caged_with_the_cookie_in_the_broker, ::a_caged_session_with_http_only_cookies_replays |
| P-05 | Unapproved egress | Requests outside the origin sets, writes without approval, and first contacts the operator never saw. A `GET` that names another method in an override header (`X-HTTP-Method-Override` and its kin) counts as a write. A page's own writes before the agent acts on its site leave without approval, and `POST`s that only ask count as reads (see Open variants). | critical | mitigate | partial | crates/pageon/tests/policy.rs::malformed_scope_never_enters_a_job, ::policy_matrix_in_process_and_caged, ::a_method_override_is_a_write, crates/pageon/tests/guard.rs::live_config_requires_scope_and_a_decision_for_writes; crates/pageon/tests/guard.rs::the_guard_sees_metadata_and_decides; crates/pageon/tests/background_writes.rs::a_page_sends_its_own_writes_until_the_agent_acts, ::with_the_private_network_only_the_own_site_is_written_to, ::the_users_identity_keeps_every_write_held, ::the_broker_keeps_the_record_across_the_cage, ::a_foreign_frames_write_is_not_the_pages_own, ::a_query_is_a_read_unless_it_asks_for_another_method, ::a_page_of_another_site_is_untouched, ::a_graphql_query_is_a_read; crates/pageon/tests/hardening.rs::an_origin_without_a_scheme_is_a_usage_error |
| P-06 | Secret exfiltration at egress | A page sends a vault secret to an origin it is not bound to. | high | mitigate | partial | crates/pageon/tests/guard.rs::a_secret_never_leaves_for_another_origin; crates/pageon/src/secrets.rs::secrets_are_found_in_every_encoding |
| P-07 | Secrets reach the model or a protocol client | A secret appears in views, outcomes, screenshots, tool results, toolset reads (console, network), or CDP and BiDi messages. Secrets are filled at once as a password manager fills a field, so no prefix of one ever exists in the page to be logged. | high | mitigate | partial | crates/pageon/tests/secrets.rs::secrets_reach_the_server_and_nothing_else; crates/pageon/tests/toolsets.rs::secrets_stay_out_of_every_result; crates/pageon/tests/paint.rs::secrets_never_reach_pixels; crates/pageon/tests/bidi.rs::secrets_never_reach_bidi_messages; crates/pageon/tests/hardening.rs::secrets_are_redacted_session_wide |
| P-08 | Secrets and session data at rest | Recordings and saved state files hold cookies, response bodies and encoded or plain-typed credentials, readable by other local users. A recording also holds the randomness pages drew, so the Web Crypto keys a page generated (DPoP, session keys) can be rebuilt from it: treat recordings as credentials. | high | mitigate | partial | crates/pageon/tests/identity.rs::recordings_never_hold_signatures_or_keys; crates/pageon/tests/hardening.rs::recordings_and_state_files_are_private; crates/pageon-env/src/record.rs::cookie_values_are_not_recorded, ::a_body_limit_stops_the_recording |
| P-09 | Indirect prompt injection | Page text steers the model. pageon quotes all page text, marks hidden text, input traps and third-party frames, and refuses to act on hidden fields; a quoted instruction can still persuade a model. | high | mitigate, harness | partial | crates/pageon-agent/src/quote.rs::engine_vocabulary_stays_inside_quotes; crates/pageon/tests/mcp.rs::browsing_through_mcp; crates/pageon/tests/hardening.rs::page_error_text_cannot_forge_view_lines, ::clipped_text_is_marked_hidden_and_left_out_of_markdown, ::download_names_cannot_forge_outcome_lines |
| P-10 | Injection through pixels | Text a person cannot see (white, tiny, in third-party frames) instructs a vision model. `--mask` paints over it. | high | mitigate | partial | crates/pageon/tests/paint.rs::masks_cover_what_people_cannot_see_and_nothing_else |
| P-11 | Endpoint hijack | A web page (cross-site WebSocket or POST, DNS rebinding) or a local process drives the CDP, BiDi or MCP HTTP endpoint. | high | mitigate | partial | crates/pageon/tests/cdp.rs::the_endpoint_refuses_foreign_hosts_and_origins, ::idle_connections_and_quoted_commands_cannot_stop_the_endpoint; crates/pageon/tests/bidi.rs::the_endpoint_is_caged_and_refuses_like_cdp; crates/pageon/tests/cdp.rs::the_endpoint_answers_only_its_printed_url, ::allowing_every_origin_warns; crates/pageon/tests/mcp.rs::streamable_http_serves_2026_and_refuses_the_rest |
| P-12 | Takeover view | Another party claims the live view, or what the person types leaks. What the person typed (passwords, codes) reached the agent as `press` outcomes and was recorded. *Reproduced, then fixed:* takeover input is the person's, not a step. | critical | mitigate | mitigated | crates/pageon/tests/takeover.rs::a_person_logs_in_through_the_live_view, ::nobody_comes_and_it_times_out; bindings/python/tests/test_browser.py::test_takeover_hands_the_page_to_a_person; crates/pageon/tests/mcp.rs::the_live_view_url_goes_to_the_person_never_to_the_model; crates/pageon/tests/takeover.rs::a_trickling_client_cannot_hold_the_view |
| P-13 | Lookahead side effects | A branch sends a write, changes the main line, hangs it, or misreports what it sent. | high | mitigate | partial | crates/pageon/tests/fork.rs::writes_are_held_never_sent, ::the_main_line_is_untouched, ::lookaheads_leave_recordings_exact; crates/pageon/tests/hardening3.rs::lookahead_reads_leave_first_contact_alone, ::a_lookahead_branch_has_a_deadline |
| P-14 | Replay and reset | A reset sends a request again; a replay goes online or weakens the session. | high | mitigate | partial | crates/pageon/tests/replay.rs::resets_are_exact_and_send_nothing, ::divergences_are_explained; crates/pageon/tests/hardening.rs::live_replay_holds_recorded_writes |
| P-15 | Identity misuse | The signing key leaks, signatures are replayed or spent by pages, or a page forges signature headers. | high | mitigate | partial | crates/pageon/tests/identity.rs::the_identity_commands, ::recordings_never_hold_signatures_or_keys, ::https_signatures_verify_independently, ::http_requests_carry_no_signature_and_pages_cannot_forge_one |
| P-16 | robots.txt and refusal integrity | A page or server bypasses robots.txt or spoofs a refusal. Crawls check robots.txt by default; single pages only with `--robots respect`. | medium | mitigate | partial | crates/pageon/tests/identity.rs::robots_txt_is_honoured_for_the_pages_an_agent_opens_when_asked, ::refusals_are_typed_everywhere; crates/pageon/tests/mcp.rs::refusals_reach_the_agent; crates/pageon/tests/hardening3.rs::robots_txt_fails_closed_and_decodes_paths; crates/pageon-net/src/refusal.rs::retry_after_is_capped_at_an_hour |
| P-17 | Page tool poisoning (WebMCP) | A page or third-party script registers tools whose names, descriptions, schemas, provenance or results mislead the agent. | high | mitigate | partial | crates/pageon/tests/webmcp.rs::hints_only_tighten, ::not_in_insecure_contexts, ::tools_are_called_as_actions; crates/pageon/tests/hardening3.rs::tool_schemas_cannot_write_view_lines; crates/pageon/tests/webmcp.rs::tools_are_called_as_actions |
| P-18 | Guard integrity | The guard sees the wrong effect, page-authored text, or secrets, or stalls. It fails closed. | medium | mitigate | partial | crates/pageon/tests/guard.rs::command_guards_speak_json_lines_and_fail_closed; crates/pageon/tests/guard.rs::guard_verdicts_must_match_their_effect, ::the_guard_sees_handles_and_clipped_page_text, ::host_guard_discards_late_verdicts_and_keeps_approval_separate, ::unavailable_host_guard_cannot_escalate_or_expand_scope |
| P-19 | Script loading | Inserted, module or imported scripts run where HTML would not run them, or escape the policy. | high | mitigate | partial | crates/pageon/tests/modules.rs::modules_import_maps_and_inserted_scripts_follow_html, ::late_import_maps_merge_and_refused_imports_say_why; crates/pageon/tests/hardening.rs::cloned_inert_scripts_stay_inert; crates/pageon/tests/hardening3.rs::a_document_has_module_and_request_caps |
| P-20 | Resource exhaustion | A page or a client exhausts memory, time or requests. | medium | mitigate | partial | crates/pageon-js (time, heap and task limits; see its README); crates/pageon/tests/hardening.rs::deeply_nested_pages_render; crates/pageon/tests/cdp.rs::idle_connections_and_quoted_commands_cannot_stop_the_endpoint; crates/pageon/tests/hardening3.rs::an_action_reports_at_most_twenty_dialogs_and_popups, ::a_silent_content_process_times_out; crates/pageon/tests/sandbox.rs::progress_does_not_renew_a_command, ::command_deadline_bounds_a_full_pipe; crates/pageon/tests/fork.rs::tabs_redirects_and_previews_share_one_request_limit, ::preview_spends_the_last_payload_byte_before_a_write; crates/pageon/tests/sandbox.rs::excess_http_bytes_stop_before_the_next_chunk; crates/pageon-env/tests/realtime.rs::closing_an_idle_event_stream_releases_the_socket_without_polling; crates/pageon/tests/guard.rs::a_blocked_guard_uses_the_command_budget_and_stops_its_pipeline; crates/pageon/tests/sessions.rs::a_committed_write_with_no_reply_is_uncertain; crates/pageon/src/paint/mod.rs::paints_stay_within_the_pixel_budget; crates/pageon/src/mcp/mod.rs::long_lines_are_refused_and_skipped |
| P-21 | Web isolation | A page reads another origin's data, steals or plants cookies, or loads mixed content. | high | mitigate | mitigated | crates/pageon/tests/network.rs::us1_fetch_and_cors_matrix, ::us2_public_suffix_and_prefix_rejections_are_logged, ::us2_partitioned_cookies_stay_with_their_top_level_site, ::us3_mixed_content_is_blocked; crates/pageon-net/tests/http_state.rs |
| P-22 | Shared helper realms | A page tampers with code a protocol client runs in CDP's utility world or a BiDi sandbox, through shared JavaScript globals. Isolated worlds are separate V8 contexts over the same document, and objects never cross worlds. | medium | mitigate | mitigated | crates/pageon-js/tests/worlds.rs; crates/pageon/tests/cdp.rs::isolated_worlds_are_separate_javascript_over_one_document; conformance/puppeteer/test/worlds.test.mjs; conformance/playwright/test/worlds.test.mjs |
| P-23 | Web components | Shadow and slotted content reaches the agent unquoted or unmarked; component styles or crafted selectors escape their tree and falsify views and actionability; repeated ids across shadow trees borrow labels (a field named by another component's label); closed shadow internals leak to page scripts through retargeting gaps; custom element callbacks loop without bound. | high | mitigate | mitigated | crates/pageon/tests/components.rs::components_render_in_views, ::shadow_labels_name_their_own_inputs, ::shadow_elements_get_the_same_actionability_checks, ::the_platform_checks_pass, ::runaway_reactions_are_bounded; crates/pageon-layout/tests/shadow.rs; crates/pageon-style/tests/shadow.rs |
| P-24 | Harness code execution | Model output that a harness runs on the agent host, outside the cage. BrowserGym's `PageonEnv.step` runs the action string with Python's `exec` and full builtins, as BrowserGym does with Chromium, so a hijacked model's `__import__('os').system(…)` ran on the host. *Found by reading code, then fixed:* actions are parsed with `ast`, and only calls to action functions with literal arguments run. | high | mitigate | mitigated | bindings/python/tests/test_actions.py::test_anything_but_action_calls_runs_nothing, ::test_browsergym_action_strings_run_in_order |
| P-25 | Action target integrity | Replacing a node retires its ref. Dispatch rechecks the target after scrolling and rejects detached or inert frame owners. Drags check the drop point between phases. Workflows stop on duplicate matches. Residual risks include same-node changes to business data, a unique near-match after a rename, and raw coordinate input. | medium | mitigate | partial | crates/pageon/tests/actions.rs, crates/pageon/tests/frames_script.rs, crates/pageon/tests/drag.rs, crates/pageon/tests/workflow.rs, crates/pageon/tests/scrolling.rs |
| P-26 | Terminal output injection | Page text with control characters (ESC, OSC) reaches the operator's terminal raw through `pageon fetch` text and html dumps. *Reproduced, then fixed:* `pageon fetch` escapes control characters other than newline and tab. | low | mitigate | mitigated | crates/pageon/tests/cli.rs::page_text_cannot_drive_the_terminal |
| P-27 | Session history manipulation | A page uses the History API to show the agent a URL of another site, to flood the history and bury the agent's way back, or to trap `back` with entries it adds on its own. | medium | mitigate | mitigated | crates/pageon/tests/platform.rs::a_page_cannot_flood_or_trap_the_history, ::single_page_apps_route_in_place_and_back; crates/pageon/tests/fixtures/platform/checks.html |
| P-28 | Predictable page randomness | `crypto.getRandomValues` and `randomUUID` values (a page's tokens, nonces, PKCE verifiers) are predictable from a deterministic or weakly seeded generator. They come from a per-document ChaCha20 stream keyed with 256 bits from the OS (live) or the recording (replay); recordings therefore hold what reproduces them and stay secret (P-08). | high | mitigate | mitigated | crates/pageon/tests/platform.rs::crypto_values_differ_live_and_replay_exactly |
| P-29 | Cross-frame isolation | A cross-origin frame (an ad, a hostile widget) reaches the host's or a sibling's objects, document or nodes. Or it reads a payment field, receives a message meant for another origin, forges `event.origin`, or navigates the top page. Documents of other origins run in separate engines and see only remote windows (HTML's cross-origin members; `SecurityError` otherwise; location writes refused). Windows in other tabs are remote too, of one origin or not, and `noopener` or `Cross-Origin-Opener-Policy` cuts the link. `targetOrigin` is checked at delivery and `event.origin` comes from the sender's realm. Wrappers of another realm are refused before their slot is read. The mailbox and pump rounds are bounded. | high | mitigate | mitigated | crates/pageon/tests/frames_script.rs::the_cross_frame_checks_pass, ::the_cross_frame_checks_pass_caged, ::an_embedded_payment_field_talks_to_its_host, ::a_message_flood_is_bounded, ::frames_answering_each_other_forever_do_not_hold_an_action; crates/pageon/tests/popups.rs::a_site_can_cut_the_link, ::a_message_reaches_only_the_origin_it_names |
| P-30 | Form validation and element internals | A page plants instructions in a validation message (`setCustomValidity`, a component's `setValidity`, a pattern `title`) that the action outcome hands to the agent; a message quotes a typed secret; or a page grows custom states, form values or adopted stylesheet text without bound. Page-set messages appear in outcomes only as quoted page data clipped to 300 characters; pageon's own messages never quote a control's value, and every message passes the secret redaction; custom states are capped at 1024 per element and form values plus sheet text at 16 MiB per document, with one page error each. | medium | mitigate | mitigated | crates/pageon/tests/internals.rs::page_messages_are_page_data_and_secrets_stay_out, ::side_tables_are_capped; crates/pageon-dom/tests/validity.rs::types_patterns_and_lengths |
| P-31 | Operator files uploaded to a page | A hijacked agent or a protocol client names a host path (an SSH key, a password store); a page persuades the agent to upload a staged file into an attacker frame; a compromised content process asks for staged files outside an upload; a hostile download is re-uploaded elsewhere. Uploads (into file inputs, choosers or drop zones) take staged names only (CDP/BiDi: a staged path); the broker reads a file only for the upload action or protocol call naming it, once, for a frame of a bound origin, refusing directories and files over 64 MiB; download handles upload only to their own origin. Residual: the content process names the frame's origin (as for secrets), and a bound page can send the file's content onwards (origin sets bound it). | high | mitigate | mitigated | crates/pageon/src/files.rs::tests::only_staged_files_for_their_origins; crates/pageon/src/sandbox.rs::tests::files_only_for_the_upload_once; crates/pageon/tests/files.rs::uploads_are_refused_with_guidance, ::downloads_are_handles; crates/pageon/tests/drag.rs::files_drop_on_drop_zones, ::caged_drags_and_drops |
| P-32 | Realtime connections | A page's WebSocket frames post, bid or delete past the origin sets, guard, approver or `replay --live`'s hold; a frame carries a typed secret to another origin; a lookahead branch sends a frame or consumes the real page's messages; a socket reaches the private network (DNS rebinding); a page opens sockets without end or a server sends huge messages. Opens are reads and frames are `SEND` writes under the policy; the vault checks frames like bodies; a branch opens nothing, receives nothing and its first frame is held as pending; the broker resolves the host and connects to the vetted address; 16 connections, 4 MiB messages, 30 s handshakes. Residual: a frame navigating on its own keeps its document's sockets until the page goes. | high | mitigate | mitigated | crates/pageon/tests/realtime.rs::frames_are_writes_under_the_policy, ::secrets_do_not_leave_over_sockets, ::caged_chat_and_a_lookahead_that_would_send, ::the_private_network_and_navigation_close_connections; crates/pageon-env/tests/realtime.rs::websocket_live_recorded_and_replayed, ::connections_and_messages_are_bounded |
| P-33 | Vendor toolsets | A model (perhaps injected) calls a member the session did not offer (`javascript_exec` with the page's privileges), uploads a host file by path, reads secrets through console, network or page reads, types a vault secret into whatever has focus, clicks an overlay or a third-party frame at a coordinate believing it hit its target, forges tab lines through a page title, or has later calls of a turn run after an earlier one failed; a local process reaches the methods. Only offered members run (`javascript_exec` with `--allow-javascript-exec`, in an isolated world); `file_upload` takes staged names, refuses paths; every result is redacted, reads capped; focused typing releases a secret only for the focused frame's origin into an editable element; coordinate results name the element hit and mark third-party frames; titles and URLs cleaned of control and line separators; a turn stops at its first failure; the methods ride the MCP transport and its checks and are never in `tools/list`. Residual: a model that ignores the hit description; `find` matches words, not meaning. | high | mitigate | mitigated | crates/pageon/tests/toolsets.rs::members_the_session_did_not_offer_are_refused, ::javascript_exec_runs_in_an_isolated_world_when_allowed, ::a_turn_stops_at_its_first_failure, ::tabs_and_their_inventory, ::claude_reads_and_acts_through_the_browser_toolset, ::definitions_stay_out_of_the_tool_list |
| P-34 | Parsed documents and message ports | HTML a page parses with `DOMParser` or `createHTMLDocument` runs its scripts, fires its handlers or fetches its resources (a sanitizer then executes what it meant to clean); a `MessagePort` carries data past `postMessage`'s origin checks. Parsed documents have no browsing context: nothing in them runs, loads or lays out, and their scripts stay inert when moved; sanitizers' attribute removal (`removeAttributeNode`) works, so DOMPurify cleans. Ports stay in their document: transferring or cloning one is a `DataCloneError`. | high | mitigate | mitigated | crates/pageon/tests/platform2.rs::the_platform_checks_pass, ::dompurify_sanitizes_through_domparser |
| P-35 | The clipboard | A page reads what the operator copied on the host, or plants text in it (pastejacking); a vault secret filled into a field is copied and pasted into another origin, or reported to the model; text a page copies carries instructions to the model. One clipboard per session, in the engine, never the host's: `readText` is refused, writes need a click or key, pages read only the data of a paste the agent made; password fields and vault-filled fields copy nothing, a clipboard holding a secret's value is dropped, copied text is redacted, quoted as page data and cut at 2,000 characters. Residual: the agent may paste one origin's text into another (P-38 records what the agent read). | high | mitigate | mitigated | crates/pageon/tests/editing.rs::secrets_and_passwords_are_never_copied, ::a_copy_button_reports_what_it_copied_and_paste_carries_it_across_tabs, ::copied_text_is_quoted_and_cut, crates/pageon/tests/fixtures/editing/checks.html (readText, writeText) |
| P-36 | Passkeys | A compromised page process takes the agent's passkey private keys; a page of one origin obtains a signature for another site's relying party; a page signs in silently on load; a recording rebuilds a key; the store file is read by another local user. Keys stay in the broker, which builds and signs the authenticator data itself (the rp id hash of an rp id it checked against the page origin: the host or a registrable, non-public suffix of it, on https); answers only during the agent's actions, and the page asks only after a click or key; keys come from the operating system's randomness, never the session's; the store is created 0600 and rewritten atomically, and the config check warns when it is readable by others. Residual: a compromised content process can claim another origin (as for secrets, P-04). | high | mitigate | mitigated | crates/pageon/tests/passkeys.rs::passkeys_work_caged_with_keys_in_the_broker, ::other_sites_and_silent_calls_are_refused, ::an_agent_registers_and_signs_in_with_a_passkey |
| P-37 | Identity options and the Chrome client | Native code (BoringSSL through boring) in every release binary is compromised or vulnerable; a site writes instructions into `Accept-Signature`, which reach the model in a refusal; a configured signature tag with quotes or separators changes the signature's parameters. boring, boring-sys, tokio-boring and http2 pinned exactly and built `--locked`, cargo-deny over all features and the feature built on every push; the requested tag is quoted page data cut to 80 characters, nothing else from the header is shown; tags are tokens checked at start. pageon never signs where the operator did not configure an identity. Residual: a vulnerability in a pinned native library until its update. | medium | mitigate | mitigated | crates/pageon-net/src/refusal.rs::tests::a_site_asking_for_a_signature, crates/pageon-env/src/identity.rs::tests::tags_are_tokens_and_signed, .github/workflows/ci.yml (chrome, deny) |
| P-38 | The agent as a cross-site channel | Content on one site (a post, an email, an ad frame) instructs the agent, which writes data or actions to another site; SOPBench measures agents breaking the same-origin policy this way. The broker records the sites whose content entered pages (documents, frames, `fetch`/XHR and event streams; read-write origins trusted) and labels every write `read-from:<site>` for the guard and the approver; `--cross-site-writes refuse` refuses such writes unless the approver approves. Residual: the default only labels; a compromised content process can mislabel a request's fetch destination, and text loaded through scripts is not recorded; read-write origins that host others' content are trusted. | high | mitigate | partial | crates/pageon/tests/agent_sop.rs::an_injected_cross_site_write_is_refused, ::by_default_writes_are_labelled_for_the_guard, ::the_approver_decides_with_the_sites_read, ::caged_sessions_decide_the_same |
| P-39 | IndexedDB | A page reads another origin's databases through the session's snapshots; the vendored implementation changes unnoticed; a page exhausts memory with huge databases. Snapshots are keyed by the realm's origin, chosen by the engine; opaque origins keep nothing; the bundle (fake-indexeddb 6.2.8 with pageon's persistence) is pinned by SHA-256; 50 MiB per origin, beyond which a commit is not kept and the page gets `QuotaExceededError`. Residual: two tabs writing one database keep the last commit. | medium | mitigate | mitigated | crates/pageon/tests/indexeddb.rs::a_signed_in_app_stays_signed_in, ::quotas_hold; crates/pageon-js/src/indexeddb.rs::tests::the_vendored_source_is_the_pinned_one |
| P-40 | Sandboxed frames | Content a site sandboxes (an email body, a user's snippet, an ad) reaches the site's origin, storage, cookies or DOM, sends same-site requests, runs scripts it was denied, or submits forms, opens popups and shows dialogs it was denied. The sandbox rides on the frame's client, combined with every ancestor's: without `allow-same-origin` the origin is opaque (`null`, its own engine, `SecurityError` for other documents, cookies, web storage and IndexedDB; requests cross-site with `Origin: null`); without `allow-scripts` no script, inline handler or `javascript:` URL runs; forms, popups and dialogs need their flags and log what was blocked. Residual: the top-navigation and other flags are not modelled (frames never navigate the top page here). | high | mitigate | mitigated | crates/pageon/tests/iframe_sandbox.rs::the_sandbox_checks_pass, ::the_sandbox_checks_pass_caged, ::forms_and_popups_need_their_flags, ::handlers_and_javascript_urls_need_allow_scripts; crates/pageon-net/src/lib.rs::tests::sandbox_flags_parse_and_nest |
| P-41 | Dedicated workers | Worker code reaches the page's objects or another origin's script; a `blob:` URL is read by another origin; a page stalls the session with workers or messages. Each worker is a context of the page's engine with its own global and security token, and only structured clones cross; scripts are same-origin, `data:` (opaque origin) or `blob:`; `blob:` URLs live in the creating origin's engine; at most 16 workers and 4096 waiting messages, worker tasks under the engine's limits; `terminate` and `close` drop pending work. | medium | mitigate | mitigated | crates/pageon/tests/workers.rs::the_worker_checks_pass, ::the_worker_checks_pass_caged, ::limits_hold |
| P-42 | Traces and spans | A trace or span carries a vault secret, page text or tool arguments to whoever opens it; a slow collector stalls tool calls; a client's malformed `traceparent` breaks export. Traces come from saved recordings (secret values redacted) and the tab's views and screenshots (handles, masks); spans carry only names, ids, versions, the origin and error kinds; export is a bounded queue drained by a background thread with a 2 s timeout and one warning; `traceparent` is parsed strictly. | medium | mitigate | mitigated | crates/pageon/tests/traces.rs::a_trace_carries_no_secret; crates/pageon/tests/mcp.rs::tool_calls_become_opentelemetry_spans, ::an_absent_collector_costs_tool_calls_nothing; crates/pageon/src/otlp.rs::tests::traceparents_are_read_strictly |
| P-43 | Credentials in URLs | A credential in a URL (reset or magic-link token, OAuth code, signed-URL signature, session id) reaches the model provider through views and outcomes, or anyone a recording is shared with; redaction breaks replays; a page steers find's hints; a page delays an effect so the agent repeats a consequential action; the compact view hides a warning. Credential parameter values (names by rule, 8+ URL characters) become `[redacted]` in `Tab::redact` (views, outcomes, finds, the state hash, step actions), MCP errors and tab lists, and in saved recordings (URLs, headers except cookies, text bodies, realtime, steps); replay matches requests with both URLs redacted. Find positions come from pageon, hints quote page text. `unknown` only when the action made no request or other effect, and it advises waiting. Compact keeps every element, alert, status line and dialog and says it is compact; full is the default. Residual: credentials outside URL parameters (JSON bodies, headers) rely on the vault; a recording made earlier through a credential URL hashes differently and needs recording again. | high | mitigate | mitigated | crates/pageon/tests/view2.rs::credential_parameters_stay_out_of_views_and_recordings, ::mcp_replies_redact_credential_parameters, ::find_tells_equal_elements_apart_beyond_the_budget, ::the_page_s_own_timers_and_visible_effects_keep_actions_ok, ::detail_levels_switch_per_call; crates/pageon-env/src/redact.rs::tests; crates/pageon-agent/tests/detail.rs |
| P-44 | Documents read as pages | A PDF, Markdown or text document smuggles markup, script or a `javascript:` link into the agent's page; a crafted PDF crashes or exhausts the parser; a PDF hides instructions in text a person cannot see; a site serves agents different Markdown. Converters emit escaped text and the converter's own elements only (Markdown's raw HTML as text, links to `http(s)` or relative URLs only, images as alt text), and the page runs no scripts; PDFs parse in the content process with panics caught, a 500-page cap and the response size limit, unreadable files staying downloads; text under 1 pt or off the page is `hidden-text`; `Accept: text/markdown` is sent only by `pageon fetch --prefer-markdown` and labelled; a converter's output is read the same way and marked `source:converted`, and its command holds nothing of the page. Residual: a converter is the operator's program and parses untrusted files outside the cage; PDF text covered by an image or drawn in a near-background colour is not detected; a parser stack overflow ends the content process (the cage contains it). | high | mitigate | mitigated | crates/pageon/tests/documents.rs::a_pdf_is_a_page_caged_and_in_process, ::llms_txt_is_an_index_and_markdown_runs_nothing, ::a_broken_pdf_stays_a_download_and_the_session_goes_on, ::markdown_renditions_only_when_asked_and_usage_is_shown; crates/pageon/tests/media.rs::a_converter_reads_what_is_opened; crates/pageon/src/documents.rs::tests |
| P-45 | Platform APIs | A page gets a permission granted, floods the scheduler or animations, uses `sendBeacon` as an unguarded exfiltration channel, or learns the host's time zone and core count. Permissions are never granted (`prompt`; `denied` after a request; `clipboard-write` granted to the focused page as browsers do) and the two APIs agree; scheduler tasks and animations are ordinary timers under the engine's task limit and settle window; `sendBeacon` is a `fetch` POST with the page's original `fetch`, so the egress policy, guard, labels, approver and recording see it; pages see UTC and 8 cores, caged and in-process. Residual: a program embedding the library keeps its process's time zone. | medium | mitigate | mitigated | crates/pageon/tests/coherence.rs::the_platform_checks_pass_in_process, ::the_platform_checks_pass_caged, ::the_binary_shows_pages_utc, ::floods_stay_within_the_engine_s_limits |
| P-46 | Form tools and the WebMCP domain | A page's form-tool text carries instructions or a third-party frame declares one; a page marks a consequential form `toolautosubmit`; a `respondWith` or JSON-LD answer carries instructions; a CDP `invokeTool` skips the guard; a page declares thousands of form tools. Form tools follow `registerTool`'s rules (secure context, `<iframe allow="tools">`) with engine provenance (origin, `script form`, third-party frame) and quoted text; autosubmitting calls are labelled consequential; answers are page data, cut at 32 KB; every surface calls tools through the tab's action (policy, labels, guard, recording); at most 64 form tools per document. Residual: a form hidden by CSS is listed (its fields are filled as the agent's input, under the same origin bindings for secrets). | medium | mitigate | mitigated | crates/pageon/tests/webmcp2.rs::form_tools_are_listed_and_called_caged_and_in_process, ::autosubmitted_writes_are_labelled_consequential, ::frames_need_allow_tools_and_listing_is_bounded; conformance/puppeteer/test/webmcp.test.mjs |
| P-47 | CLI sessions | Another local user drives a signed-in session through its socket; a shared or planted sessions directory, or a session name with `/` or `..`, redirects commands or writes; secret values or credentials in options end up on disk or in replies; a stalled client blocks the session; a forgotten session keeps a signed-in browser running. Sockets live in a directory owned by the user with mode 0700 (refused otherwise) and are created 0600; names are `[A-Za-z0-9_-]{1,32}`; secret values reach the session process only through its environment, its options file (0600) holds option strings, never values; a request line must arrive within 5 s and under 4 MiB; sessions close after 30 idle minutes by default, writing state and recording. Residual: processes of the same user can drive a session (as they can read its state file); credentials written into options themselves (a proxy URL with a password) are kept in the 0600 options file while the session runs. | medium | mitigate | mitigated | crates/pageon/tests/sessions.rs::private_directories_and_plain_names_only, ::secrets_stay_out_and_close_writes_state_and_recording, ::a_stalled_client_does_not_hold_the_session, ::idle_sessions_close_and_write_their_state |
| P-48 | The viewer | Another local process or a web page (CSRF, DNS rebinding) reads the viewer or approves a held write; page text runs as markup in the person's browser; a page shapes an approval so a harmful write looks harmless; per-write prompts decay into rubber stamps; the viewer shows secret values; long sessions exhaust memory. Loopback with a `Host` check, a random path token, the first browser's HttpOnly SameSite=Strict cookie, and a per-page token header plus matching `Origin` on writes; a static page under `script-src 'self'` and `frame-ancestors 'none'` that sets page text as text; alerts lead with the policy's facts (method, origin, labels) and mark page-written names; only writes the policy holds ask, grants cover one method and origin; steps show the redacted text the model read and effects show secrets as handles; 1,000 steps, 100 images, 8 connections. Residual: processes of the same user can read the cookie store of the person's browser; the person can still approve a write they did not read. | high | mitigate | mitigated | crates/pageon/tests/viewer.rs::supervise_caged, ::supervise_in_process, ::cli_sessions_serve_the_viewer; crates/pageon/src/viewer.rs::tests |
| P-49 | Sign-ins that renew | A site that always answers signed out makes pageon sign in until the account locks; a POST that met 401 is sent again after renewal; renewal skips the policy, approver or vault binding; a page fakes a sign-out to trigger a sign-in. One renewal per action and three in a row per origin at most; only the interrupted GET is opened again, writes are reported as not sent; the workflow runs as the agent's actions through the backend; sign-out is read only from document requests to the sign-in's own origin (redirected from another path to its sign-in page, or 401). Residual: a site that signs out after every request costs three sign-ins before pageon stops. | medium | mitigate | mitigated | crates/pageon/tests/sign_in.rs::expired_sign_ins_renew_caged, ::expired_sign_ins_renew_in_process, ::cli_sessions_renew_too; crates/pageon/src/sign_in.rs::tests |
| P-50 | Expectations | A page shows the expected words (hidden, or on an error page) while the real effect failed, so a check passes; evidence quotes a credential; many or pathological expectations slow every action. Request and download checks read the engine's log of the action; text checks read the agent view without `hidden-text` runs; evidence URLs are redacted; at most 16 expectations of 300 characters, linear wildcard matching, malformed ones refused before acting. Residual: text a page shows to people but means as a lie (a fake "Order confirmed" in plain sight) passes a `see` check; the docs steer consequential checks to `request`. | medium | mitigate | mitigated | crates/pageon/tests/verify.rs::expectations_caged, ::expectations_in_process, ::the_cli_and_fetch_exit_8_on_a_failed_expectation; crates/pageon/src/verify.rs::tests |
| P-51 | Cost reports | Counting tokens slows every call; the report prints secrets or credential URLs into CI logs. Only the reply text is counted (7 µs typical), with the existing tokenizer; the report prints step actions as recordings keep them (secrets as handles, credential parameters redacted), terminal-safe. Residual: none known. | low | mitigate | mitigated | crates/pageon/tests/cost.rs::replies_carry_their_cost_and_recordings_report_it, ::counting_is_cheap |
| P-52 | Platform 3 | Markup or scripts written with `document.write` load outside the policy; an open popover covers what the agent means to click; canvas text metrics reveal the host's fonts. Written text is parsed by the document's own parser, so written scripts are fetched like parsed ones (policy, guard, labels, recording); open popovers are laid out and painted, so actionability reports what they cover and views list them; canvas text uses the same bundled fonts in the sandbox and in-process, with host font discovery disabled. Residual: a popover that covers a target only partly may still let a click through at the target's centre, as in browsers. | low | mitigate | mitigated | crates/pageon/tests/platform3.rs::written_scripts_meet_the_origin_policy, ::an_agent_opens_a_popover_menu, ::the_checks_pass_in_process, ::the_checks_pass_caged; crates/pageon-layout/src/canvas_text.rs::tests |
| P-53 | Agent readiness audit | Page-authored text in the report (names, tool descriptions, errors) steers a coding agent fixing the site, or a terminal; the audit's extra loads (robots.txt, llms.txt, Markdown) leave the session's policy or identity. Every page string in the report is quoted with control characters escaped, and the report's own words are fixed; the extra loads are pages of the same caged session with the page's options and scripts off. Residual: a quoted instruction is still text a careless agent may follow, as in every view. | low | mitigate | mitigated | crates/pageon/tests/audit.rs::page_text_reaches_the_report_only_quoted, ::the_audit_runs_under_the_policy, ::a_well_made_page_scores_high_and_the_site_files_count |
| P-54 | Platform 4 | Links a script inserts load outside the policy; error events reveal another origin's script errors to the page; a page's AMD or CommonJS globals capture pageon's bundled streams code. Inserted links load through the realm's network client (policy, guard, labels, recording) and a refused one fires `error` and applies nothing; error events of other origins' scripts carry "Script error." only, as browsers mute them, while pageon's own record keeps the details; the streams bundle runs with its own `exports` and no `define`. Residual: a `crossorigin` script with CORS is muted too (browsers would unmute it). | low | mitigate | mitigated | crates/pageon/tests/platform4.rs::inserted_links_meet_the_origin_policy, ::errors_of_other_origins_are_muted, ::the_checks_pass_in_process, ::the_checks_pass_caged |
| P-55 | Blank frames | A script-inserted sandboxed iframe gets a same-origin realm. Without `allow-same-origin` it gets an opaque window with no document. Residual: none known. | low | mitigate | mitigated | crates/pageon/tests/platform4.rs::script_inserted_iframes_get_a_window |
| P-56 | Frames scripts create; reused layouts | Frames scripts create load outside the policy or a sandboxed one reaches its parent; a reused layout document keeps an earlier page state. Script-created frames load through the page loader (policy, guard, recording); a sandbox without `allow-same-origin` gives an opaque window with no document; a reused layout adopts a subtree only when the document's change log says it is unchanged. | low | mitigate | mitigated | crates/pageon/tests/platform4.rs::script_created_frames_load_under_the_policy, ::script_inserted_iframes_get_a_window, ::rules_left_out_come_back_when_classes_change; layout and screenshot suites |
| P-57 | Kept layouts, recordings, `pageon bench` | A kept layout tree keeps boxes, flags or styles of an earlier state, so the agent acts on what the page no longer shows; a styles-only pass answers a size; recordings keep scripts byte for byte, so a credential inside a script is stored; the bench cache is readable by others. Layouts after random changes are compared with fresh ones on every fixture; unchanged subtrees are adopted only when the change log is known; secret values are replaced in every body and credential parameters in documents, headers and URLs; the cache is the user's, recordings private, written through a temporary file | medium | mitigate | mitigated | crates/pageon-layout/tests/incremental.rs::incremental_layout_matches_a_fresh_one, ::reused_layout_matches_a_fresh_one_box_for_box_and_pixel_for_pixel; crates/pageon/tests/bench.rs |
| P-58 | Styles on pageon's document | A change the style log misses leaves computed styles stale; computed styles and layout disagree on a pseudo-class; a page grows the log without bound; a page times the shared parsed-sheet cache to learn what others loaded. Every mutation path logs (get_mut as a state change), incremental styling is checked against fresh styling after random changes, the native pseudo-classes are the ones layout rewrites to markers, the log collapses to one entry past 4,096, and pages see only the virtual clock | medium | mitigate | mitigated | crates/pageon-style/tests/incremental.rs::styles_from_the_change_log_equal_a_fresh_styling, ::a_grown_sheet_styles_as_one_sheet |
| P-59 | pageon's box tree and its caches | A cached layout or live collection outlives a change; a typed secret reaches box text, an attribute or a control's text and so pixels; a page nests elements deeply enough to overflow layout's stack; a shadow host inserted into its own shadow tree makes the flat tree a cycle; the box tree lays out differently from the engine it replaced. The tree is built through one redaction function (password values as bullets); building is iterative and nesting past a fixed depth is flattened; insertion checks host-including ancestry (`HierarchyRequestError`); every element's box on every fixture is pinned to the replaced engine's (`boxes.golden`); cached layouts and live collections are keyed by everything they were made from | medium | mitigate | mitigated | crates/pageon-layout/tests/boxes.rs::boxes_match_the_recorded_geometry; crates/pageon-layout/tests/incremental.rs |
| P-60 | WebMCP between documents and late tools | A frame lists or runs another origin's tools without consent, or reads the owner's error text; a replaced tool receives input meant for the old one; a page floods tool mail or calls `waitForToolsUntil` without end to stall the agent; a page-to-page call borrows the agent's `tool:` labels; `debugging` or `readOnlyHint` relaxes the guard; a third party takes a tool name through the legacy API. `getTools`/`Tool.execute` need the `tools` feature, the owner's `exposedTo` and the caller's `fromOrigins`, re-checked by id in the owner's realm on every call; only DOMException names cross; tool mail shares the page mailbox bound (1024) with overflow reported; waits end 5 s of virtual time after the call; only `Tab::call_tool` labels and records; names are unique across both APIs with engine provenance. | high | mitigate | mitigated | crates/pageon/tests/webmcp3.rs::documents_discover_and_execute_tools_with_consent, ::tool_mail_is_bounded, ::waits_after_actions_are_bounded, ::many_waits_in_one_task_stay_bounded, ::debugging_and_read_only_relax_nothing, ::tool_manager_tools_are_listed_with_provenance, ::tool_manager_tools_are_cdp_tools |
| P-61 | Canvas | A page takes the content process's memory with canvases, image bitmaps, clips and paths, which count outside the script heap; a drawing call with extreme numbers runs for minutes or panics, where the limit on script time does not reach; a canvas gives a page pixels of another origin or of host fonts. All pictures, layers and clips of a realm share 256 MiB, given back when an object is resized, closed or dropped; paths (2^20 parts) and saved states (2^14) are bounded; shapes pass the guard of P-62; image elements draw nothing, blobs are decoded in the cage; text uses the bundled fonts. | medium | mitigate | mitigated | crates/pageon-js/tests/canvas.rs::no_drawing_call_takes_long_or_panics, ::counts_a_page_chooses_are_bounded, ::pictures_share_one_limit_and_give_their_memory_back; crates/pageon/tests/script_semantics.rs::drawings_have_the_pixels_of_chromium |
| P-62 | Pictures of a page | Boxes, borders, decorations, transforms or SVGs with extreme sizes make a screenshot run without end, panic, or take the machine's memory; SVG clip paths, masks and markers that use each other multiply without end; a content process that is busy painting outlives its browser. Every shape and paint passes one guard in 64 bit: what is far from the picture is cut off, curves are lines only as fine as the picture shows, repeated tiles start near it, and a line of more than 50,000 dashes, dots or waves is solid; an SVG is counted with its references before it is parsed; its layers, filters and tiles share 256 MiB and 2,000,000 nodes for a picture, and what is left out is in the notes; a content process waits for the hang-up of its browser on a thread of its own. | medium | mitigate | mitigated | crates/pageon/tests/paint.rs::no_size_a_page_chooses_costs_the_picture; crates/pageon-layout/src/svg.rs::tests::random_svgs_never_panic, ::costly_svgs_end_soon_and_are_counted; crates/pageon-layout/src/svg_size.rs::tests::what_never_ends_is_found_first; crates/pageon/tests/sandbox.rs::a_busy_content_process_ends_with_its_browser |
| P-63 | Several steps in one call (`browser_act`) | One decision covers writes nobody looked at; steps written for one page act on the next; a page with an endless timer holds the agent while an expectation waits; an outcome repeats a credential from a failed address. Each step passes the policy, the guard and the approver by itself; a refused request, an invalid form or a new document ends the run; all steps are read before the first runs, at most 16 with 60 s of waits; expectations wait at most 5 s of page time; failed requests are named without their query. | high | mitigate | mitigated | crates/pageon/tests/view2.rs::a_refused_step_ends_the_run, ::a_run_ends_where_the_next_step_was_not_meant_to_go, ::an_expectation_takes_the_time_it_needs; crates/pageon/tests/mcp_approve.rs::a_run_goes_on_after_the_approval |
| P-64 | Long pages in parts, and lines that pageon adds | A secret is cut between two parts and escapes redaction; page text poses as `@more`, `@writes` or `@end`; a part leaves out a line in silence; the line about writes disagrees with the policy or lists the operator's sites; a takeover stays open for a client that has gone. Secrets are replaced before the text is cut; such lines of a page are escaped; each part ends where the next begins; the line comes from the policy and speaks of the site at hand; the connection is watched during a takeover. | high | mitigate | mitigated | crates/pageon/tests/secrets.rs::no_part_of_a_long_page_holds_half_a_secret; crates/pageon/tests/left_out.rs::page_text_cannot_write_the_marks, ::a_long_page_is_read_to_its_end; crates/pageon/tests/sessions.rs::the_first_view_says_where_nothing_may_be_written; crates/pageon/tests/mcp.rs::a_takeover_ends_with_its_client |

### Open variants

- **P-02**
  - With an `http://`, `https://` or `socks5h://` proxy, also from `HTTP(S)_PROXY`, the proxy
    resolves names and the DNS check is skipped. With `socks5://` pageon resolves and checks them.
  - Direct HTTP connections filter the resolved addresses. A connector test checks
    that a private DNS refusal reaches the caller as a policy error.
- **P-03** In sessions that offer lookahead the content process may fork. pageon sets no process
  limit, and a memory limit only when a Linux host requires one (`SandboxOptions::run_memory`).
- **P-04** The content process still names the origin a secret is typed into (egress bounds
  where it can go), states each request's SameSite context (a lie sends a cookie cross-site,
  never reveals it), and holds the script-visible cookies.
- **P-05**
  - Config allows live GET, HEAD, OPTIONS and QUERY by default. These requests can expose data.
  - A `POST` of at most 256 KiB counts as a read when it only asks: JSON GraphQL requests whose
    documents hold `query` operations and fragments only, and the search calls of Algolia (its
    domains), Meilisearch, Typesense, Elasticsearch and OpenSearch (by path, on any host, in JSON).
    A server that changes something on such a request is reached without approval.
  - Live writes require both a granted destination and a guard or approver decision. Exception: a
    page's own write to any public address leaves while the agent has not acted on the page's site
    and the sending frame's, unless the session carries secrets, passkeys or imported state, or is
    a crawl. With a loopback or private-network grant it leaves only for the site of the page and
    of the sending document. An act marks every site loaded until then. The broker keeps this
    record. Guards and approvers see these writes as `background`.
    A raw Env or directly constructed Policy remains the embedder's responsibility.
  - The broker associates command guard replies with a fresh random integer, consumes each reply once and limits it to 8,192 bytes. A synchronous approval applies only to the borrowed request.
  - Receipts retain at most 64 summaries and 32 write decisions each. They exclude request strings and treat lost replies and overflow as uncertain. IDs confer no authority. See `tests/verify.rs` and `src/receipt.rs`.
  - The terminal approval prompt shows no body or cause. It waits as long as the command may run.
  - Approvals are not recorded.
- **P-06**
  - Header values are checked raw only.
  - Bodies over 1 MiB are not decoded.
  - Transformed values (split, reversed, hex, XOR, compressed, case-changed) are not
    recognised; only origin sets stop them.
  - A script on the bound origin can send the secret onwards.
  - A secret can be typed into any editable field of its origin, not only credential fields.
- **P-07**
  - Redaction is exact-substring:
    - transformed echoes pass;
    - a part of a secret that a page cuts out and echoes passes.
  - The broker relays the content process's protocol output unchecked.
- **P-08** Recordings keep base64 bodies, URL-encoded secrets and passwords typed without
  `secret://` (`HttpOnly` cookie values are redacted).
- **P-09**
  - Outcome URLs, download names, error messages, popup URLs, image notes and WebMCP schema
    words are quoted and capped. Messages an action showed briefly are quoted as page data, at
    most three.
  - The view header holds facts a page can influence: structured data types (`data:`), the address
    of the site's search (`search:`, same site only) and the sites of refused requests (`held:`,
    registrable domains, at most three named).
  - Content nested deeper than 400 levels is left out of the ax view without a note.
  - Tool lines and image notes are outside the token budget.
- **P-10**
  - Masking is off unless requested.
  - It ignores effective opacity, transforms, `-webkit-text-fill-color` and text inside images.
- **P-11** The endpoint's per-run secret is in the URL printed on stderr (WebSocket, or
  `pageon mcp --http`): a local
  process that can read the operator's terminal or process output, or reach `/json/*` when
  `--discovery` is on, can still connect. Such a client can also register init scripts; they
  run only in that endpoint's pages, end with them, and are never recorded or replayed.
- **P-13**
  - Offline previews hold writes and cannot fall back to the network. A host that
    enables live reads accepts that even a GET may change a site.
  - Branch work expires after 10 s. Failure to acknowledge cancellation within the
    remaining command budget and 250 ms cleanup allowance ends the sandbox.
  - The sandbox receipt does not mention fork.
- **P-14**
  - A tampered recording can make `replay` loop without bound.
- **P-15**
  - By default every request a page makes is signed; origin sets bound this.
- **P-16**
  - Refusal markers in a `200` body raise false refusals.
- **P-17**
  - The registering script is read from the mutable `src` attribute, and stays attributed
    during microtasks.
  - `allow="tools"` ignores its allowlist and survives redirects.
  - Workflow tool steps are not pinned to the tool's provenance.
  - Requests a consequential tool starts after its call returns lose their labels.
  - Tools are not capped in number or in the budget.
- **P-18**
  - Requests started by page timers carry the agent's cause.
  - Many first contacts can each wait the full 10 s timeout.
- **P-19**
  - A later import map can redirect specifiers already resolved.
  - Cross-origin module CORS and mixed-content script refusals have no tests.
- **P-20**
  - Debug builds need a main thread's stack (8 MiB) for the parser's 512 levels; release
    builds run them on 2 MiB threads.
  - Tabs and previews share 10,000 attempts and 256 MiB of application payload.
    Live HTTP chunks, local files and realtime data count before copying into application buffers.
    Local reads check the opened handle and actual bytes. Unix opens use nonblocking
    mode so a FIFO cannot wait for a writer. Regular filesystem operations may still stall.
    Readers pause at eight queued events. WebSocket socket counters include control
    traffic and read-ahead. They do not enforce a transport limit. Recheck the budget
    after approval.
    Framing, buffered transport bytes and aggregate
    process memory remain separate concerns. Encoded recording files stop at 64 MiB.
  - Only the Rust host receives sandbox control handles. They hold a weak child
    reference. Cancellation latches before run teardown. A returning guard cannot
    release a write after cancellation. A dispatched write remains uncertain.
    The terminal report contains only broker counters and enums. A later call
    cannot replace the original command’s write uncertainty.
    Only the triggering tool call receives the stop snapshot. Its fixed error
    replaces partial output. Receipt lookups retain their own dispatch scope.
    An explicit request ceiling requires sandbox enforcement at startup.
    Socket registration and session stop use the same lock. Stopping a session
    shuts down registered WebSockets and wakes parked relays without polling.
    A blocked inline callback can still delay broker cleanup.
  - The command deadline covers IPC, DNS waits, HTTP and built-in approvals.
    Rust host guard and approval channels have a one-slot queue and a separate reply path per
    effect. A disconnected UI, timeout or full queue refuses the request. The host
    must discard stale prompts and close its own UI.
    Abandoned OS lookups can occupy all 32 process slots. New lookups then fail closed. Synchronous host
    callbacks and some stream operations can outlast it. A guard process leaving its
    process group needs independent supervision.

### Harness responsibilities

- **P-24** Do not `exec` model output on the host. `PageonEnv` parses actions; other harnesses
  should do the same.
- **P-05, P-09** Configure origin sets for every task that matters, and an approver or a guard
  for writes. Treat everything pageon returns from a page as untrusted, quoted or not.
- **P-08** Treat recordings and state files as secrets: store them privately and do not share
  them.
- **P-11** Keep the printed `ws://` URL private (it is the endpoint's secret); turn on
  `--discovery` only on a host without untrusted local users, and never use
  `--allow-origin '*'`.
- **P-03** Use `--no-sandbox` only with pages you trust; it runs them with your rights.
- **P-01** In code, leave `LoadOptions::allow_files` off when an agent chooses the URLs;
  `for_target` turns it on for a file you name. `PageonEnv` allows them by
  default because MiniWoB's tasks are local files; pass `allow_files=False` for web tasks.

Report a suspected vulnerability privately as described in [SECURITY.md](https://github.com/hupe1980/pageon/blob/main/SECURITY.md).
