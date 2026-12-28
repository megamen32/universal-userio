"""Generate a CLI-only Asterisk input from one authenticated Debian snapshot.

Run on the isolated Linux/amd64 CI builder, not a PBX host. No package is
installed or started. The caller must supply a trusted Debian archive keyring.
"""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import lzma
from pathlib import Path, PurePosixPath
import posixpath
import re
import subprocess
import tarfile
import tempfile
import urllib.request

PREFIX = "deploy/containers/external/"
BINARY = "usr/sbin/asterisk"
LIB_DIRS = {"lib/x86_64-linux-gnu", "usr/lib/x86_64-linux-gnu", "lib64"}
LOADER = "ld-linux-x86-64.so.2"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def verified(data, expected, size=None):
    if (size is not None and len(data) != size) or sha(data) != expected:
        raise ValueError("archive input digest or size mismatch")
    return data


def package_index(data):
    result = {}
    for stanza in lzma.decompress(data).decode("utf-8").split("\n\n"):
        fields = dict(line.split(": ", 1) for line in stanza.splitlines()
                      if not line.startswith(" ") and ": " in line)
        if "Package" in fields:
            result.setdefault(fields["Package"], []).append(fields)
    return result


def checked_package(record, index):
    matches = [row for row in index.get(record["Package"], [])
               if all(row.get(k) == record[k] for k in
                      ("Package", "Version", "Architecture", "Filename", "Size", "SHA256"))]
    if len(matches) != 1 or record["Architecture"] not in {"amd64", "all"}:
        raise ValueError("package lock does not match signed index")
    row = matches[0]
    source = row.get("Source", row["Package"] + " (" + row["Version"] + ")")
    if record["Source"] != source or not re.fullmatch(r"pool/main/[A-Za-z0-9+./_~-]+\.deb", record["Filename"]):
        raise ValueError("invalid package provenance")
    if ".." in PurePosixPath(record["Filename"]).parts:
        raise ValueError("unsafe package path")
    return row


def archive_path(value):
    path = PurePosixPath(value)
    if path.is_absolute() or ".." in path.parts:
        raise ValueError("unsafe archive member")
    return path.as_posix()


def link_path(name, target, hardlink=False):
    if target.startswith("/"):
        target = target.lstrip("/")
    elif not hardlink:
        target = posixpath.join(posixpath.dirname(name), target)
    target = posixpath.normpath(target)
    return archive_path(target)


def wanted(name):
    p = PurePosixPath(name)
    return (name == BINARY or
            (p.parent.as_posix() in LIB_DIRS and
             re.fullmatch(r"[a-zA-Z0-9_+.-]+\.so(?:\.[a-zA-Z0-9_.-]+)?", p.name)))


def extract_members(raw_tar, regular, links):
    """Read only allowlisted paths, never extract or follow host symlinks."""
    with tarfile.open(fileobj=io.BytesIO(raw_tar), mode="r:") as archive:
        for member in archive:
            name = archive_path(member.name)
            if not wanted(name):
                continue
            if name in regular or name in links:
                raise ValueError("duplicate locked archive member")
            if member.isfile():
                regular[name] = archive.extractfile(member).read()
            elif member.issym() or member.islnk():
                links[name] = link_path(name, member.linkname, member.islnk())
            else:
                raise ValueError("unexpected archive object at executable/library path")


def resolve(name, regular, links):
    seen = set()
    while name in links:
        if name in seen:
            raise ValueError("cyclic archive alias")
        seen.add(name)
        name = links[name]
    if name not in regular:
        raise ValueError("missing locked archive alias target")
    return regular[name]


def amd64_elf(data):
    # ELF64 little-endian e_machine=EM_X86_64. This is format validation;
    # dynamic dependency resolution and version are separately checked in CI.
    return (len(data) >= 20 and data[:6] == bytes.fromhex("7f454c460201")
            and data[18:20] == bytes.fromhex("3e00"))


