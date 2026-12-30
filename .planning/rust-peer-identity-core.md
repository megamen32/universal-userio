# Persisted peer identity migration

Baseline: 66b1cd8411a4c490fef7e3b99233311baa2f481e. Move the provider branching of
`contact_keys.peer_conversation_key` to the shared Rust core. This is the
canonical persisted key used by four real call sites: service.receive (291),
inbound_connector (98), Store.ingest_history_page (2667), and
Store.ensure_contact_conversation (2901). Keep exact historical distinctions
(including mail vs email, source case, account prefixes, and native SMS).
Phone-specific key routing, SMS/native address normalization, database
lookup, contact aliases, mail parseaddr and deterministic SHA IDs remain
unchanged. No network or database work is introduced.

First cutover uses the existing in-process core binding under reviewed
operation `peer.conversation_key`. Its input is the typed PeerLexemes:
source/account_ref/peer_id/sender after Python strip, sender_folded after
casefold, telegram_numeric_peer after lstrip("-").isdigit(), native_sms.
The result is a single string key. The only Python call site to replace is
the shared contact_keys function body: keep lexical preparation and send
that DTO into the same shared evaluate binding, so all four users migrate
together. User-facing RPC is not needed. No runtime switch in this patch.
The integration owner adds pub mod peer_identity and operation dispatch
after compiling and checking fixture parity; existing crate dependencies
suffice.

Unicode lexical operations are deliberately not approximated by Rust
lowercase, is_numeric, ASCII digit or default trim. The fixture proves
stable unusual identities: Straße casefold, Greek final sigma, dotted I,
superscript digits, Roman numeral rejected by Python isdigit, Arabic digits,
and C0 separators consumed by Python strip. Production Docker uses Python
3.12 (Unicode 15); the development executable here reports Unicode 16.
Version drift is real: Python 3.13/Unicode 16 knows U+1C89 and folds it to
U+1C8A; the older version does not know that mapping. Do not silently
regenerate persisted keys using a different version. The final Python-free
cutover should pin Unicode version to the previous runtime, generate or use
reviewed exact casefold/digit/whitespace data, test the entire lexical
domain against that runtime and migrate existing data only under an
explicit plan. Keeping the caller's lexemes at this stage avoids semantic
drift across supported Python versions, while moving all provider selection
and key formatting into Rust.

35 fixture keys were generated from the real Python function. Run:
`PYTHONPATH=src python3 tests/test_rust_core_peer_identity_reference.py`.
After adding the module to the consolidated crate, run once alongside the
other core slices: `cargo test --manifest-path rust/userio-core/Cargo.toml`.
Rust module is source-only until the consolidated compiler and parity run.
