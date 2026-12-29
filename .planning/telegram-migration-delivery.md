# Cohesive native Telegram migration delivery (source only)

Base 66b1cd8411a4c490fef7e3b99233311baa2f481e includes latest main merged
into the prepared roadmap. Picked only actual migration work:

| Original | Delivery |
| --- | --- |
| 40544df | 5c5fff9 native typing actor |
| b283678 | e59dd92 common typing dispatch |
| 53ee3b7 | 90f000f registered username contact history |
| e1bdf51 | 9027d05 retire historical Node service unit, 44 path inventory |
| 2bc3bb3 | 3241385 native human read watermark |

No previous speculative group-defense or prototype-facade commit included.
Production core/native files were byte-identical to the original migration
branch before extra typed test fixtures. Only documentation merged
automatically with latest main.

Release provenance gap fixed: typing.rs and read_ack.rs are part of the
actual compiled runtime and copied source tree; include both in the
release installer hash manifest. Immutable revision-added handling
preserves older receipt compatibility. Test RED reproduced before fix;
existing three revision provenance tests and new one PASS. Actual
backend_recovery_hash_paths for 66b1cd8 and 3241385 excludes/includes those
two sources as appropriate. Historical Node release recovery remains.

Existing native Telegram workflow already builds cargo --locked and runs
cargo test --locked (all new Rust fixtures included). Add only a focused
Python migration/package test step and unchanged Node reference fixtures
in the same job; no new workflow or secondary build. Native typing fixture
now exercises exact megagroup topic and broadcast refusal byte mapping.
Native read fixture exercises messages/channels.ReadHistory and exact
GetPeerDialogs watermark bytes plus mismatched peer refusal. All Rust
fixtures remain NOT EXECUTED locally (rustc absent). Hosted compilation,
native conformance, packaging and exact CI SHA are mandatory next.

Local verification on the new base: Python 17/17 (typing 3, registered
username history 7, human read 4, legacy retirement 3), Node 6/6
(typing/read reference 4, username reference 2), exact release source
revision and 44-route inventory assertions PASS, git diff --check PASS.
The full pytest package/CI suite requires hosted dependencies; not claimed
as run here.

Remaining root blocker before further Node removal: run the existing
hosted native workflow on the exact integrated SHA and obtain actual
registered owner replacement conformance. Current container source and
installer are already Rust-only; no current process/traffic inspection
was performed. Legacy conditional core paths for unregistered accounts,
phone import, message action/media/admin, credential lifecycle, folders,
Dot callbacks, ownership fixture/rollback remain. Keep their exact
existing compatibility until either verified replacement or independently
demonstrated non-use; do not delete all Node source on the assumption a
Rust container exists. See telegram-node-route-retirement.md for all 44
paths, existing dates, and migration order. No provider calls, runtime
activation, configuration change, CI trigger, push or PR.
