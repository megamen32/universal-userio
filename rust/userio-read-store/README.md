# Rust read-store migration seam (not deployed)

This crate is the first standalone Rust SQLite **effect** layer for UserIO.
It does not start a listener, implement a new authentication mechanism,
create or migrate a database, read a credential, contact providers, or write
state. It is not a replacement for the existing Python HTTP/MCP server.

## Current exact slice

`ReadStore::conversation_identity` ports the existing
`SQLiteUserIOStore.conversation_identity` and `resolve_conversation_id`
semantics in `src/universal_userio/store.py`. It returns only the four stored
identity fields for one explicitly admitted owner. Same-owner alias lookup is
one hop, takes precedence over a direct row, and is resolved in the same SQL
snapshot as the owned row. Missing or other-owner rows return None. Legacy
empty account/peer coordinates stay empty; no provider identity is inferred.
Schema/SQLite failures remain errors rather than granting access or silently
falling back.

`ReadStore::open_read_only` opens an existing file with the SQLite read-only
flag, with the Python store default busy timeout of 30 seconds. Actual
composition must carry its validated deployment-specific timeout and verify
SQLite WAL/shared-memory behavior before sharing a live database. The `AdmittedOwner` constructor intentionally remains crate-private:
future composition must receive the already validated effective owner from
the existing principal, token/role/scoped capability and account admission
contract. An HTTP argument is not admission. There is no default-owner
fallback or external route. Ownership/capability checks outside the selected
store effect must be ported and independently validated before any real access.

## Tests and integration gate

`fixtures/conversation_identity.sql` and `.cases` are shared synthetic
fixtures, not production schema snapshots or real account data. The Python
test uses the actual existing store/migrations and query method;
Rust tests use the documented minimal tables in a fresh temporary database
and run the actual read-only statement against the same rows. The expected
cases prove alias precedence, one-hop behavior, cross-owner isolation,
missing rows and legacy empty coordinates. Rust also tests open-read-only
write refusal on its own synthetic file and error on missing schema.

Run in the existing hosted release gate (no separate build or production test):

```sh
cargo test --locked --manifest-path rust/userio-read-store/Cargo.toml
python -m pytest -q tests/test_rust_conversation_identity_reference.py
```

Source boundary: `service.py` already resolves the effective owner and calls
`store.conversation_identity` for the canonical inbound reply read. This
effect is only one part of that read path; it does not port reply admission,
message retrieval, or delivery. Other bounded read-store modules can extend
the same read-only connection and admitted-owner contract. The eventual Rust
backend must also port the actual HTTP/MCP principal/session and capability
mapping, schema/migrations/transactions, provider connector effect admission,
durable delivery and associated reconciliation, scheduler and lifecycle.
No replacement is enabled by this crate. A real service cutover requires all
previous CI gates and independently checked parity on an isolated synthetic
store, followed by an exact healthy-cluster canary and rollback using the
previous compatible image/config and unchanged data schema. Keep only one
writer/consumer path live; do not shadow sends or other external effects.
