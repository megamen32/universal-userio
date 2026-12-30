# Canonical message projection

Baseline f3f5e5fb4469d78ad14bf905e5c19f52eb62605b.

The two shared functions in src/universal_userio/source_projection.py are
called by Messenger._project (messenger.py 321/329) and search._hit
(search.py 307/312). Both depend on canonical author rather than the stored
conversation counterpart, and canonical coordinates rather than a UI label.
Move those pure rules to Rust while leaving provider account lookup, source
ID extraction, routing attachment parsing, provider-specific extra flags,
database reads and transport in the existing Python callers.

The shared in-process command can expose two operations, e.g.
`message.project_author` with Author and Routing and
`message.project_source` with Source and Routing. All fields are explicit
strings or booleans. Return the existing JSON shape, no new fields.
The caller lexical preparation is tiny and intentionally exact: routing
strings use Python str(value or "") and flags use value is True. This covers
old numeric/nested routing values and preserves exact Python behavior without
inventing Rust approximations. The old Python wrappers become DTO
marshalling plus a single core binding call after integrated compiled parity.
Neither caller must change and no new service or API is needed. The Python
routing attachment parser and the messenger-specific is_bot field remain at
their existing boundaries.

27 synthetic observed old-function cases (54 expected projections) cover
incoming/outgoing, direct/group, Gmail owner identity, DION account suffix,
Telegram account prefix, non-Telegram, nested routing, typed invocations,
forum topic fallback, explicit precedence and Unicode labels. Search's
Gmail outgoing behavior (empty sender id when not provided) is intentionally
preserved, not silently improved during a pure migration.

Run reference:
`PYTHONPATH=src python3 tests/test_rust_core_source_projection_reference.py`.
After adding pub mod source_projection and the two operations in the
integration-owned crate command module, run the same existing consolidated
`cargo test --locked --manifest-path rust/userio-core/Cargo.toml` and add
these fixtures to the shared command parity check. No dependency changes,
no compiled claim or runtime activation from this branch.

## Runtime cutover (next isolated delivery)

The same selected evaluator as `ConnectorRegistry.read/history` is reused by
the store-based search helpers at service startup; the pointer is ordinary
process-local composition, not a persisted field or new configuration.
`USERIO_CORE_READ_VALIDATION` remains the only selection and defaults to Rust
in the cutover. A missing selected extension aborts service startup; explicit
Python mode is retained only as the temporary rollout rollback.
The source/author wrappers encode the exact previous Python routing lexemes,
call `message.project_author` and `message.project_source` through the same
correlated envelope, then verify the existing result shape and retained
source identity. Malformed results fail with the existing unknown error;
there is no per-message fallback. An HTTP search failure returns 502 with
that same sanitized error, not a disconnected response or partial stale hit.

Stored history, event listing, resolved-source read output, and text or ID
message search use this migration path. Search authorization, filters,
ranking, store access, Gmail HTML snippets, provider routing and bot metadata
remain with their existing owners. No authorization or provider write moves.

Deliberately **not migrated** yet: Messenger approval/source-binding hashes
and provider-facing media coordinates still use the old Python projection.
Their exact mutation-precondition/authority parity must be verified before
cutover; no new native dependency is introduced into an existing write.
No database migration, new service, packaging change or activation.

The 27 reference cases (54 projections) now pass through the real Python
wrapper with a fake binder; actual modern and legacy MCP stored history and
message search over disposable SQLite, scoped denial, and authenticated
loopback HTTP success/failure are tested. The native extension gate is
explicitly runnable after building the tested artifact:
```sh
PYTHONPATH="$native_dir:src" USERIO_TEST_NATIVE_CORE=1 python -m pytest -q tests/test_rust_core_message_cutover.py
```
This verifies all projections plus actual entry-point imports; it is not
claimed until the built artifact runs. Do not separately start a full CI
run for this isolated follow-up.


## Exact retirement markers and release dependency order

The duplicate Python read validators in `ConnectorRegistry.read/history`
now have a 2027-02-21 deadline, aligned with the existing first repository
read-projection milestone in [core roadmap](rust-migration-core.md).
The two canonical author/source transformation branches have a 2027-03-31
deadline, using the existing final provider media/query boundary milestone
in [messenger roadmap](rust-migration-messenger.md) and the existing search
query retirement date. The later date is necessary because projection is
also used to authorize source-bound approvals and provider media coordinates.
Their earlier transaction/source parity milestones are prerequisites, not
authorization to retire a working authority path.

1. Complete the existing locked public hosted gate: the shared 145-case
   fixture set, native binding read and projection consumer tests, and source
   scope/negative cases in the same full CI. Build and verify the backend
   image-private ABI3 artifact, installed hash/provenance and rollback image.
2. Stage the explicit native read mode with the existing account configuration;
   verify an authorized source read and stored history, no provider read ACK,
   exact cursor/errors, then an author/source search/history read. Observe the
   actual running installed revision. Failing native mode never recomputes
   through the old path. A rollback is a deliberate release rollback, not a
   second validator after an uncertain operation.
3. By the read milestone, retire the two duplicate validators only. Preserve
   transport, capability selection, unavailable/no-history handling, principal
   and scope validation, and response correlation. Keep the pure fixture and
   compiled/import verification.
4. Before source/author branch removal, prove the exact existing approval
   source digest and stale-source refusal, provider-facing media identity and
   registered download/metadata parity in synthetic cases, then authorized
   running-version acceptance. Until that is proven, retain those existing
   authority consumers and do not route writes through unverified projection.
5. By the final boundary milestone, all actual consumers call the same
   canonical Rust projection; remove duplicate transformation branches and
   the temporary Python migration selection when no remaining caller needs
   it. Keep Python lexical preparation/attachment parsing, account auth,
   provider effects, current schema and audited receipt/rollback semantics.

No date has been extended and no active write, DB connection, auth,
scope or provider protocol implementation is newly marked here. An overdue
scanner failure requires completing the replacement, not simply deleting an
old branch or widening permissions.
