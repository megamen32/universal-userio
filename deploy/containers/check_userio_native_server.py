#!/usr/bin/env python3
"""Verify the installed inactive native executable without running it.

This is packaging provenance only, never process identity, readiness or
permission to launch the server. No database or deployment input is read.
"""
import hashlib
import json
from pathlib import Path
import stat

EXECUTABLE = Path("/usr/local/bin/userio-native-server")


MANIFEST = Path("/opt/universal-userio/native-core-source/native-writer-sqlite-manifest.txt")


def verify_manifest(path, digest):
    path = Path(path)
    try:
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > 1024:
            raise RuntimeError("native SQLite build manifest unsafe")
        with path.open("rb") as stream:
            raw = stream.read(1025)
        if len(raw) > 1024:
            raise RuntimeError("native SQLite build manifest unsafe")
        lines = raw.decode("ascii").splitlines()
    except (OSError, UnicodeError) as error:
        raise RuntimeError("native SQLite build manifest unavailable") from error
    expected = [
        "sqlite_binding=libsqlite3-sys@0.35.0",
        "sqlite_linkage=static",
        "sqlite_runtime_metadata=compatible",
        f"native_server_sha256={digest}",
    ]
    if lines != expected:
        raise RuntimeError("native SQLite build manifest mismatch")


def check(path=EXECUTABLE, *, manifest=None):
    path = Path(path)
    try:
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o755:
            raise RuntimeError("inactive native executable missing or unsafe mode")
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            if stream.read(4) != b"\x7fELF":
                raise RuntimeError("inactive native executable is not ELF")
            digest.update(b"\x7fELF")
            while chunk := stream.read(1024 * 1024):
                digest.update(chunk)
    except OSError as error:
        raise RuntimeError("inactive native executable unavailable") from error
    digest = digest.hexdigest()
    if manifest is not None:
        verify_manifest(manifest, digest)
    return {"native_server_sha256": digest}


if __name__ == "__main__":
    print(json.dumps(check(manifest=MANIFEST)))
