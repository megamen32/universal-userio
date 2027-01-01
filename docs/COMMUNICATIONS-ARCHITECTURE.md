# Communications ownership: UserIO and Notice Place

Authoritative product-boundary contract, clarified by the owner on 2026-10-20.
This document defines responsibility, not a claim that every account or deployed
adapter supports every operation. Read installed API/MCP schemas and capabilities
before use. Existing consent, account scope and delivery safeguards still apply.

## Two products, not a collection of competing callers

Each product must remain independently installable and usable for its own
baseline capabilities. Integrations add capabilities; they must not remove a
product's standalone paths or make another product mandatory. When an optional
integration is unavailable, preserve the existing independent fallback.

**UserIO is the universal communications gateway.** It owns connected accounts,
chats, messages, attachments, history, incoming/outgoing provider operations,
calls, meetings and their media/events through one authenticated API/MCP surface.
Channel-specific adapters implement transport, not independent user-facing products.

**Notice Place is the notification and human-decision application.** It owns
agent questions, incident/escalation policy, recipient preferences, contact hours,
choice of an eligible channel, deduplication and the canonical answer to a request.
Its API/MCP is the agent-facing entry point for operator notification/question
calls. It delegates actual communications to the authorized UserIO transport.
Notice Place must not grow a second account store or telephony/messenger stack.

```text
Agent or application
  -> Notice Place API / MCP       question, notification, escalation, contact policy
  -> UserIO API / transport      authorized account, provider operation, call/media events
     |-- Telegram               messages and supported Telegram voice calls
     |-- Matrix / MatrixRTC     rooms, messages and supported Matrix voice calls
     |-- Telemost               Yandex chats and supported meeting participation/recording
     |-- Cellular / SIM         configured SIP + GSM2SIP/Android bridge
     `-- Other channel adapters email, SMS, MAX, VK, WhatsApp, ...
