# Rust migration: background workers, search and task boundaries

Status: planned source cutovers only; no runtime change or deployment. This
inventory complements the common connector contract. Deadlines are enforced
by the existing source marker check, not dates for destroying data. A marked
runtime boundary must have its replacement and acceptance by the date; an
unready cutover is a release blocker, not authorization to disable functionality.

## Contracts and dependency order

Use common language-neutral adapter DTOs, capability discovery and typed errors.
The Rust implementation owns scheduling/transport and pure transforms separately;
existing Python callers may temporarily use a narrow bridge. Scope all requests
by the already authenticated tenant/account. Separate accepted work, completed
work, no submission and ambiguous transport loss. Only authoritative readback
or stable deduplicated request can resolve lost responses. Do not route a second
provider operation behind the adapter on an unknown outcome. Keep the current
configuration, runtime identity and secret refs untouched.

| Deadline (2027) | Existing Python boundary | Replacement and acceptance gate |
|---|---|---|
| Jan 31 | collect.py: load/publish tasks, append/read results | Rust file adapter with same JSON tasks and JSONL append format, bounded payloads, same authentication/API response and atomic append under concurrency. Extend tests/test_collect.py through external black-box consumer: absent/malformed task file, oversized result, concurrent append, previous results and restart. |
| Feb 14 | runtime.py: SummaryCacheMaintenance only | Move bounded monotonic timer to one Rust supervisor through canonical store retention port. Preserve cadence, no duplicate sweepers, behavior in tests/test_runtime.py, runtime identity/config and retained records. Core process wiring and store APIs require coordination but are not removed here. |
| Feb 21 | mesh_task.py: Unix HTTP transport and run_task | Rust Unix task adapter, preserve task-class/input digest and legacy OCR digest, deadlines, max_attempts, base64, served_by and completed result. Synthetic Unix peer: pre-connect refusal versus loss after submission, non-200, malformed reply, exact result and stable ID. No silent failover on ambiguous receipt. |
| Feb 28 | ocr_task.py: run_step/run_ocr | Rust adapter selects the same ordered Mesh/external/local plan; reuse tools/userio-ocr native helper, same no-fallback-on-unknown contract, busy slot and timeout behavior, returned extraction/backend metadata. Port tests/test_ocr_task.py and tests/test_mcp_local_ocr.py as cross-language fixtures. Preserve stored OCR text and attachment revision checks. |
| Mar 15 | search.py: normalize and SQLite UDF registration | Rust deterministic normalization equivalent to Python NFKC/casefold, ё folding, phone punctuation and Unicode word behavior; register the same UDF name on every writer connection while legacy readers still exist. Compare golden multilingual corpus and SQLite FTS trigger results, old and new writer fixtures, invalid/empty inputs. Do not rebuild or drop indexes for this cutover. |
| Mar 31 | search.py: search_messages/search_conversations execution, exact/fuzzy merge and projection | Rust query boundary over canonical scoped store reads; keep account capability and allow-list filters in query, exact/fuzzy/semantic ordering and paging, attachment access and live source/tombstone/hash rechecks, current coverage/status shapes. Run tests/test_search.py, tests/test_history_search.py, tests/test_mcp_search.py, tests/test_mcp_company_search.py and cross-language differential fixtures. |
| Apr 30 | search_index.py: IndexWorker and process entry point | Rust supervised bounded index worker; one writer per owner/namespace, per-user opt-in and fairness, text batch and semantic budgets, exact persisted cursor, passive/final WAL checkpoint behavior, shutdown and recovered edit/delete replay. Later date is intentional: first complete scoped per-configuration index transition and currently owned model migration. Run existing IndexWorker fixture, restart midway, multi-owner, disabled-user, stale model response and write-hotspot fixtures. |

The existing March 31 marker in semantic_index.py is untouched. It covers only
the explicitly retained single-index tables/triggers/fingerprint import from
the older index implementation. It is not a marker for current per-config
namespace tables, embeddings, Qdrant collections, or retained message data.
The current operator-owned model migration and its fingerprint/identity pins
are a prerequisite of the worker cutover, not work for this branch.

## Remaining boundaries and coordination

- semantic_index.py provides model resolution, embedding identity pins, Qdrant
  request/readback, chunking, fingerprint namespaces, queue writes and
  checkpoints. First extract pure chunk/identity fixtures, then a typed
  embedding/Qdrant adapter retaining response model, namespace and digest
  validation. Port bounded drain/backfill only after same-namespace differential
  parity and operator acceptance. No concurrent semantic writers or collection
  deletion, no model change in the Rust-language migration itself.
- task_mandates.py, task_contact_qualification.py, and task_mandate_outbox.py
  are internal fail-closed policy/reservation boundaries, not generic task
  runners. No new route or access grant should be inferred from migrating
  language. Move pure validation/association first; preserve immutable task
  and provider receipt keys, exact actor/session and scope, no guessed
  association. Their durable admission transition requires an agreed core
  receipt/store contract and tests/test_task_mandates.py parity before a
  separate removal mark.
- task_reply_association.py uses injected canonical receipt, inbound and
  scope readers. A future Rust pure decision function can use the same typed
  fixtures without storing or transmitting personal content. Keep fail-closed
  exact match and downstream draft/send admission unchanged.
- native_fast_agent.py, ai.py and auto_replies.py are inference or outbound
  policy-facing workers, not provider adapters. Preserve owner opt-in,
  consent, provenance, stable task identity and existing model endpoints;
  coordinate any migration with the AI and messenger owners. No autonomous
  external tasks or runtime policy changes are part of this roadmap.
- search_surface.py and mcp_company_search.py are consumer projections, not
  separate search implementations to migrate in parallel; their public contract
  and permission filtering should be checked when the native query boundary
  is integrated. Channel sync runners, account state, draft/upload APIs,
  voice/meetings and canonical store migrations belong to their separate
  owners, not this worker branch.

## Staged verification and rollback

1. Freeze canonical DTO/error/identity golden fixtures; fail a native black-box
   boundary test first. Implement Rust transformation/transport and pass the
   same fixtures plus the listed regressions on hosted CI.
2. Run isolated shadow comparisons for read paths, using synthetic data and
   existing approved test infrastructure. No duplicate execution of actual
   tasks, calls or notifications.
3. Drain and checkpoint the Python worker before a single writer handoff. Keep
   the original durable files/DB and exact owner/namespace state; verify pending
   and processed counts, revisions, and readback against existing source. Stop
   if there is missing or mismatched evidence.
4. Rollback by stopping the new worker, restoring the prior executable/config
   and resuming through the same retained monotonic checkpoint/receipt store.
   Never restore an older data snapshot over newer task state. A data/schema
   change that cannot support this path needs a separate reviewed migration.
5. Remove the marked Python boundary and temporary bridge only after parity,
   ownership, rollback and installation prove the replacement. Keep the marker
   deadline enforced by repository checker. No date-based automatic cleanup of
   user content, models, indexes, receipts or configuration.
