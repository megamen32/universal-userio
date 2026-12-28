# Distribution evidence for the locked Asterisk CLI

The scoped public core and Asterisk provenance CI demonstrate neither a
redistributable full Voice image nor permission to publish one. No package
visibility change, release activation or binary publication is permitted based
solely on these checks or this metadata validator.

The archive lock currently covers 27 binary packages and 25 unique Debian
source package versions, not just the libraries visible to eager loader
resolution. In particular, the executable/library extractor intentionally
omits the Debian copyright docs; a source hash in that lock is not delivery
of source files or notices. This checklist is engineering evidence, not
legal advice or legal clearance.

Before an owner considers distributing the full image, independently obtain
and verify the actual exact source inventories (.dsc and all its components),
copyright notices (including Debian common-license references or resolved
document aliases), and applicable license text for all distributed components.
Preserve the exact source bytes or the approved corresponding-source delivery
mechanism, verify its completeness and accessibility, and preserve notices in
the final distribution. Record actual image digest and bind the evidence to
the delivered artifact. The dedicated CLI scope here does not inventory Python,
ffmpeg/eSpeak, Himalaya's complete dependency tree, base OS packages, the
Secretary adapter, Hermes dispatcher, or any other private component. Those
require their own artifact/provenance and distribution reviews; private
components must stay private unless their owner separately approves otherwise.
Runtime ABI, security support and publication authorization are also separate.

## Metadata contract

`scripts/voice_distribution_evidence.py` compares a supplied receipt with
independently verified expected metadata. It never fetches files, uses a
network, executes binaries, or changes releases. Do not construct the expected
metadata by copying the candidate receipt: the independent review must derive
it from actual verified files, signed archive metadata and the intended image.
The tool checks shape, identity and completeness against those inputs, not
their authenticity or possession. A successful output is explicitly
`metadata_valid: true, publication_authorized: false`.

The receipt object contains:
- `schema: 1`, `scope: "locked-debian-asterisk-cli"`
- `artifact_sha256` (64 lowercase hex characters, exact intended image
  digest without the `sha256:` prefix) and `lock_sha256` (exact lock bytes)
- `sources`: an array covering every unique locked source name/version.
  Each entry has `name`, `version`, `dsc` and `files`. The latter two
  hold entries `{"filename": "...", "sha256": "...", "size": 1}` (positive
  byte size; `dsc` is one entry, `files` is the complete member list).
- `packages`: an array covering every locked binary package. Each entry
  has `package`, `version`, `architecture`, `deb_sha256`,
  `source_name`, `source_version`, `notice` and `licenses`.
  Notice is `{"path": "notices/PACKAGE/copyright", "sha256": "..."}`.
  Licenses is a nonempty array of reviewed text identities
  `{"id": "REVIEWED-ID", "path": "licenses/REVIEWED-ID.txt", "sha256": "..."}`.
  These are canonical evidence-bundle names, not an instruction to copy from
  arbitrary paths or a claim that one text covers all applicable terms.

`--expected-sources` and `--expected-packages` are independent arrays
with those same shapes; their derivation and digest provenance must be
retained separately. Do not submit secrets or source/binary bytes to the
validator. Use only locally authorized metadata.

    python3 -B scripts/voice_distribution_evidence.py \
      --lock deploy/containers/asterisk-debian-amd64.lock.json \
      --receipt /path/to/receipt.json \
      --expected-artifact-sha256 "$EXPECTED_IMAGE_SHA256" \
      --expected-sources /path/to/independently-verified-sources.json \
      --expected-packages /path/to/independently-verified-packages.json

The lightweight unit tests use the exact tracked lock and synthetic evidence
only. They never download, publish, or install anything:

    python3 -B -m unittest discover -s tests -p test_voice_distribution_evidence.py

Official references: [Asterisk licensing](https://docs.asterisk.org/About-the-Project/License-Information/),
[Debian packaging copyright documentation](https://www.debian.org/doc/debian-policy/ch-docs.html),
[Debian Snapshot](https://snapshot.debian.org/). Metadata alone does not
replace corresponding source distribution and license review.
