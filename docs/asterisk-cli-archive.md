# Asterisk remote CLI input proposal (internal source only)

Observed existing CLI: Asterisk 18.10.0~dfsg+~cs6.10.40431411-2.
Debian package epoch 1, first signed sid archive snapshot with this amd64
package 20220212T214116Z. The lock records Release/index and package SHA256,
source .dsc and corresponding component source checksums, and recursive runtime
library packages (27 packages, 20,807,124 download bytes). Debconf and PBX
modules/config/sounds are deliberately not installed: CLI extraction only.

Hosted CI only:

    PYTHONPATH=scripts python3 -B -m unittest discover -s tests -p test_asterisk_archive_input.py
    python3 -B scripts/asterisk_archive_input.py --lock deploy/containers/asterisk-debian-amd64.lock.json --output /some/new/isolated-input-dir --keyring /path/to/trusted-debian-archive-keyring.gpg

The historical InRelease must verify with independently trusted Debian archive
keys (actual signature fingerprints
0146DC6D4A0B2914BDED34DB648ACFD622F3D138 and
A7236886F3CCCAAD148A27F80E98404D386FA1D9). Do not use an untrusted key downloaded
from the same archive, disable signature checks, or substitute another snapshot.
The current authenticated Debian keyring no longer has the first historical
signing key. Verification requires a successful GnuPG GOODSIG and VALIDSIG
for the exact second subkey and the Debian 11 primary fingerprint
1F89983E0081FDE018F3CC9673A4F27B8DD47936 (see
https://ftp-master.debian.org/keys.html). A nonzero gpgv status is accepted
only when the sole error is the known first signer's missing public key;
bad, expired, revoked or unexpected signatures fail closed.
The local development fixture runner had no independently trusted Debian keyring,
so signature validation and generation were not run there. Exact index and package metadata hashes were read from official
Debian HTTPS snapshot.

Output: asterisk-input.json and context-relative files mapping expected by
the portable context assembler. All paths are regular file bytes with explicit
SHA256. Generator verifies signed index, package digest, amd64 format and
allowlisted CLI/library paths. No host ldd, installed binaries, maintainer
scripts, service starts or PBX socket. It checks bundled loader eager
resolution and exact version before writing receipt.

Do not use the legacy plain LD_LIBRARY_PATH wrapper with this input.
These Debian 2022 packages contain libc6 2.33 and OpenSSL 1.1. Use dedicated
library/loader root, not system paths or ldconfig; version-only invocation:

    /opt/userio-migration-deps/asterisk-libs/ld-linux-x86-64.so.2 --inhibit-cache --library-path /opt/userio-migration-deps/asterisk-libs /opt/userio-migration-deps/asterisk -V

The CI smoke checks both portable and legacy base images without network,
using a fake Unix console and actual complete loader trace. It also executes
the shared wrapper's version check. This is not a full runtime image test. Asterisk's
remote console may also perform dynamic NSS/module lookups; the eager-loader
check does not demonstrate these are isolated. A socket-free or fully isolated
synthetic fake remote-console protocol fixture must prove the intended CLI
boundary and no mixed-library loads before release. If a truly isolated
runtime cannot be demonstrated in the existing image, use a dedicated matching
Debian stage/container contract rather than broadening the old LD_LIBRARY_PATH.
Do not start a PBX or call a real recipient for acceptance.

This old version reproduces observed CLI identity, not current security support
or compatibility with the deployed server. It is not approval to deploy an
old unsupported release. Actual CLI equivalence, runtime security/ABI and
licensing are separate holds. Upstream Asterisk is GPL-2.0 plus component
licenses. The lock identifies exact Debian source package/component checksums,
plus source package versions for the libraries. Before redistributing binaries,
supply applicable copyright/license notices and corresponding sources under
their respective licenses; links/checksums alone do not prove compliance.
Do not publish binary artifacts from this proposal without that release review.