def materialize(regular, links):
    names = set(regular) | set(links)
    if BINARY not in regular or not amd64_elf(regular[BINARY]):
        raise ValueError("missing or non-amd64 Asterisk binary")
    files = {PREFIX + "asterisk": regular[BINARY]}
    for name in sorted(names - {BINARY}):
        payload = resolve(name, regular, links)
        if not amd64_elf(payload):
            raise ValueError("non-amd64 library in locked closure")
        path = PREFIX + "asterisk-libs/" + PurePosixPath(name).name
        if path in files and files[path] != payload:
            raise ValueError("conflicting library basename")
        files[path] = payload
    if PREFIX + "asterisk-libs/" + LOADER not in files:
        raise ValueError("locked loader is missing")
    return files


def fetch(url, limit):
    with urllib.request.urlopen(url, timeout=60) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise ValueError("archive input exceeds locked size")
    return data


# Official Bullseye archive certificate (ftp-master.debian.org/keys.html)
# and its signing subkey observed in this exact SHA256-pinned InRelease.
DEBIAN_PRIMARY = "1F89983E0081FDE018F3CC9673A4F27B8DD47936"
DEBIAN_SIGNER = "A7236886F3CCCAAD148A27F80E98404D386FA1D9"
RETIRED_SIGNER = "0146DC6D4A0B2914BDED34DB648ACFD622F3D138"


def verify_release_status(returncode, status):
    """Require a successful trusted signature, including on a dual-signed snapshot.

    The only tolerated nonzero gpgv result is the independently verified
    Bullseye signature plus the expected historical signature whose public
    key is no longer present in the authenticated distro keyring.
    """
    rows = [line[len("[GNUPG:] "):].split() for line in status.splitlines()
            if line.startswith("[GNUPG:] ")]
    if not rows or any(not row for row in rows):
        raise ValueError("missing Debian signature verification status")
    invalid = {"BADSIG", "EXPSIG", "EXPKEYSIG", "REVKEYSIG", "NODATA",
               "BADARMOR", "ERROR", "FAILURE"}
    if any(row[0] in invalid for row in rows):
        raise ValueError("invalid Debian archive signature")
    valid = [row for row in rows if row[0] == "VALIDSIG"]
    good = [row for row in rows if row[0] == "GOODSIG"]
    if (len(valid) != 1 or len(valid[0]) != 11 or
            valid[0][1] != DEBIAN_SIGNER or valid[0][-1] != DEBIAN_PRIMARY or
            len(good) != 1 or len(good[0]) < 2 or
            good[0][1] not in {DEBIAN_SIGNER, DEBIAN_SIGNER[-16:]}):
        raise ValueError("missing exact trusted Debian Bullseye signature")
    errors = [row for row in rows if row[0] == "ERRSIG"]
    missing = [row for row in rows if row[0] == "NO_PUBKEY"]
    if returncode == 0 and not errors and not missing:
        return
    if (returncode == 2 and len(errors) == len(missing) == 1 and
            len(errors[0]) == 8 and
            errors[0][1] == RETIRED_SIGNER[-16:] and
            errors[0][6] == "9" and errors[0][7] == RETIRED_SIGNER and
            missing[0] == ["NO_PUBKEY", RETIRED_SIGNER[-16:]]):
        return
    raise ValueError("unexpected Debian signature verification failure")


def signed_index(lock, keyring, scratch):
    root = lock["snapshot"] + "/dists/" + lock["suite"] + "/"
    release = verified(fetch(root + "InRelease", 1_000_000), lock["inrelease_sha256"])
    release_path = scratch / "InRelease"
    release_path.write_bytes(release)
    verification = subprocess.run(
        ["gpgv", "--status-fd", "1", "--keyring", str(keyring), str(release_path)],
        stdout=subprocess.PIPE, text=True, timeout=30)
    verify_release_status(verification.returncode, verification.stdout)
    index_name = "main/binary-amd64/Packages.xz"
    checksums = release.decode("utf-8").split("SHA256:\n", 1)[1]
    matches = [line.split() for line in checksums.splitlines() if line.endswith(" " + index_name)]
    if len(matches) != 1 or matches[0][0] != lock["packages_index_sha256"]:
        raise ValueError("signed release disagrees with index lock")
    size = int(matches[0][1])
    return package_index(verified(fetch(root + index_name, size),
                                  lock["packages_index_sha256"], size))


