# Unicode 15.0.0 default full casefold data

Source: Unicode Consortium official repository, revision `243a758f24ad7d9a900235c580d3ac97de8668e8`, path `unicodetools/data/ucd/15.0.0/CaseFolding.txt`.

- Source blob: `65aa0fcd6b32a37d87704b36fca15d6492cfdac0` (84,690 bytes).
- Source SHA-256: `cdd49e55eae3bbf1f0a3f6580c974a0263cb86a6a08daa10fbf705b4808a56f7`.
- The original bytes are stored in three ordered line-boundary pieces: `CaseFolding.txt` (first 550 lines, original basename retained for revision-aware provenance), `CaseFolding.part2.txt` (next 550), and `CaseFolding.part3.txt` (remainder). Concatenating the bytes in that order reconstructs the exact original blob, size and digest above; no piece alone is the complete upstream file.
- Original header: Unicode 15.0.0, dated 2022-02-02, copyright Unicode, Inc.
- Associated Unicode License V3: same repository revision `LICENSE`, blob `d7e7973c2fd6f2586a8999a69dc21e39af26be0f`, SHA-256 `fe5c62b543e287981db198f2acfa0ca732d12591a1024536dc8fd85dacd77104`; preserved unmodified beside data.
- Official source: https://github.com/unicode-org/unicodetools/blob/243a758f24ad7d9a900235c580d3ac97de8668e8/unicodetools/data/ucd/15.0.0/CaseFolding.txt
- Official notice: https://github.com/unicode-org/unicodetools/blob/243a758f24ad7d9a900235c580d3ac97de8668e8/LICENSE

The checked-in Rust table uses only C/F (Common/Full) rows; it does not use Simple or Turkic mappings. Unlisted scalars map to themselves. The generator and reference tests are `tests/test_rust_search_raw_normalize_reference.py`. The production reference is CPython 3.12 with Unicode 15.0.0; older local interpreters cannot certify newly assigned scalars.

NFKC dependency must be pinned `unicode-normalization=0.1.22` (Unicode 15.0.0, registry SHA-256 `5c5713f0fc4b5db668a2ac63cdb7bb4469d8c9fed047b1d0292cc7b0ce2ba921`). The Rust test asserts the actual library `UNICODE_VERSION`. No dependency is downloaded by generation or runtime.
