"""Explicit owner-supplied Hermes dispatcher input; never fetch private source.

The dispatcher is a private backend secretary worker, not a dependency of the
legacy Voice supervisor. Public source contexts must omit it. A private builder
or deployment operator may supply an immutable local artifact and its
independently recorded commit/SHA-256; this module validates that boundary, not
repository access, publication, or runtime credentials. The caller must keep
the artifact, any containing build context and resulting image private.
"""
from __future__ import annotations

import hashlib
import os
from pathlib import Path
import re
import stat

SOURCE_REPOSITORY = 'megamen32/hermes-unified-inbox'
SOURCE_PATH = 'scripts/userio_hermes_dispatcher.py'
RUNTIME_PATH = '/opt/userio-migration-deps/userio_hermes_dispatcher.py'
MAX_ARTIFACT_BYTES = 4 * 1024 * 1024


def read_pinned_dispatcher(artifact: Path, revision: str, sha256: str) -> tuple[bytes, dict]:
    """Read only an explicit regular file matching independently pinned identity.

    The caller obtains both pins from the authorized private producer; a
    digest computed from the same untrusted file is not independent proof.
    No Git checkout, network request, secret, or executable invocation is used.
    """
    if not isinstance(revision, str) or not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise ValueError('dispatcher revision must be an immutable 40-character commit id')
    if not isinstance(sha256, str) or not re.fullmatch(r'[0-9a-f]{64}', sha256):
        raise ValueError('dispatcher SHA-256 must be an independently pinned 64-character digest')
    # Avoid following a renamed or symlinked final component. Hash the bytes
    # read from the exact open descriptor, never a later reopened pathname.
    try:
        fd = os.open(artifact, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError:
        raise ValueError('dispatcher artifact must be a readable regular file') from None
    try:
        metadata = os.fstat(fd)
        if not stat.S_ISREG(metadata.st_mode) or not 0 < metadata.st_size <= MAX_ARTIFACT_BYTES:
            raise ValueError('dispatcher artifact must be a nonempty bounded regular file')
        with os.fdopen(fd, 'rb') as stream:
            fd = None  # stream owns the original descriptor now
            payload = stream.read(MAX_ARTIFACT_BYTES + 1)
            if len(payload) != metadata.st_size or len(payload) > MAX_ARTIFACT_BYTES:
                raise ValueError('dispatcher artifact changed while being read')
    finally:
        if fd is not None:
            os.close(fd)
    if hashlib.sha256(payload).hexdigest() != sha256:
        raise ValueError('dispatcher artifact SHA-256 differs from the pinned input')
    receipt = {'repository': SOURCE_REPOSITORY, 'source_path': SOURCE_PATH,
               'revision': revision, 'sha256': sha256, 'size': len(payload)}
    return payload, receipt


def verify_runtime_dispatcher(artifact: Path, revision: str, sha256: str) -> dict:
    """Return only non-secret identity for a mounted private runtime artifact."""
    _payload, receipt = read_pinned_dispatcher(artifact, revision, sha256)
    return receipt



def main():
    import argparse
    import json

    parser = argparse.ArgumentParser(description='Verify a private runtime dispatcher without printing source')
    parser.add_argument('--artifact', type=Path, default=Path(RUNTIME_PATH))
    parser.add_argument('--revision', required=True)
    parser.add_argument('--sha256', required=True)
    args = parser.parse_args()
    print(json.dumps(verify_runtime_dispatcher(args.artifact, args.revision, args.sha256), sort_keys=True))


if __name__ == '__main__':
    main()