def check_resolution(report, library_root):
    root = PurePosixPath(library_root)
    found = set()
    for line in report.splitlines():
        line = line.strip()
        if not line:
            continue
        if re.fullmatch(r"linux-vdso\.so\.1 \(0x[0-9a-fA-F]+\)", line):
            continue
        match = re.fullmatch(r"(?:[^ ]+ => )?([^ ]+) \(0x[0-9a-fA-F]+\)", line)
        if not match:
            raise ValueError("unresolved or unexpected dynamic loader result")
        path = PurePosixPath(match.group(1))
        if path.parent != root or path.name in {"", ".", ".."}:
            raise ValueError("dynamic loader resolved outside locked libraries")
        found.add(path.name)
    if not found or not {"libc.so.6", LOADER}.issubset(found):
        raise ValueError("incomplete loader resolution")
    return sorted(found)


def verify_cli(output, expected_version):
    """Hosted CI only: list actual eager dependencies, then run version only."""
    lib = (output / (PREFIX + "asterisk-libs")).resolve()
    binary = (output / (PREFIX + "asterisk")).resolve()
    loader = lib / LOADER
    command = [str(loader), "--inhibit-cache", "--library-path", str(lib)]
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(output.resolve())}
    report = subprocess.check_output(command + ["--list", str(binary)], env=env,
                                     text=True, timeout=15)
    resolved = check_resolution(report, str(lib))
    result = subprocess.check_output(command + [str(binary), "-V"], env=env,
                                     text=True, timeout=15).strip()
    if result != expected_version:
        raise ValueError("unexpected Asterisk CLI version")
    return resolved


def generate(lock_path, output, keyring):
    lock = json.loads(lock_path.read_text())
    if lock["schema"] != 1 or lock["architecture"] != "amd64" or output.exists():
        raise ValueError("fresh output and supported lock required")
    if not keyring.is_file():
        raise ValueError("trusted Debian archive keyring is required")
    with tempfile.TemporaryDirectory(prefix="asterisk-lock-") as directory:
        scratch = Path(directory)
        index = signed_index(lock, keyring, scratch)
        regular, links = {}, {}
        # No dpkg install, maintainer scripts, service or host dependency discovery.
        for record in lock["packages"]:
            checked_package(record, index)
            path = scratch / "input.deb"
            size = int(record["Size"])
            path.write_bytes(verified(fetch(lock["snapshot"] + "/" + record["Filename"], size),
                                      record["SHA256"], size))
            raw = subprocess.check_output(["dpkg-deb", "--fsys-tarfile", str(path)])
            extract_members(raw, regular, links)
        files = materialize(regular, links)
        output.mkdir()
        for name, data in files.items():
            dest = output / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
            dest.chmod(0o755 if name.endswith(("/asterisk", "/" + LOADER)) else 0o644)
        resolved = verify_cli(output, lock["expected_cli_version"])
        receipt = {"schema": 1, "lock_sha256": sha(lock_path.read_bytes()),
                   "loader_resolution": resolved, "cli_version": lock["expected_cli_version"],
                   "architecture": lock["architecture"], "source": lock["asterisk_source"],
                   "asterisk_version": lock["asterisk_version"], "files": {
                       name: sha(data) for name, data in sorted(files.items())}}
        (output / "asterisk-input.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lock", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--keyring", type=Path, required=True)
    args = parser.parse_args()
    generate(args.lock, args.output, args.keyring)
