# Rust migration: core commands, effect boundary and data ownership

Inventory base: c2221b128b093c4dd65c0425f4debcf0266a5b6c (29 December 2026).
This is a roadmap, not a rollout authorization or a claim that a replacement
already exists. Source markers set the last permitted day for the old boundary.
A missed date fails the existing remove-after check; implement and prove the
replacement before removing the old boundary. Do not equate Python with debt.

## Source inventory and ownership

Line references below are from the inventory base, before the marker comments.
There is currently no Rust core in this checkout: the existing Cargo projects
under connectors/telegram-session-host and connectors/telegram-grammers are
provider components, not the domain runtime. Do not move provider protocol
internals into the new core.

| Source group (actual files) | Present role and migration boundary |
|---|---|
| mcp_dispatch.py (737 lines), mcp_surface.py (1240), mcp_catalog.py, mcp_http.py, mcp_transport.py, http_api.py (3519) | Public transport and schema adapters; dispatch paths overlap, including stdio dispatch at mcp_surface.py:591 and old operation body at :704; use one typed command boundary, preserve tools/list, JSON and error shape. HTTP handlers are transport only; profile batch at http_api.py:1578 reaches the database directly. |
| service.py (2018), contracts.py (148), connector_contract.py (338), connector_draft.py, connector_bindings.py, source_projection.py, account_operations.py, stored_account.py | Ingress/draft orchestration, immutable DTOs and capability binding; the Jan 10/17/24 account-connector milestones are prerequisites. service.receive at :263 validates route and persists, then invokes process-local listeners at :315; separate pure decisions from bounded I/O. service.approve :1612 and receipt commit :1663 use disparate terminal transitions. |
| store.py (6593), store_reads.py, draft_status.py, search_index.py, semantic_index.py, search.py, search_surface.py, workspace/event methods in store.py | SQLite owns tenant identities, messages, drafts, accounts, auth, policy, workspace, search and indexes. Existing schema/data is the durable source of truth. No new independent DB or duplicate writer. The existing semantic-index March 31 marker is owned by its own migration. |
| messenger.py (1439), messenger_uploads.py, mutation_readback_schedule.py, delivery_reconciliation.py (123), delivery_receipt.py, scheduled.py | Intent, approval, effect, durable receipt, readback lease, status; direct journal schema/SQL in messenger.py :490, :1010, :1075. Keep attachment ownership, exact source hash, generation and lease invariants. Files/scheduling/provider operations migrate in their own lanes. |
| task_mandate_outbox.py (514; claim :230, admit :369, release :222), task_mandates.py, task_contact_qualification.py, task_reply_association.py, question_runtime.py (293), question_coordination.py, question_action_consent.py | Delegated task send authorization and question coordination. No generic approval substitute: retain mandate, source, tenant, consent, single-admission and cancellation checks. Move raw state transitions behind one repository command. |
| scoped_permissions.py (463), account_connections.py, account_onboarding.py, personal_tokens.py, token_permissions.py, oauth.py, login_codes.py, profile_sharing.py, vault.py | Authentication, capability evaluation, users, scopes and secret references. These are required protections, not obsolete branches. Migrate as tested pure policy and credential-reference ports; never broaden a scope, reveal a raw token or change a key to simplify the migration. |
| runtime.py, __main__.py, service pollers/worker start and stop, webhooks.py, inbound_connector.py, connector_source.py, native_fast_agent.py | Composition roots, runtime lifecycle and ingress/postcommit work. Exactly one worker/lease owner per intent. Provider ingress/voice and application UI migration are separate lanes. |

## Target contract and dependency order

Create a small Rust workspace with independent domain, command/authorization,
repository and effect-runner crates. Use versioned language-neutral command
and result DTOs, not provider-specific Rust/Python imports. Public compatibility
transports may remain thin clients; there is one command authority and one
state writer. Domain transitions are pure (current immutable snapshot, validated
principal, input, stable clock value -> next state + declared effects).
Repository writes occur in transactions with generation/fences and return
the stored receipt by original identity. Only effect runners use network,
filesystem, clocks or provider credentials. Never hold a SQLite writer lock
while waiting on provider network. A write command commits its original
intent before the effect; reconcile with provider-native read evidence.
Missing evidence is not absence; only a proven non-submission or authoritative
negative plus the same guaranteed idempotency key permits a bounded retry.

Implement and test compatibly in slices. Freeze account/capability identity,
DTO/error semantics and existing SQL schema first. Keep both implementations
as a pure comparison on synthetic copies, not two effect writers. Enable
delegation per command family only after reference parity. No cutover during
an active call, pending send, lease or background import unless the original
authority and journal survive. Declared Rust capabilities must come from
actual bindings; no new token privileges or provider hardcoding.

## Milestones and acceptance

