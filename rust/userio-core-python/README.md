# Optional private Python ABI3 binding (source candidate)

The extension exports just `_userio_core.evaluate(bytes) -> bytes`.
It forwards the same versioned command DTO to `userio_core::command::execute_pure`.
No credentials, provider operations, additional MCP tool, subprocess, listener
or network service. The extension cannot mutate the store. Only the existing
Python `ConnectorRegistry.read/history` call sites are migrated in this phase.

## Migration selection

The production registry created by `connector_bindings.configure` via
`ConnectorRegistry.from_environment` selects once:

* absent or `USERIO_CORE_READ_VALIDATION=python`: unchanged Python validators;
  extension not imported, ordinary source installation still supported.
* `USERIO_CORE_READ_VALIDATION=rust`: requires a callable compiled module at
  registry construction; absent/broken import refuses startup. Native rejection,
  malformed or uncorrelated response, serialization error, or binder exception
  becomes the existing `ConnectorError('unknown')` without retry/fallback.
  The original authorized connector response is returned unchanged on success.
* other values: configuration error, not fallback.

Authorization, capability selection, correlation of provider responses,
result projection, stored-history unsupported/unavailable policy, and
provider I/O stay in Python. Native mode serializes valid JSON values only;
non-JSON objects, non-finite numbers, unpaired surrogates and unsupported
JSON representations are rejected, not silently coerced to another validator.
Do not enable until actual provider JSON contract/Unicode edge cases are green.

## Build evidence and next gate

Pure Rust crate is independently locked; PyO3 is a new **proposed** exact
0.30.1 pin in a separate workspace, consistent with the official
[PyO3 ABI3 guidance](https://pyo3.rs/v0.30.1/building-and-distribution).
No PyO3 lock or import/build exists yet. The local offline cache lacks PyO3;
no lock was invented, no package installer or runtime image changed.

Next authorized dependency-resolution pass: generate this workspace's lock
using Cargo and the exact supported Linux host toolchain (Rust 1.95.0 and
Python 3.10+ as presently declared). Review resolved deps and the Rust-version
floor; commit the generated lock. Then use the existing hosted build job:
```sh
cargo +1.95.0 build --locked --manifest-path rust/userio-core-python/Cargo.toml
# Linux test-only path, not wheel distribution:
tmp="$(mktemp -d)"
cp rust/userio-core-python/target/debug/lib_userio_core.so "$tmp/_userio_core.abi3.so"
PYTHONPATH="$tmp:src" USERIO_TEST_NATIVE_CORE=1 python -m pytest -q tests/test_rust_core_read_binding.py
rm -rf "$tmp"
```
For production package the exact tested extension as an ABI3 wheel via a
pinned, reviewed PyO3-compatible maturin/setuptools-rust build on the target
architecture. Verify wheel hash, import in final runtime and native test gate
there. Do not copy a random debug .so into production. Add the source and lock
to the container's actual release contexts/manifest and ensure image rollback
before enabling. No runtime image/CI configuration or lock changes in this
candidate; phase switching is explicit only after real compiled binding parity.
