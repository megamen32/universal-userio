# Connector unification rollout

The staged dates across all runtime domains are indexed in the [Rust migration roadmap](rust-migration-roadmap.md). The existing dated code markers, not a separate reminder process, enforce retirement.

Living plan, 2026-12-15. Owner-approved direction; all steps pending unless
marked otherwise. Authority for product boundaries, account ownership and
contact policy: [communications architecture](../docs/COMMUNICATIONS-ARCHITECTURE.md).
No deployment or production account operation is authorized by this plan.

## 2026-12-29: one reusable MCP facade

Implement the [normative facade architecture](../docs/COMMUNICATIONS-ARCHITECTURE.md#one-reusable-mcp-facade-target)
over the existing [HTTP/JSON contract](../docs/connector-contract-v1.md).
A single implementation supports deployment with one provider or several;
different providers advertise subsets of common semantic operations.
Registration must not require provider code in facade/core dispatch. A
capability is not a grant: preserve exact account authorization, request ID,
authoritative readback and structured refusal; no duplicate provider session.

Acceptance before retirement: use a synthetic provider with no changes
to the facade to demonstrate single-provider and multi-provider discovery,
dispatch and permissions; include differing capability sets, conflicting
routes, wrong account/chat and lost-ACK readback without a second effect.
For ChatGPT, audit old CDP/Web consumers and use the thin Herder-backed
contract path or retire unused legacy runtime after verified migration and
rollback. Existing deadline markers retain their original force. This
target does not claim the reusable facade has shipped.

## 2026-12-29: mandatory legacy-routing removal dates

The owner's requirement is to retire actual bypasses of the common account
connector interface, not to delete a particular implementation language.
Existing source REMOVE_AFTER markers are hard deadlines: the current test
and image build fail **after** the marked day. A missing replacement is work
to complete by that day, not a reason to postpone the marker. No working
implementation is deleted by this tracking change.

| Deadline | Existing bypass to remove | Required replacement and acceptance |
|---|---|---|
| 2027-01-10 | connector_draft.prepare: temporary synthetic SMS and ChatGPT account registries | Persist the owned default SMS device and each ChatGPT session as explicit account bindings; migrate existing conversation ownership without crossing tenants or silently choosing another account. Approval selects declared reply capability; retained stable original request ID supports authoritative read-only status after lost ACK. Existing default and account-scoped fixtures pass; ambiguous or missing binding refuses before submission. |
| 2027-01-17 | local_draft_connector.PreparedReplyConnector / prepare_local, ad-hoc connector_draft_defaults registry | Register actual local/remote providers on account enrollment/startup with declared capabilities. Same draft approval, source identity, reply anchor, attachment and scheduling fences; existing relay/Telegram/WhatsApp/generic route behavior remains through an owned connector binding. No lambda wrapping unregistered outbox calls at approval. Lost ACK recovers from native receipt without a second effect; typed pre-submit refusal permits only authorized retry. |
| 2027-01-17 | ConnectorRegistry.select_local_messenger, select_local_history, select_legacy_history | Register owned action and live-history capabilities under the same account registry; remove direct/injected provider action fallback and compatibility history wrapper. Keep exact account/peer/message/thread and projection semantics, permissions, cursors and native counter-read. Cross-account and stale source tests refuse, legacy and registered routes no longer coexist. |
| 2027-01-24 | UnifiedChannels provider-name _types, adapter dispatch and provider-specific attachment-index/download branch | HTTP, stdio MCP and scoped credentials resolve account capabilities via the same registry. Prove list/read/send/download parity including all supported media indices/limits, deny out-of-scope account access, preserve stored read/search and projections; register a new test connector without editing core dispatch. Provider-specific protocol wrappers may remain as registered adapters. |

Removal requires the corresponding synthetic boundary tests and a green
integrated CI before publication. Verify account-owned route parity and
rollback through the existing authorized rollout process, never by real test
messages or telephone calls. If the replacement does not exist yet, implement
it under the common contract before the deadline. The existing semantic-index
migration deadline is separate and unchanged. Do not mark canonical
connector factories, native provider adapters, pure projections, internal
SQLite storage, or already account-registered operations merely for being
Python.

## 2026-12-26: account routing and web uploads

The registered draft path selects one connector before submission. Built-in
bindings and receipt mirrors live in `connector_bindings.py`. Dion uses its
reply connector and a partial first-page history adapter. Local WhatsApp,
Telegram and generic outboxes execute through the registry with the original
attempt identity. `tests/test_connector_unified_routes.py` exercises an unseen
provider through HTTP file upload, send, media, schedule, replay and refusal.
The web picker follows the account's capabilities and retains the source ID.
These checks use isolated accounts. Production rollout is tracked separately.

## Historical evidence and remaining core routes
Inventory baseline: feature tip `d8b34f23` (descendant of `cb722611`). This is
branch evidence, not a claim that these changes are on main, installed, or live.
The cited results use offline synthetic fixtures, not real provider proof.
- The account registry retains both `max-reply` and `dion-history` factories.
  Dion's registered history refresh is first-page only; its external MCP test
  uses a synthetic transport. MAX reply retains its default factory. See
  `tests/test_dion_history_connector.py` and `tests/test_messenger_max.py`.
- Telegram's Rust fixture covers scoped stored/native reads, media and passive
  incoming gap handling. Production activation remains unwired or unvalidated;
  a real provider poll and live update checkpoint/recovery remain pending.
  Keep the existing runtime and account ownership intact.
- `service.py:UserIOService.approve` claims a draft, while
  `service.py:UserIOService._prepare_claimed_draft` calls
  `connector_draft.py:prepare` first. Explicit account registrations therefore
  win, including a refusal or missing capability; they must not fall through.
  Default local reply factories now cover MAX, Matrix, VK, Yandex, Gmail,
  ChatGPT and SMS. Their provider implementation remains adapter code, not
  evidence that every variant or action is generic. Local Telegram text still
  has provider-specific preparation and anchor/slot selection in core; its
  already-prepared effect is passed through `TelegramApprovedConnector` and a
  reply-capability registry. This is not full provider-independent selection.
- Remaining approved-draft direct branches at this tip:
  `service.py:UserIOService._prepare_claimed_draft` calls
  `dion_chat.py:prepare_dion_reply` for an unregistered Dion account, directly
  selects `whatsapp_outbox.send` for an unregistered WhatsApp route, and has a
  generic legacy `_outbox.send_reply` fallback. Existing registrations are
  selected first. An explicit `dion-reply` binding exists; this is not a
  default factory for unregistered Dion. The named source guards also remain
  in core even when they now refuse an unavailable connector.
- **Next priority: attachment/action boundary.** The user-facing
  `http_api.py:handler` `/v1/conversations/<id>/send` upload branch calls
  `messenger.py:Messenger.propose` and `Messenger.approve` for Telegram files;
  `Messenger.approve` calls `Messenger._provider` and `provider.execute` after
  source/hash/claim checks. `_provider` still selects Telegram, MAX, Dion and
  VK implementations by provider for unregistered accounts. Trace a synthetic
  file from the real HTTP consumer through immutable upload, source and
  capability checks, explicit refusal and unknown/restart; migrate only the
  actually supported account/operation without sending a real file. Keep VK
  and MAX draft upload snapshots (`service.py:prepare_manual_message`,
  `store.py:draft_attachment_snapshot`, `connector_draft.py:prepare`) intact.
  Registered Messenger connectors are a separate path; neither draft-text
  evidence nor a `reply` capability grants file permission.
- Draft reconciliation remains provider-specific, not a generic connector
  capability: `service.py:UserIOService._reconcile_draft_delivery_once` uses
  the Telegram outbox attempt journal and, where requested, its separately
  fenced history fallback; other allowed sources call
  `provider_readback.py:original_provider_receipt`. That function implements
  narrow original-operation evidence for Matrix transaction, VK random ID,
  Yandex payload ID, MAX client ID, Gmail sent copy, SMS callback, personal
  WhatsApp journal and unscoped CDP ChatGPT only. ChatGPT account-scoped
  `chatgpt:<slug>` and Dion are outside that non-Telegram allowlist at this tip;
  unsupported/missing evidence is not proof of delivery or non-delivery.
  History absence never authorizes replay. Do not describe SMTP acceptance,
  SMS callback or page observation as recipient delivery confirmation.
- Consumer evidence at this tip: `tests/test_telegram_runtime_connector_external.py`
  exercises the real HTTP MCP runtime with an explicit loopback connector,
  refusal and unknown across restart; `tests/test_telegram_dispatch_registry_external.py`
  uses an HTTP fixture around `json_rpc_response` for legacy dispatch, not the
  full runtime. The accepted Telegram feature ran 74 offline tests including
  `tests/test_http_api_telegram_attachments.py` and five feature CI workflows.
  Other synthetic MCP controls are `tests/test_matrix_connector_reply_external.py`,
  `tests/test_vk_reply_external.py`, `tests/test_yandex_reply_external.py`,
  `tests/test_gmail_reply_connector_external.py`,
  `tests/test_chatgpt_reply_connector_external.py`, and
  `tests/test_sms_reply_connector_external.py`. They do not prove live service.

## Contract and evidence baseline
- Stored Messenger `history` is now a v1 read capability on the Matrix stored connector, with account-scoped pagination and existing offline fallback for unregistered accounts. Synthetic public-MCP startup exercises both a language-neutral HTTP peer and the real local store. Live provider refresh and other Matrix messaging operations remain separate work.
- Matrix stored history: an opt-in trusted in-process `channels.read` registration uses the existing Matrix adapter and the same v1 envelope/selection path. Synthetic public-MCP startup, account and room denial, conflicting bindings, offline fallback and shutdown are tested; deployment, live accounts, messaging writes and RTC remain unverified and out of scope.
- Matrix plain-text draft reply: the explicit `matrix-reply` local binding uses the existing Matrix sender and preserves its transaction identity for delivery readback; existing `matrix` bindings remain read-only. Public MCP fixture proof covers approval, receipt, scope, duplicate submission, unknown-outcome claim retention and exact provider-history reconciliation. Anchored/threaded replies, attachments and encrypted rooms are refused; live delivery remains unverified.

- Draft-send migration is active: retain the existing `service.approve` claim,
  snapshot, routing and reconciliation; only terminal dispatch uses the shared
  trusted account registry and the existing `reply` operation. Messenger
  `OPERATIONS` / `READ_OPERATIONS` in `src/universal_userio/messenger.py` and
  `MESSENGER_SPECS` in `src/universal_userio/mcp_catalog.py` are canonical;
  do not add a parallel provider operation catalog. Draft attachments require
  an approval-bound snapshot before connector dispatch; proof and rollout remain
  pending until the integrated synthetic tests and provider parity pass.

- Rust is the target runtime language, functional where practical, with pure
  transformations separated from I/O. Migrate incrementally, not by bulk rewrite.
  The interface is language-neutral, not a Rust ABI or Python import requirement.
  New text files in any language warn above 400 lines and fail above 600;
  lightweight Python complexity checks are advisory only. CI landed on main
  2026-12-15; existing files are not bulk-rewritten.
- Existing contract: `src/userio_adapter_sdk/__init__.py` declares DTOs, ports,
  capabilities and errors; `omnichannel.py` registers account bindings and
  gates operations. It is currently a Python in-process interface, not a
  cross-language wire contract. Reuse its semantics and existing HTTP/JSON
  bridges where adequate; choose the smallest existing protocol that supports
  discovery, versioning, errors, streaming/media and account-scoped operations.
  **Owner decision, 2026-12-15:** start with versioned HTTP/JSON capability
  discovery and account-scoped `channels.read` execution; the same semantics
  apply locally. The contract worker owns the upcoming canonical schema at
  `docs/connector-contract-v1.md`.
  Do not duplicate that schema here.
  Trusted local registration determines endpoints and account authority; ACL
  runs before dispatch, and discovery grants no privileges. Keep existing
  public read parameters and limits in core; ordinary stored reads work offline.
  Additional operations, media and streaming are later contract milestones.
- Core account records and user permissions are authoritative; adapter
  capabilities describe implementation support, account readiness and user
  policy narrow it. `src/universal_userio/mcp_catalog.py`,
  `mcp_dispatch.py`, `service.py` and `scoped_permissions.py` enforce different
  layers; preserve all of them. Neither a registered binding nor a successful
  health response implies authorization or an operational account.
- `src/universal_userio/adapters.py:UnifiedChannels` is a four-operation
  registry but explicitly maps providers and special-cases download and ChatGPT.
  `http_api.py` has provider-specific account/credential routing;
  `contact_keys.py`, `same_channel_reply.py`, `scoped_permissions.py` and
  `call_audio.py` contain provider-aware business branches. MCP dispatch uses
  `UnifiedChannels`; trace each business operation through MCP before declaring
  it generic. Provider-specific authentication and protocol details belong in
  adapters, not capability-based core selection.
- Evidence: `tests/test_channels_core.py`, `tests/test_channels_whatsapp.py`,
  `tests/test_mcp_surface.py`, `tests/test_same_channel_reply_contract.py` and
  provider-specific tests. They do not prove a language-neutral external
  consumer, full MCP parity, or a live cutover. Add a failing external synthetic
  consumer black-box test first for runtime changes; make the identical test
  pass, then run targeted regression tests. No prose tests are required.

## Connector inventory and independent work boundaries

Repository support is not proof of installation or enabled accounts. The
canonical inventory identifies `/home/roomhacker/agents-projects/universal-userio`
as source and `/opt/universal-userio` as installed runtime. Deployment also
includes Compose, ingress services and per-connector sidecars under `deploy/`;
verify actual host, installed version and per-account readiness before cutover.
Never inspect or copy credentials, sessions, private messages or phone numbers.

| Connector / role | Existing evidence and boundary | Migration |
| --- | --- | --- |
| WhatsApp | Python `channels/whatsapp.py` HTTP client and channel; Node `deploy/whatsapp-bridge/` and `deploy/whatsapp-qr-connector/`; synthetic fixtures and `tests/test_channels_whatsapp.py`. | **First cross-language proof:** reuse the existing Node bridge and Python adapter with synthetic fixture, then replace one side with Rust against the agreed neutral contract. No login, network to provider or real sends. Retire old bridge only after account parity and rollback. |
| Telegram | Python `channels/telegram*.py`, `adapters.py`, Node `deploy/telegram-qr-connector/`; installed `/opt/userio-telegram-qr/package.json` declares GramJS. Dot recovery files are present in published main. | OpenTele2 on grammers in Rust; preserve dot recovery and prove complete account-specific parity before retiring GramJS. Never duplicate live session ownership. Official-source gate applies to every Telegram feature. |

| Matrix | Python `channels/matrix.py`, `matrix_ingress.py`, `matrix_calls.py` and RTC workers. | Move messaging and RTC independently behind capability contract; verify account/room consent and RTC provisioning. |
| SMS / cellular | Python `channels/sms.py`, `sms_gateway.py`, `sms_ingress.py`; phone/SIP provisioning in `deploy/` and `docs/PHONE-CONNECT.md`. | Separate SMS from cellular voice capabilities; preserve device/transport ownership and receipt semantics. |
| Email / Gmail / Yandex | Python `channels/email.py`, `gmail.py`, `adapters.py` mail/Yandex wrappers and ingress; existing Himalaya Gmail integration. | Migrate each actual account transport and attachment/receipt behavior; keep aliases separate from account identity. |
| VK / MAX | Python `channels/vk*.py`, `channels/max*.py`, `adapters.py`, corresponding ingress and tests. | Independent provider adapters; preserve separate personal/community VK and MAX account capabilities. |
| Dion / Telemost | `adapters.py:DionChannelAdapter`, `internal/dioncall/`, `tools/dion-call-helper/` (Go); `docs/telemost.md` and meeting runtime. | Separate messaging, meeting join/record and voice capabilities; migrate Go runtime incrementally, not as an assumed generic call. |
| ChatGPT web | `adapters.py:ChatGPTCDPChannelAdapter` and `ChatGPTWebChannelAdapter`. | Browser/CDP account adapter only where supported; preserve explicit account isolation and distinguish it from messaging providers. |
| Webhook ingress | `account_connections.py` registers `webhook`; `docs/incoming-webhooks.md` documents ingress. | Inventory its actual supported read/event operations separately; bring applicable capabilities onto the contract without treating ingress as a complete chat provider. |

The Rust enrollment slice has an unwired in-memory account-bound challenge,
candidate ownership, private same-client identity verification and guarded
publication. Synthetic verifier responses and disposable publication are separate
offline proofs, not real authentication. First-user enrollment still needs the
user-authorized challenge exchange on that same candidate; the challenge alone is
not authentication. Default startup remains offline stored-read. Draft and reaction
fixtures do not establish concrete-client write or delivery reconciliation; keep
GramJS and rollback intact until live account-specific readiness is proven.

`account_onboarding.py` also names IMAP, mail and email aliases, VK personal
and community variants, and phone/calls aliases; cover each actual transport,
not just each displayed name. This inventory covers providers named by the
onboarding registry, account connections, `UnifiedChannels`, and the separate
Telemost meeting implementation as of the baseline; recheck those registries
when adding a provider.

For **repository support**, run each provider's synthetic adapter and MCP
contract tests and record the precise operations and evidence. Separately, for
**installed support**, inspect the deployment manifest and installed version on
the owning host, then use an isolated synthetic endpoint to test capability
discovery and the common consumer path without contacting real accounts. Record
unsupported, uninstalled and unverified distinctly. Neither source code nor an
installed package alone proves an enabled or working production account.

Other integrations are not implicitly connectors: Notice Place owns contact
policy; Voice/AgentCall is internal media implementation. Asterisk and GSM2SIP
are cellular transport components. Verify installed services on their actual
host rather than inferring fleet installation from one machine's unit list.

## Milestones (each work item at most one hour)

All estimates are work slices, not calendar deadlines; split further when an
unknown exceeds an hour. Status/date and proof are updated on completion.

1. **Evidence:** the version-one contract exists at the path linked above;
   later operations and receipt semantics require their own contract slices.
2. **Pending, 45 min:** write failing external synthetic consumer test for
   discovery, one supported operation, one unsupported operation, account
   isolation, and unchanged unknown-delivery semantics. No real accounts.
3. **Active 2026-12-15, 60 min:** make the same test pass with WhatsApp synthetic Node
   bridge and a Rust consumer or adapter; prove the real MCP business path uses
   the common contract, not provider ifs. Preserve existing behavior.
4. **Pending, 60 min each:** inventory and migrate each row above in independent
   account/capability-sized slices, covering list/read, send, files, identity,
   inbound events, meetings and voice only where actually supported. Each slice
   starts with its failing external black-box test and removes its corresponding
   core branch after parity; do not mark unsupported capabilities as implemented.
5. **Pending, 60 min each:** Telegram OpenTele2/grammers slices must independently
   prove onboarding, history, delivery reconciliation, media, dot recovery and
   existing permitted call paths. Before each Telegram behavior claim consult
   TDLib TL schema, official Android and Web K/Desktop source, and the installed
   library layer. If an authoritative source or feasibility evidence is missing,
   stop that slice rather than guess.
6. **Pending, 30 min per account:** independently verify installed version,
   readiness, permissions, active calls and rollback; quiesce the old owner,
   switch one account atomically, verify consumer readback and receipts, and
   roll back to the old owner on failure. Never run two owners for one account;
   reconcile unknown outcomes before retry. Production cutover requires separate
   authorization and a documented safe procedure.
7. **Pending, 30 min per old path:** only after every relevant account has proven
   parity and rollback, remove obsolete provider branches, adapters, processes
   and GramJS; retain evidence and restore instructions until retirement is
   explicitly approved. No old runtime is removed on synthetic proof alone.

Voice tests use only separate test Matrix bots in an isolated test room, after
verifying both account references, room and absence of phone fallback. Never
call or notify a human, use a personal Matrix account, or use PSTN/GSM/SIP for
testing. A real user-facing deployment proof is a later separately authorized
step, not part of this documentation assignment.

## Status 2026-12-17: Telegram inbound is account-scoped (3b427bed, 648de14d, f6fb1f0b)

Production inbound was never wired: the core had no `USERIO_INBOUND_CONNECTORS`
and the connectors no binding. The only consumer was bound to one peer and one
conversation and accepted a batch holding exactly one `NewMessage` with no users
or chats, so it could not carry real traffic. That single-room limit was an
implementation restriction, not Telegram or async behaviour.

Now an account binding (`account_ref`, `port`, `token_file`) feeds the standard
grammers `UpdatesReceiver` with catch-up: baseline state on a converted session,
one read-only dialogs pass to warm cached access hashes, gap recovery, arbitrary
batches, and update state saved only after the whole batch reached the core.
Stream errors and failed deliveries wait the shared budget (ten minutes of
one-second retries) instead of spending supervisor restarts. The core creates
account-scoped conversations for previously unknown peers.
The single-room binding remains for the offline fixtures.

Live proof after the first replacement: 03:08:57 MSK the first real inbound
(SmartWindows alert) was stored in its canonical conversation, state persisted
(`update_state` pts 4024509), dialogs warmed 1211 and 118 cached peers.

Deployment notes for the next release:

- The first replacement (03:02 MSK) lost the core for about one minute: the new
  container's WhatsApp worker was silent for ~50 s, then failed `EADDRINUSE` on
  18096 four times (owner not identified) and the supervisor's five-start limit
  stopped the backend. `docker start userio-backend` recovered it at 03:05:07.
  The second replacement (03:56) was clean. Always watch the first two minutes
  after `replace-backend` and keep the container restarted if it exits.
- `assert_idle()` refuses with `process_identity` because of unrelated
  containers on the Asterisk hosts (a restarting `mailserver` on server-44 and
  `matrix-synapse` processes without a readable `/proc` on server-88). Both
  replacements used a documented bypass with direct call-safety checks (0
  channels, 0 calls). The guard belongs to the release-idle-guard owner.
- Updated 2026-12-17: the host `userio-backend-watchdog.timer` checks both
  authenticated Rust connector capability endpoints every 90 s and targets
  only the failed connector for Telegram-only repair. Its recovery notices use
  the current Notice Place endpoint; the normal systemd run returned healthy.
- Two connector owners starting together raced for the admission mutex and one
  exited with `ownership unavailable`; f6fb1f0b waits up to two seconds for it.

Update 2026-12-17: release d3d61b75 projects incoming media, service messages
and resolved chat labels, and creates conversations for unknown peers. Both
Rust accounts use the configured connector download policy. A real previously
stored photo was read through both messenger media and channel download without
sending a message; incoming messages continued and all 13 workers started.
After the release, a naturally received photo was also downloaded through
messenger media with its complete recorded size and no provider read ACK.
The guarded replacement passed without bypass. An earlier attempt rolled back
when TCP TIME_WAIT outlasted the stop timeout; the release script now waits up
to 90 seconds.

Update 2026-12-17 (later): direct chats send correctly (peer resolution for
non-channel peers) and Telegram short send receipts are recognized, so a live
round trip between the two owner accounts delivered one message with a real
provider receipt and read it back on the receiving account.

Uncertain sends are now resolved by readback instead of resting forever:
the account-scoped connector's fresh native history is the authority, an exact
outgoing match assigns the transaction (`telegram-history:<message id>`), and a
complete scan without any exact-text candidate proves non-submission, so the
fresh claim is released for an explicit retry. Claims older than six hours are
never resent, and only open claims with a different payload count as
competing. Two live uncertain claims of one QA text were closed this way, each
with the same native receipt and exactly one delivered copy.