| Deadline | Existing source marker / deliverable | Objective replacement and proof |
|---|---|---|
| Jan 10/17/24 | Prior connector markers in connector_draft.py, connector_contract.py, adapters.py and local_draft_connector.py | Persist account identity and declarations; one registry for action/history/download; remove ad-hoc unregistered routes only after exact account parity. These are prerequisites for core command cutover; do not extend their dates. |
| 2027-01-31 | mcp_surface.py:591, duplicate stdio dispatcher | Single versioned command envelope with tenant, immutable principal scope and operation/typed arguments. HTTP/MCP/stdio adapters delegate to it. Manifest/tool name and all error compatibility fixtures; same operation executes once across transports. Existing read-only, scoped, meeting-recorder and service-account gates apply before any effect. Remove the duplicate operation implementation, not the public entry point or auth gate. |
| 2027-02-07 | store.py:3997 legacy approve, service.py:1663 terminal receipt split | Adopt one pure delivery state machine plus generation-CAS commit for all channels, including task/outbox and scheduled semantics. Store.approve currently also accepts proposed and does not compare an expected generation. Terminal receipt must bind original plan, owned account/peer, attempt generation and evidence quality; distinguish submitted, scheduled, provider verified and downstream confirmed. Historical approved returns same receipt without effect. Synthetic lost ACK, superseded generation, concurrent approval and crash-after-effect proof; remove unversioned commit. |
| 2027-02-14 | task_mandate_outbox.py:222/230/369 raw claim, admit and release writes | Integrate mandate admission in the same transactional delivery-command repository. Verify qualification, approved digest, account, contact scope, attachments, source, revoked/expired consent, send policy and concurrent admissions inside the transaction. Preserve conditional WHERE/rowcount exclusivity and provider call outside the lock. Test two SQLite connections, replay returns historical receipt, exactly one provider effect, no stale/foreign mandate, cancellation or release while possibly submitted. |
| 2027-02-21 | http_api.py:1578 inline contact-profile SQL | Typed owned bulk-profile command with atomic bounded batch, stable canonical account/peer and exact profile/cursor semantics. HTTP parses/authorizes and delegates, not SQL. Add/refresh parity, cross-tenant/account reject, batch rollback and repeated readback of stored profile; keep no secret/raw credential return. Begin repository read projection slices (inbox/search/workspace/auth) and test existing exact page ordering and permissions. |
| 2027-03-07 | messenger.py:490 journal DDL/direct transactions, :1010, :1075 | Same Rust-owned mutation repository exposes claim/record_candidate/readback_lease/verify/release by stable original action ID and generation. Preserve existing journal schemas and historical IDs; no duplicate projector, upload cleanup only after authoritative completion, status GET upstream reads only. Current readback_schedule and delivery_reconciliation behavior is required, not debt to discard. Test process death, competing workers, leases, stale receipt rejection, false positive/negative provider proof, backoff/retry ownership. |
| 2027-03-21 | store.py:166 embedded Python connection/schema owner | Single Rust repository owns connection, migrations, data writes, read ports and transaction boundaries. Port all core domain families in small schema-preserving steps: tenant/account/auth policy, inbox/conversations/projected history, drafts/tasks/questions, workspace events/claims/triage, indexes/search, settings/audit. No changes to raw secret storage or token visibility; compatibility facade only calls typed repository. Assert no direct old connection owner, schema/data/foreign keys and index projections identical, concurrent quote/claim CAS stable, one active writer, bounded memory/IO. |
| 2027-03-31 | service.py:315 process-local inbound listener dispatch | Durable post-commit effect and worker lease closes ingress-to-notification crash gap. Preserve accepted, incoming, nonpassive, nonreconciliation, per-account AI enablement and route/provenance guards; exact original inbound identity and listener effect dedup. Replay duplicate ingress, restart after commit/before listener, late worker and disabled policy tests; no lost or duplicate externally visible notification. Core runtime composition uses typed commands/effects, legacy implementation removed; public compatible DTO/transport wrappers stay. |

The migration is complete when the old marked implementation boundaries are
absent, new core operation routing can add a connector with no business-core
provider-name branch, all persisted entities have one owner and equivalent
read/write/receipt semantics, and CI proves old and Rust command fixtures
including failure cases. A different language alone, moved files, a new wrapper
still calling all old Python state mutations, and a passing unit-only mock do
not count.

## Proof suite, migration and rollback

Use existing exact tests as reference, not replace them with a green mock:
test_mcp_surface.py, test_http_api.py, test_mcp_consumer_visibility.py,
test_readonly_tokens.py, test_scoped_permissions.py, test_profile_sharing.py,
test_draft_counter_read.py, test_telegram_delivery_reconciliation.py,
test_task_mandates.py, test_task_mandate_outbox.py, test_question_coordination.py,
test_question_action_human_consent.py, test_question_runtime_adapter.py,
test_store_write_hotspots_sol.py, test_workspace_claims.py,
test_messenger_mutation_reconciliation.py and test_messenger_mutation_worker.py.
Add deterministic barriers with independent DB connections at command/effect
and commit/lease boundaries; simulate pre-submit and post-effect dropped ACK,
changed source/authority, stale generation, duplicate/mismatched receipt,
process death and stale reader. Assert effect counts and exact correlated
authoritative proof. Verify HTTP/MCP entry-point contract, not just internal
transitions. No real account messages, real calls, secrets or production data.

Use disposable synthetic database copies to test migration up/down or
compatible rollback, schema version, all table counts/foreign keys/identity
hashes, pending intents and leases, and ownership grants. Before actual cutover,
take a verified backup, compare schema and durable receipts read-only, quiesce
effect dispatch and obtain the single writer/worker fence; start the compatible
replacement and confirm exact runtime hash and metrics. Rollback returns
write ownership to the old compatible runtime only after new owner stops;
retain committed journals and never restore stale receipt state to replay an
effect. If migration is irreversible, keep explicit export/restore plan and
require authorization; do not delete data just to satisfy a removal mark.
Production deployment and active account acceptance require separate
authorized rollout. Heavy build/full test remains hosted CI; local checks only
bounded synthetic fixtures.
