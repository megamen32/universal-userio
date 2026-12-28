# UserIO shared Rust core: first READ, PEER and STATE slices

Integration base: `66b1cd8411a4c490fef7e3b99233311baa2f481e`. Read reference source: `b13e1c8b8f8b27a99772594f478b24b71f66266f`. State reference: `eaa6ce74c26cbf0386f5272035400456b3c8c76b`. Both actual Python function bodies are byte-identical across the integration base and their reference revisions.
This library starts the provider-neutral domain/command core. The first
migration is the actual connector read-result shape contract, not another
provider gateway, process per operation, or network API.

## Current call sites and cutover

The existing Python `ConnectorRegistry.read` and `history` in
`src/universal_userio/connector_contract.py:231–257` provide the
authoritative reference. `configured_read` and the Messenger stored-history
path use these today. Their transport, account authorization, exact source
identity, and fallback semantics remain unchanged in this step.

A separate future facade patch (54abe202) delegates its actual
`validate_response` read checks to this crate and retains stricter account/
peer/source and embedding-policy validations. Only the core crate and its
reference fixture were imported here; the facade patch is deliberately
not part of this candidate. It may adopt these same functions in its own
reviewed integration. A stored read is not a live refresh, read ACK or proof of
provider non-application. Live history, authorization, transport/retry and
storage effects are not moved into the pure validator.

The Python reference behavior is not replaced in production yet. There is
one versioned local core command envelope
`{version:1,request_id,operation,input}` with the internal pure operations
`read.validate_one`, `history.validate_stored`, `peer.conversation_key` and
`delivery.record_reconciliation`
(the latter returns an immutable row-write/audit decision, detailed in
[DELIVERY-STATE.md](DELIVERY-STATE.md)). The library and
`userio-core` JSON-lines executable share exactly the same implementation.
The executable is not a service, creates no sockets, invokes no provider and
does not start itself. The test harness opens it once for all fixture calls.

When the existing Rust core library is packaged, Python can call one
in-process binding at composition (not a subprocess or HTTP request per
transform). See the staged binding plan below; the executable is only a
parity/test harness.
Delegate the two validations after the existing authorized connector result
has been obtained; preserve exact request correlation, bounds and
`ConnectorError('unknown')` on invalid result. A broken deployed core
must fail closed; do not silently select a second connector or infer live
history. The staged command framing limit is 8 MiB (current registered HTTP
connector result is bounded to 2 MB); prove existing local registered
connector limits before enabling the common binding for those paths.

Do not switch the Python call site until the common executable/library
is present with exact build identity, successful reference parity and
compatible rollback. When the Rust command/read owner is authoritative,
remove the old Python validation implementation at the core facade
migration milestone, preserving public DTOs and HTTP/MCP behavior. No
runtime capability or provider registration is changed in this slice.

## Exact parity and build gate

`tests/fixtures/read_contract_v1.json` contains 34 outcomes generated
against the **existing** Python ConnectorRegistry at the source baseline.
Cases include exact single-arm result, wrong key/object, immutable
account/conversation, list bound, Unicode code-point cursor length,
stored/fresh/partial/more_stored semantics and no implicit read ACK.
Nine are valid. The fixture's synthetic message/peer IDs are not data.
`tests/test_rust_core_read_contract_reference.py` reruns the same active
reference call site; the Rust library, command and single-process fixture
all consume the same data. The facade adds call-site tests retaining
source authorization and exact old read shape.

One lightweight integrated compile/test step on an existing Rust 1.95
toolchain, after the sibling core module is consolidated:

```sh
cargo test --manifest-path rust/userio-core/Cargo.toml
cargo build --manifest-path rust/userio-core/Cargo.toml --bin userio-core
PYTHONPATH=src python3 tests/test_rust_core_read_contract_reference.py \
  --binary rust/userio-core/target/debug/userio-core
PYTHONPATH=src python3 tests/test_rust_delivery_state_reference.py \
  --binary rust/userio-core/target/debug/userio-core
```

Generate and review Cargo.lock during the integrated hosted build, then
pin it before production artifact packaging. No new dependency besides
the exact serde_json version already used by the future facade. The
reference binary is test-only; the core binding is one library artifact,
not a provider-specific deployment. The existing full hosted suite
runs once on the final integrated revision, not on this isolated commit.

Current evidence: Python reference read 34/34, peer identity 35/35 and
state 22/22 fixtures passed, plus shared Python DTO serialization for all 91 cases. Rust source
and call-site tests are staged; no rustc/cargo is installed in the permitted server-88
environment, so compilation and Rust test execution are not claimed here.


## One staged in-process binding (no packaging change yet)

Use the existing versioned envelope as the sole local Rust command entry.
A separately reviewed thin CPython binding may export one function
`evaluate(request_bytes) -> response_bytes` calling `command::execute_pure`
directly in the same process, with bounded bytes (enforce agreed local
connector result limits) and exact version/request-ID validation. PyO3
abi3-py310 is a viable build choice for the existing Python >=3.10 contract
(runtime image Python3.12), but is not yet a dependency in this repository.
No speculative dependency, lockfile, setuptools/maturin replacement, native
binary loading or production configuration change is made here. After the
shared library compiles, pin/review the one optional binding crate/toolchain
and wheel build in the existing Rust Docker build stage; run all exact
fixture calls both directly and through that one imported artifact before
enabling any old Python call site. The Python process continues to own
authority, leases, transactions and provider effects until the corresponding
Rust replacement is proven. One selected library must fail closed on missing
or malformed output rather than falling back per operation.

For shape validation, the Python `ConnectorRegistry.read/history` delegate
only after successful authorized connector execution, then preserve
ConnectorError('unknown') on invalid shape. For peer identity, Python continues its exact Unicode lexical stage (strip,
casefold, isdigit) and sends the explicit lexemes to the shared command;
keep the actual database alias/key lookup and ID generation unchanged. See
[peer identity plan](../../.planning/rust-peer-identity-core.md). For state recording the existing
`Store.record_draft_delivery_reconciliation` captures the clock, locks the row,
reads the exact lease and composes pinned evidence; the binding receives the
normalized immutable row/lease/check; SQL applies only the typed row-write
plan and appends the audit event in the same transaction. Compare actual
database readback to the projected final state and roll back on inconsistency.
The Rust state DTO is not send permission and never moves a pending provider
operation to another route. No external API or MCP operation is added.

The delivery reference script's optional single-process test exercises all
91 read/peer/state DTOs against the common executable. It is not a production
runtime transport; the later in-process binding consumes the same envelopes.
