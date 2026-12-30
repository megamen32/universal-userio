# Private Rust web-session cookie parser candidate (not integration-ready)

Status: synthetic Rust source/fixture and resolver-generated Cargo.lock;
**native proof still pending**. Do not merge before that check. No parser invocation by production code and
no authentication or authorization grant.

## Dependency and provenance (2026-12-30)

- Official non-yanked stable `cookie = "=0.18.4"` (published 2026-12-11).
- Registry SHA-256:
  `6d1051564d50bd034562c2205b1757823903e6bdf5f9cc4b0bb1d3d757889010`.
  [Official registry record](https://github.com/rust-lang/crates.io-index/blob/master/co/ok/cookie).
- [Exact API](https://docs.rs/cookie/0.18.4/cookie/struct.Cookie.html).
  Use the maintained request header iterator `split_parse`, and
  `value_trimmed` for one complete outer quote pair. No percent decoding,
  signed/encrypted jars, generated keys or new crypto.
- Required dependencies from the registry: time ^0.3.9 (no default
  features, std/parsing/formatting/macros), version_check ^0.9.4 (build).
  [Crate listing](https://docs.rs/crate/cookie/0.18.4).
- A compatible reviewed candidate is [time 0.3.55](https://docs.rs/crate/time/0.3.55),
  Rust 1.88 MSRV, checksum
  `cdb87b95ec50ddfa440816d227a17b2ccbdda963a316a727fda0fc4334f7d134`
  ([registry](https://github.com/rust-lang/crates.io-index/blob/master/ti/me/time)).
  Its required dependency constraints are deranged ^0.5.8, num-conv ^0.2.2,
  powerfmt ^0.2.0, time-core =0.1.9 and time-macros =0.2.32 for macros.
  [time-macros 0.2.32](https://docs.rs/crate/time-macros/0.2.32) in turn
  requires num-conv ^0.2.2 and time-core =0.1.9.
  version_check 0.9.5 is already locally cached; cookie and time are not.
  These are published constraints; actual resolved versions are recorded below.

## Compatibility and defensive refusal

Legacy uses Python SimpleCookie and passes only the selected morsel value
to a separate database verifier. Generated sessions are 32 random bytes
encoded as 43 URL-safe unpadded characters. The only session insert path
in the existing Python source is create_oauth_session.

The candidate restricts the HTTP header to ordinary ASCII cookie pairs with
a unique name and one header. It does not silently skip failed parses or
empty segments, does not interpret legacy reserved attributes as cookies,
and refuses unmatched quotes, escapes, nonstandard whitespace/value syntax
and duplicate names. A bounded header and exact generated token alphabet
prevent normalization into a different credential. Valid raw or single
balanced quoted session values and ordinary unrelated pairs preserve the
exact selected bytes. This is intentionally narrower than Python for
ambiguous/malformed inputs (including duplicate names and extra empty
segments), not a claim of full generic SimpleCookie compatibility.

The checked-in fictional fixture records actual legacy extractor results
and proposed parser outcomes. No result is a principal or session proof.
The parser stays inside a test-only module. A later independently reviewed
composition must reuse the shared private SHA-256 helper from token lane,
match the current user/session row on the exact trusted store, check
strict expiry and admission separately. Never let a parse or an unavailable
check authenticate.

## Actual resolver result (2026-12-30)

Off-fleet Mac Mini, existing Cargo 1.96.1, isolated source stubs and temporary
CARGO_HOME; no compilation, package source download or global cache change.
The two stub manifests matched the integrated manifests except for explicit
Rust 1.95 resolver compatibility and the new exact cookie pin. Running
`cargo update --workspace` locked seven additional packages to Rust 1.95
compatible versions: cookie 0.18.4, deranged 0.5.9, num-conv 0.2.2, powerfmt
0.2.1, time 0.3.55, time-core 0.1.9 and time-macros 0.2.32. The 38
existing package records (including sha2, subtle and serde derive) were
preserved without any registry record changes. The resolver generated the
45-package lock in 5.8 seconds. Its exact SHA-256 is
`907a18e637a5402e873195d87d66f702328a7884aa67be48f4a4fd78e9f8d1b5`.
No claim of a native build or the exact CI Rust 1.95 toolchain run.

## Native CI gate

On an approved off-fleet environment use the repository's Rust 1.95.0,
retain the generated lock and run:

```sh
cargo +1.95.0 metadata --locked --format-version 1 --manifest-path rust/userio-read-store/Cargo.toml
# Review the generated lock diff: cookie checksum, mandatory transitives,
# no unrelated package changes, no optional crypto feature activation.
cargo +1.95.0 test --locked --manifest-path rust/userio-read-store/Cargo.toml web_session_cookie
```

If metadata selects a different time patch, review its full constraints,
checksum, MSRV and source; use a precise update if necessary rather than
accept unknown drift. Preserve token lane's independently reviewed sha2
lock changes. Retain the actual resolver-generated lock and commit native test evidence
before integration. Do not download/build on the degraded runtime fleet.
