# Experimental functional/effect boundary checker

The owner wants the architectural distinction between pure functional Rust
modules and modules performing external effects to be mechanically visible.
This is an opt-in prototype, not a repository policy or proof of mathematical
purity. Existing runtime modules are not retroactively declared pure.

## Run the synthetic fixture

```sh
python3 tools/check_rust_purity.py tests/fixtures/rust_purity/manifest.json \\
  --root tests/fixtures/rust_purity
python -m pytest -q tests/test_rust_pure_boundary.py
```

The JSON manifest explicitly assigns Rust source paths to canonical
`crate::module` identities and a kind (`pure` or `effectful`). The
checker returns per-file `pure_boundary_clear`, `pure_boundary_violation`,
`effectful_declared`, `missing_declared_module`, or `unclassified`.
A clear status means no violation in this restricted structural inspection,
never semantic purity. Unknown source remains unclassified; zero checked
pure modules is not a successful purity check. The fixture declares two
pure data/calculation modules, one effectful clock boundary, and leaves a
pure-looking calculation unclassified deliberately.

The lightweight Python tokenizer ignores nested comments, normal/raw/byte
strings and character literals, and distinguishes Rust lifetimes (including
`'static`) from actual static state. The lint checks explicit grouped and
aliased imports, qualified crate/std/core/alloc paths and dependency direction.
It refuses a pure-to-effectful or pure-to-unclassified crate import as well as
obvious filesystem/network/process/time/random/global-state, async, unsafe,
foreign calls, unreviewed roots, glob imports and unknown/procedural macro
or attribute forms. Only an explicitly limited standard calculation/data
subset is accepted. The conservative restrictions are for new opt-in modules;
existing effectful adapters can use their necessary I/O ports.

## What this does not prove

This is not the Rust compiler or a general Rust parser. It does not resolve
all traits, method calls, operators, closure/function-pointer effects,
re-exports through arbitrary crates, implicit prelude, build scripts,
conditional compilation or generated code. Struct/trait implementations,
Drop, panics and callbacks can have observable effects; allocation is not
necessarily deterministic. An allowlisted macro or method may still call an
effectful implementation. Approving a narrow standard-library path is not
an authorization to perform I/O. Unknown or rejected syntax needs a reviewed
boundary, not a convenient "pure" exception. Do not rely on this lint alone
as authorization, security enforcement, release gate or substitute for
compiler/tests/manual review.

## Stronger production architecture (proposed, not implemented)

Separate new Rust functional core into an explicitly owned `#![no_std]`
crate where practical, with `#![forbid(unsafe_code)]`, deliberate approved
`alloc` use, no default std/async/network/runtime dependencies, no build.rs
or arbitrary proc-macro dependencies. Audit the locked Cargo feature graph
and exported types; pure modules depend only inward on pure types/operations.
Keep clock, random values, files, network, provider credentials and durable
writes outside the core, passing deterministic inputs/snapshots as data and
returning effect descriptions for an outer executor. Effectful code may
invoke pure functions, not vice versa. Test pure operations with deterministic
fixture inputs and separate executor read-after-write reconciliation tests.

Before any activation, replace or complement the lexical prototype with
compiler-aware syntax/dependency checks (e.g. pinned Rust AST tooling),
review the opt-in manifest and exceptions, compare old/new Rust compilation
and synthetic fixture results, run shadow-only first, then add an explicit
approved gate on new modules. Do not blanket classify or fail existing
runtime code, or relax tests and authorization based on a passing check.
