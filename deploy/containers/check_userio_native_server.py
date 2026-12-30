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


def check(path=EXECUTABLE):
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
    return {"native_server_sha256": digest.hexdigest()}


if __name__ == "__main__":
    print(json.dumps(check()))
