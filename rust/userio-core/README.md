# UserIO shared Rust core: first READ slice

Source baseline: `b13e1c8b8f8b27a99772594f478b24b71f66266f`.
This library starts the provider-neutral domain/command core. The first
migration is the actual connector read-result shape contract, not another
provider gateway, process per operation, or network API.

## Current call sites and cutover

The existing Python `ConnectorRegistry.read` and `history` in
`src/universal_userio/connector_contract.py:231–257` provide the
authoritative reference. `configured_read` and the Messenger stored-history
path use these today. Their transport, account authorization, exact source
identity, and fallback semantics remain unchanged in this step.

The future Rust one-facade crate `tools/userio-connector-mcp` now depends on
`userio-core` and its actual `validate_response` call site delegates
ReadOne and stored History shape checks to `read_contract`, replacing the
duplicate Rust checks. The facade retains its existing stricter
account/peer/source and embedding-policy validations on both stored and live
read operations. A stored read is not a live refresh, read ACK or proof of
provider non-application. Live history, authorization, transport/retry and
storage effects are not moved into the pure validator.

The Python reference behavior is not replaced in production yet. There is
one versioned local core command envelope
`{version:1,request_id,operation,input}` with the internal pure operations
`read.validate_one` and `history.validate_stored`. The library and
`userio-core` JSON-lines executable share exactly the same implementation.
The executable is not a service, creates no sockets, invokes no provider and
does not start itself. The test harness opens it once for all fixture calls.

When the existing Rust core command runtime is packaged, the existing
Python compatibility transport can receive one trusted supervised core
binding at composition (not one subprocess or HTTP request per transform).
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
cargo test --manifest-path tools/userio-connector-mcp/Cargo.toml
cargo build --manifest-path rust/userio-core/Cargo.toml --bin userio-core
PYTHONPATH=src python3 tests/test_rust_core_read_contract_reference.py \
  --binary rust/userio-core/target/debug/userio-core
```

Generate and review Cargo.lock during that integration (the existing
future facade is not locked in source), then pin it for subsequent
artifact builds. No new dependency besides the exact serde_json version
already in the facade. Packaging the common binary and wiring the
trusted persistent client belongs to the single core runtime artifact,
not a provider-specific deployment. The existing full hosted suite
runs once on the final integrated revision, not on this isolated commit.

Current evidence: Python reference 34/34 passed. Rust source and call-site
tests are staged; no rustc/cargo is installed in the permitted server-88
environment, so compilation and Rust test execution are not claimed here.
