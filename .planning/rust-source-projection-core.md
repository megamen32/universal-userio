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
