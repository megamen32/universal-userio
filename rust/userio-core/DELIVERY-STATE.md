# First execution/state core slice: record a delivery reconciliation

Reference: eaa6ce74c26cbf0386f5272035400456b3c8c76b,
`src/universal_userio/store.py::record_draft_delivery_reconciliation`
(3895 onwards), called from `service.py::reconcile_draft_delivery`
after provider read and its guarded approve/release attempt. This is the
first pure state slice of the [core roadmap](../../.planning/rust-migration-core.md),
not a new provider retry mechanism or an activated Rust storage owner.

`delivery_state::reconcile_record` receives the immutable already-read and
normalized draft row, the optional exact worker lease, original expected
attempt generation, one captured clock value, original provider outcome
and canonical evidence payload. It computes the typed row write
(None/Metadata/MarkDeliveryUnknown), resultant draft state, stale reason,
and exact audit event. It does not submit, approve, release, mutate a
provider, parse a provider receipt, claim a lease, query a DB, choose retry,
or obtain a clock. That preserves the existing effect boundary.

The current Store owns the exact receipt agreement for an already-approved
draft, the non-submitted state agreement for an already-proposed draft and
the fencing comparison (generation first, then lease ownership/strict expiry).
It increments attempts only for an automatic allowed check; preserves
generation, receipt and delivery state; records all stale checks without
changing the row. A terminal-unknown request with prior sending applies
only the existing guarded WHERE status='sending' update: if the live row
is already unknown or an already approved matching outcome, the original
SQL performs no row write but still records a non-stale audit. Preserve
that subtle behavior rather than introducing a new failure/acceptance policy.
The payload supplied to Rust is the existing canonical JSON encoding after
carrying native_claim and whatsapp_connector_claim forward. This slice does
not recreate that encoder, provider status or retry policy.

## Evidence

`tests/test_rust_delivery_state_reference.py` runs the actual existing Python
Store on a disposable SQLite DB, populates synthetic row/lease inputs,
records the outcome and queries the resulting row and audit. It regenerates
the reference TSV and asserts byte-for-byte equality with the checked-in
fixture (22 cases). The Rust integration test in
`tests/delivery_state.rs` checks each actual reference case for final row,
row-write mode, stale reason and audit fields, plus an integer overflow
boundary (no wrapped SQLite INTEGER write). The Python reference test and
six existing targeted delivery reconciliation tests passed on server88,
no Rust compiler is installed there; the Rust tests are **not executed
locally**. The integrated core crate now exports `pub mod delivery_state;` and
`delivery.record_reconciliation` through the same command envelope as the
read validators. Run the full hosted integration compile and
`cargo test --manifest-path rust/userio-core/Cargo.toml --test delivery_state`.
Do not claim Rust parity until that run passes.

## Integration path (next state slice, not an independent service)

1. Retain the Python transaction and provider admission/approval/readback
   as the effect owner while the new Rust decision is compared only on
   synthetic reference snapshots. Use the same typed boundary for all
   providers; the transition has no channel/provider-specific branch.
2. In the actual Rust repository transaction owner, read the exactly
   authorized owner/draft row and lease inside BEGIN IMMEDIATE; convert
   persisted NULL/default/string fields and existing evidence composition
   to the typed inputs once. Call the pure transition, apply precisely
   the returned write mode under the same row/status predicates, then append
   its audit event in the same transaction. Preserve generation/lease fences,
   exact current receipt, timestamps and old evidence on denied metadata
   updates. Commit atomically or roll back both. No provider traffic while
   holding the SQLite lock. This does not add a per-provider tool or service.
3. Prove Python/Rust repository parity for stale leases, stale generations,
   already-approved receipt mismatch, not-submitted state, terminal
   uncertainty, late verified receipt, metadata and audit retention, rollback
   and crash. Only after reference and transaction parity run, delegate the
   actual existing command family to the Rust owner under one writer and
   retain the old source until verified cutover. No automatic reply/approval
   or retry is authorized by this transition.

The next migration reuses `RowWrite` and `AuditEvent` as transaction DTOs
rather than inventing another persistence policy. Neither this slice nor a
green pure test completes the Rust rewrite of UserIO core.