```

Ordinary reading and messaging clients continue to use UserIO API/MCP directly.
A low-level UserIO call capability does not authorize an agent to bypass Notice
Place's operator-contact policy. Neither layer may infer a new recipient, widen
account access or retry an uncertain external action under a new identifier.

## One reusable MCP facade (target)

Owner-approved direction, 2026-12-29. Implement one reusable MCP facade over
the existing language-neutral [HTTP/JSON connector contract](connector-contract-v1.md).
A deployment can configure an instance for exactly one provider, or for
multiple providers and their owned accounts; both use the same implementation.
The standalone connector MCP and UserIO aggregation must not require separate
provider-specific gateway code, duplicate business logic, or a second owner
of a live provider session.

The facade translates generic MCP discovery/calls/results into the shared
semantic operations and structured errors at the connector boundary. Providers
advertise different capability subsets and implement their native transports
behind that boundary, converging on common operation meanings rather than
forcing unsupported operations to exist. Adding a conforming provider should
require configuration/registration and conformance tests, not a new MCP
implementation or provider branch in gateway dispatch.

Support is not permission. Before dispatch, verify the authenticated
principal, exact owned account, chat/peer where applicable and operation
authorization, including approval/contact policy where required. Discovery
never grants write rights or accepts client-supplied connector URLs. Preserve
the same original request identity and authoritative operation readback through
HTTP, MCP and provider receipts. A matching receipt or proven pre-effect
refusal can resolve a lost acknowledgement; absence of evidence is not
authorization for a different route, account, session or repeated effect.

Agent Herder now owns most ChatGPT execution. Inventory remaining legacy
CDP/Web consumers and their ownership before retiring them; where still
needed, prefer a thin Herder-backed connector using the same contract over a
duplicate full ChatGPT runtime. Demonstrate replacement parity, user
migration and rollback before disabling an existing route.

This is a target architecture, not a claim that standalone facade instances,
all provider capabilities or the ChatGPT migration are already deployed.
Existing UserIO API/MCP and installed connector capabilities remain the
authority for current use. No additional listener, account, credential,
deployment or real-message test is authorized by this decision.

## Components below the product boundary

| Name | Responsibility | Not its responsibility |
| --- | --- | --- |
| UserIO backend | Account authorization, capabilities, normalized history, durable provider-operation receipts, API/MCP | Deciding that an unresolved agent task permits calling a person |
| UserIO Voice | Internal execution of supported audio/RTC operations, speech and media processing | A second public notification product |
| AgentCall | Existing internal voice/AI bridge reused by UserIO Voice; an implementation name retained in code, sockets and runbooks | A third independent product or permission to call directly |
| Asterisk | SIP call switching and audio bridging where the configured cellular transport uses it | Telegram, Matrix and Telemost as a universal mandatory route; AI reasoning |
| GSM2SIP on Android | Bridge between a compatible phone/SIM and SIP for the cellular transport | A substitute for UserIO or Notice Place; a prerequisite for internet-only calls |
| Agent Herder | Route a confirmed decision back to the exact originating agent session | Originate telephone calls or interpret an accepted call as a human answer |

AgentCall, Asterisk and Android may participate in the SAME cellular call. An
Android adapter error therefore does not prove all calling is unavailable.
Likewise, a running socket, process or container does not prove SIP registration,
an answered call, audible speech or a completed decision round trip.

## Separate channel capabilities

The incremental language-neutral connector read contract is documented in
[`connector-contract-v1.md`](connector-contract-v1.md). Existing account and
channel paths remain in place until their individual cutovers are verified.

- **Telegram:** registered UserIO account sessions are owned by the Telegram QR
  connector. QR, phone and imported sessions converge on its stored GramJS
  session; account operations use that account-scoped connector. The explicit
  standalone `USERIO_LIVE_TELEGRAM` fallback remains a legacy single-account
  embedding path, not a second client for a registered account. Do not run
  another live client with a copied auth key, because it can steal that
  session's updates.
  The existing account-bound voice implementation is
  [`telegram_calls.py`](../src/universal_userio/telegram_calls.py) and its
  worker/relay transport. Message reading is not voice-call authorization. The
  current call implementation has owner/account restrictions; do not promise
  arbitrary accounts or group calls.
- **Matrix:** [`matrix_calls.py`](../src/universal_userio/matrix_calls.py) implements
  separate MatrixRTC calls and durable receipts. Linking a read-only Matrix inbox
  does not automatically provision the RTC backend, joined room or call consent.
- **Telemost:** [meeting documentation](telemost.md) describes the implemented
  join/record/stop flow and its visible participant. Meeting recording is not the
  same capability as dialing an arbitrary person or publishing two-way AI audio.
- **Cellular:** [SIM setup](guide/calls.md) and [Android connection](PHONE-CONNECT.md)
  cover the configured phone/SIP path. Asterisk and GSM2SIP belong here, not above
  every internet channel. Device authorization and a real audio check are required.

Discover exact installed methods with `tools/list` or the applicable HTTP schema.
Do not document a guessed common `call` endpoint as if it already existed. Source
support, installed adapter, account permission, provider readiness and observed
end-to-end success are separate facts.

## Broker-assigned Telegram accounts

The Telegram session host connector discovers current assignments for its own
broker consumer. It proves each Telegram identity through the session host,
then activates the account in UserIO. UserIO binds the registration to one
configured scoped personal key, using an isolated account profile for stored
messages, drafts and routing. A connector credential can post events only for
that account; credentials for different accounts and directions are not
interchangeable. Broker registration does not grant Telegram admin rights or
access to another consumer's accounts.

Registration is disabled unless explicitly configured. The
[session host connector runbook](../connectors/telegram-session-host/README.md)
describes the opt-in right, state and rollback.

## One request, observable delivery

Notice Place preserves the human request identity and originating native session;
UserIO preserves the account, target, provider request and delivery/call receipt.
Correlate those identities without putting credentials or phone numbers in docs.

A request may be accepted or queued without being dialed. A provider call ID or
ringing state is not proof of an answer. An answered call is not proof of an
explicit decision. Only an authorized, correlated, confirmed answer resolves the
original question and permits the bound session to continue. These are semantic
stages; provider-specific status enums are not interchangeable.

On unknown delivery, reconcile the existing receipt; never blindly redial or send
via another channel. When a safe fallback is permitted, preserve the same question,
its unresolved state and approved recipient/channel policy. Quiet hours, mute,
expiry, cancellation, human Stop and one-time exceptions remain explicit.

For the opt-in fenced Matrix Notice Place protocol, the original request must
use `POST /v1/calls/matrix/noticeplace/fenced-v1`, not the legacy call endpoint.
Both that admission and reconciliation
(`POST /v1/calls/matrix/noticeplace/fenced-v1/close` with the same original
payload) require the same explicit non-secret `store_generation` (32 lowercase
hexadecimal characters). Both also require an exact `expected_binding` object:
`actor_id` (authenticated caller), `account_ref`, `target` and, for Matrix,
`room_id`. Verify literal values against the authenticated actor and effective
configured route before the provider, manager or durable claim is accessed;
a scoped destination still independently verifies its participants and routed
account owner. A missing, stale or extra binding field rejects the operation.
Legacy admission never returns fenced proof, even if passed a generation field;
no unversioned close can authorize fallback.

The backend requires a pre-existing private Matrix call directory (root/service
owner, no group/other permissions) under its existing writable data mount
(root/service owner, no group/other write access, no symlinked path). The
operator provisions the regular, single-link,
service-owner/root-owned mode-0600
`/var/lib/universal-userio/matrix-calls/.noticeplace-matrix-generation` marker
containing precisely the generation and one newline. Neither endpoint creates
the parent, the call-store root or this marker. A missing/invalid pin, marker
or mount rejects the request before call admission. An exact writable Linux
mountpoint is only an additional guard: it does not prove persistent volume
type, global replica identity or safe restoration. Before activation verify
that all versioned writers use the same persistent volume and retained call
store, not an emptyDir or container layer, and no old writers or requests from
an unverified generation can reach this protocol.

The admission response uses `receipt_type: noticeplace-matrix-admission-fenced-v1`.
A matching closure response with
`receipt_type: noticeplace-matrix-close-fenced-v1`,
`outcome: closed_without_admission` and literal `safe_to_fallback: true`
proves the versioned request was fenced before call creation in this generation.
It does not stop an admitted call or contact a provider. Admission and closure
atomically compete for the same durable request claim. Match generation, request
ID, call ID, channel, account, room, recipient and configured policy destination
to the original delivery before proceeding. A late original POST cannot create
that call even after a restart. The closure is a permanent negative receipt,
not an expiring lease or a deletion of a call. Existing calls, missing/malformed
receipts, incomplete claims, conflicting bindings or transport errors never
authorize fallback via closure.

Preserve the complete claim ledger (including negative receipts and partial
claims) across restart, migration, backup and rollback; never restore an older
snapshot on top of a newer ledger or copy its generation marker to a fresh store.
On unknown/replaced/restored storage, refuse old-generation admission and
fallback until old requests and retries are fenced or reconciled; a new
generation must not make previously accepted/closed request IDs reusable.
Provision or change the marker only while affected writers are drained. A
matching marker copied with an old snapshot cannot prove monotonic storage:
the operator must verify that property independently. The caller still
enforces its original unresolved request and contact policy.

The same fenced protocol has an owner-only Telegram route:
`POST /v1/calls/telegram/noticeplace/fenced-v1` and
`POST /v1/calls/telegram/noticeplace/fenced-v1/close`, using the same
request, generation pin and existing Notice Place authentication. The separate
private marker is
`/var/lib/universal-userio/telegram-calls/.noticeplace-telegram-generation`;
the Matrix marker does not qualify the Telegram store. Apply the same
provisioning, retained-ledger and drained-writer rules to that store. The
unversioned Telegram route never returns a fenced admission receipt.

Telegram uses `noticeplace-telegram-admission-fenced-v1` and
`noticeplace-telegram-close-fenced-v1` receipt types, binding channel,
authenticated owner (via the deterministic call ID), account, target,
request ID and store generation. A positive close names
`closed_without_admission` with literal `safe_to_fallback: true`; it never
contacts the relay, starts a call, or stops an existing call. The legacy
relay-required HTTP 409 proves only that invocation refused admission; an
earlier or delayed same-request invocation can still win. It is not a
negative admission receipt. The downstream relay teardown operation is a
different contract, not this admission fence. A versioned Telegram call with
a local unanswered frame remains unknown for fallback unless an exact provider
discard receipt has also been verified and durably recorded. The versioned
manager adds `receipt_version: telegram-relay-discard-fenced-v1` and the exact
originating `receipt_request_id` to its existing missed discard RPC. The
connector returns a typed positive result only for a matching actual provider
discard update with explicit Missed reason from that invocation, provided the
connector has never observed acceptance/confirmation of the bound call. The
manager validates the original
provider call and receipt identities, normal unanswered worker completion,
and unambiguous teardown before persisting the generation/owner/request-bound
terminal proof. A generic boolean, queued terminal update, EOF, status, close
response or restart is not that proof. An earlier answer, uncertain result,
or missing provider receipt still denies fallback, with no extra provider RPC.

Before enabling the positive terminal path, the protected relay owner must
verify that the existing root forwards those opt-in parameters and exact
typed result unmodified, on the same account-bound admission, in a synthetic
test. The root relay implementation is outside this public source; source
tests alone do not establish its deployed contract. Legacy unversioned
behavior remains separate from the opt-in contract.

## Operation, documentation and migration

- [Speech recognition and attachment OCR](operations/stt-ocr.md) documents
  standalone and mesh routes, override precedence and isolated acceptance.
- [Container deployment](container-deployment.md) owns UserIO runtime placement and
  safe update/rollback instructions. A historical host unit may be a lease adapter,
  not the owner of the current voice container. Check the actual process/container.
- Physical SIM/SIP topology and device runbooks belong to
  [ServersAdministartion](https://github.com/megamen32/ServersAdministartion/tree/main/infra/android-s21/gsm2sip).
  Do not restore obsolete services solely because their names look familiar.
- [Notice Place](https://github.com/megamen32/noticeplace) owns notification and
  question policy. Its legacy direct Android/Matrix adapters are migration evidence,
  not permission to maintain competing public calling paths. This contract alone
  does not switch or remove any installed adapter.
- Keep this contract canonical. Project READMEs, agent instructions and guides link
  here; localized guides explain it without replacing technical contracts. Preserve
  historical receipts and raw feedback rather than rewriting them as current state.
- Simplify ownership and entry points first. Moving/removing processes requires a
  separate scoped change, active-call checks, preserved credentials/pending requests,
  a verified replacement and rollback. Documentation cleanup must not interrupt calls.
