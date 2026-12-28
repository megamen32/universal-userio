"""Hosted CI smoke for the locked Asterisk remote CLI, never a real PBX."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile

from asterisk_archive_input import LOADER, PREFIX, verify_cli


def loaded_libraries(trace: str, root: Path) -> set[str]:
    """Fail if the loader actually mapped or initialized a host library."""
    found = set()
    unresolved_sonames = set()
    for line in trace.splitlines():
        initialization = re.search(r"calling (?:init|fini):\s+(\S+)", line)
        mapping = re.search(r"file=(\S+)\s+\[\d+\];\s+generating link map", line)
        match = initialization or mapping
        if not match:
            continue
        name = match.group(1)
        if name == "linux-vdso.so.1":  # Kernel-supplied virtual object, never a file.
            continue
        if not re.search(r"\.so(?:\.|$)", Path(name).name):
            continue
        path = Path(name)
        if mapping and not initialization and path.parent == Path("."):
            # glibc describes the requested SONAME in this event, not the
            # resolved path. Require a later explicit bundled-path event.
            unresolved_sonames.add(path.name)
            continue
        if path.parent != root or path.name in {"", ".", ".."}:
            raise ValueError(f"outside locked library closure: {name}")
        found.add(path.name)
    if "libc.so.6" not in found or unresolved_sonames - found:
        raise ValueError("incomplete actual library load trace")
    return found


def smoke(root: Path, version: str) -> set[str]:
    """Check -V plus one read-only fake console exchange with a bounded timeout."""
    verify_cli(root, version)
    libs = (root / (PREFIX + "asterisk-libs")).resolve()
    binary = (root / (PREFIX + "asterisk")).resolve()
    command = [str(libs / LOADER), "--inhibit-cache", "--library-path", str(libs), str(binary)]
    request = "core show channels concise"
    response = b"USERIO_CLI_FIXTURE_OK\n"
    with tempfile.TemporaryDirectory(prefix="userio-cli-") as directory:
        work = Path(directory)
        socket_path = work / "asterisk.ctl"
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TERM": "dumb",
               "HOME": str(work), "LD_DEBUG": "libs,files"}
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server, \
                (work / "stdout").open("w+b") as out, (work / "stderr").open("w+b") as err:
            server.settimeout(10)
            server.bind(str(socket_path))
            server.listen(1)
            child = subprocess.Popen(command + ["-n", "-r", "-s", str(socket_path), "-x", request],
                                     cwd=work, env=env, stdin=subprocess.DEVNULL,
                                     stdout=out, stderr=err)
            try:
                connection, _ = server.accept()
                with connection:
                    connection.settimeout(5)
                    connection.sendall(b"fixture/1234/18.10.0\n")
                    received = bytearray()
                    while b"\0" not in received and len(received) < 1024:
                        data = connection.recv(1024)
                        if not data:
                            break
                        received.extend(data)
                    if received != b"cli quit after " + request.encode() + b"\0":
                        raise ValueError("unexpected Asterisk console fixture request")
                    connection.sendall(response)
                if child.wait(timeout=10) != 0:
                    raise ValueError("Asterisk remote CLI fixture exited nonzero")
                out.seek(0)
                if response.strip() not in out.read():
                    raise ValueError("Asterisk remote CLI did not receive fixture response")
                err.seek(0)
                libraries = loaded_libraries(err.read().decode("utf-8", "replace"), libs)
                if any(not (libs / name).is_file() for name in libraries):
                    raise ValueError("unrecorded Asterisk library loaded")
                return libraries
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    print("Asterisk isolated remote fixture:", ", ".join(sorted(smoke(args.root, args.version))))
