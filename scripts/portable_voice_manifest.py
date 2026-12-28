"""Generate the legacy portable release manifest from explicit, pinned inputs.

The caller supplies an independently verified Asterisk artifact receipt and the
published, digest-pinned Secretary adapter. This module neither reads a host
installation nor fetches a private repository, and does not authorize publishing
those artifacts. The existing runtime manifest schema is preserved.
"""
import argparse
import hashlib
import json
import os
import re
import stat
import tarfile
import tempfile
import io
from pathlib import Path, PurePosixPath


EXTERNAL = "deploy/containers/external/"
MANIFEST = "deploy/containers/portable-release.json"
ADAPTER = EXTERNAL + "agentcall_secretary_voice.py"
ASTERISK = EXTERNAL + "asterisk"
LIBRARIES = EXTERNAL + "asterisk-libs/"
MODULES = "src/universal_userio/voice/"
ASTERISK_LOCK = "deploy/containers/asterisk-debian-amd64.lock.json"
DEPENDENCIES = frozenset(("deploy/containers/requirements.txt",
                          "deploy/containers/requirements-portable-voice.txt"))


def _sha(data):
    return hashlib.sha256(data).hexdigest()


def _revision(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-f0-9]{40}", value):
        raise ValueError("expected a full immutable source revision")


def _digest(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-f0-9]{64}", value):
        raise ValueError("expected a lowercase SHA256")


def _asterisk_path(name):
    if name == ASTERISK:
        return True
    if not isinstance(name, str) or not name.startswith(LIBRARIES):
        return False
    basename = name.removeprefix(LIBRARIES)
    return bool(re.fullmatch(r"[A-Za-z0-9_.+-]+[.]so(?:[.][A-Za-z0-9_.+-]+)?", basename))


def _generated(name):
    return (name == EXTERNAL.rstrip("/") or name.startswith(EXTERNAL)
            or name in (MANIFEST, "deploy/containers/release.json"))


def _safe_name(name):
    path = PurePosixPath(name)
    if not name or path.is_absolute() or ".." in path.parts or str(path) != name or chr(92) in name:
        raise ValueError("invalid archive or artifact path")


def build_manifest(*, revision, tracked_files, adapter_revision, adapter_sha256,
                   adapter_payload, asterisk_files, expected_asterisk):
    """Canonical bytes with the exact installed manifest keys, no host I/O."""
    _revision(revision)
    _revision(adapter_revision)
    _digest(adapter_sha256)
    if not adapter_payload or _sha(adapter_payload) != adapter_sha256:
        raise ValueError("published Secretary adapter digest differs")
    for name in tracked_files:
        _safe_name(name)
        if _generated(name):
            raise ValueError("generated/private input present in tracked source")
    if not DEPENDENCIES.issubset(tracked_files):
        raise ValueError("portable dependency inputs missing")
    modules = {name: _sha(data) for name, data in tracked_files.items()
               if name.startswith(MODULES) and name.endswith(".py")}
    if MODULES + "agentcall_realtime_bridge.py" not in modules:
        raise ValueError("portable voice engine missing")
    if (set(asterisk_files) != set(expected_asterisk) or ASTERISK not in asterisk_files
            or not any(name.startswith(LIBRARIES) for name in asterisk_files)):
        raise ValueError("exact Asterisk artifact closure missing")
    for name, data in asterisk_files.items():
        if not _asterisk_path(name):
            raise ValueError("unexpected Asterisk artifact path")
        _digest(expected_asterisk[name])
        if not data or _sha(data) != expected_asterisk[name]:
            raise ValueError("Asterisk artifact digest differs")
    release = {
        "revision": revision, "adapter_revision": adapter_revision,
        "adapter_sha256": adapter_sha256, "modules": modules,
        "dependency_inputs": {name: _sha(tracked_files[name]) for name in DEPENDENCIES},
        "asterisk_client": dict(expected_asterisk),
        "external_services": ["Secretary SDK", "STT", "TTS", "UserIO API/MCP"],
    }
    return json.dumps(release, sort_keys=True).encode()


def tracked_inputs(archive, revision):
    """Read only public manifest inputs from a caller-verified git archive."""
    _revision(revision)
    selected = {}
    seen = set()
    with tarfile.open(fileobj=archive, mode="r:") as tar:
        for member in tar:
            name = member.name.rstrip("/")
            _safe_name(name)
            if _generated(name):
                raise ValueError("generated/private input present in tracked archive")
            if name in seen:
                raise ValueError("duplicate tracked archive path")
            seen.add(name)
            if name in DEPENDENCIES or name == ASTERISK_LOCK or (name.startswith(MODULES) and name.endswith(".py")):
                if not member.isfile():
                    raise ValueError("manifest source input is not a regular file")
                selected[name] = tar.extractfile(member).read()
        if tar.pax_headers.get("comment") != revision:
            raise ValueError("git archive revision differs")
    return selected


def assemble_context(archive, destination, *, revision, manifest, adapter_payload, asterisk_files):
    """Write the explicit private assembly context, never a public artifact."""
    source = tracked_inputs(archive, revision)
    release = json.loads(manifest)
    if manifest != build_manifest(
        revision=revision, tracked_files=source,
        adapter_revision=release["adapter_revision"], adapter_sha256=release["adapter_sha256"],
        adapter_payload=adapter_payload, asterisk_files=asterisk_files,
        expected_asterisk=release["asterisk_client"],
    ):
        raise ValueError("release manifest differs from explicit inputs")
    archive.seek(0)
    with tarfile.open(fileobj=archive, mode="r:") as tracked, tarfile.open(
        fileobj=destination, mode="w", format=tarfile.PAX_FORMAT,
        pax_headers={"comment": revision},
    ) as target:
        for member in tracked:
            name = member.name.rstrip("/")
            selected = (name.startswith(("src/", "scripts/", "deploy/containers/"))
                        or name in ("src", "scripts", "deploy/containers",
                                    "Dockerfile", "pyproject.toml", ".dockerignore"))
            if not selected:
                continue
            if not (member.isfile() or member.isdir()):
                raise ValueError("private context source is not a file or directory")
            target.addfile(member, tracked.extractfile(member) if member.isfile() else None)
        additions = {ADAPTER: adapter_payload, MANIFEST: manifest, **asterisk_files}
        for name, data in sorted(additions.items()):
            member = tarfile.TarInfo(name)
            member.size = len(data)
            member.mode = 0o644
            target.addfile(member, io.BytesIO(data))


def _write_private_context(output, archive, **kwargs):
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as target:
            temporary = Path(target.name)
            assemble_context(archive, target, **kwargs)
        # Never overwrite an existing operator artifact, including a symlink.
        os.link(temporary, output)
        digest = hashlib.sha256()
        with temporary.open("rb") as data:
            for chunk in iter(lambda: data.read(1024 * 1024), b""):
                digest.update(chunk)
        return digest.hexdigest()
    finally:
        if temporary is not None:
            temporary.unlink()


def _read_regular(path):
    """An explicitly supplied artifact, never a host search or symlink target."""
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError("artifact is not a regular file")
        return stream.read()


def checked_asterisk_receipt(receipt, tracked_source):
    """Bind the explicit operator receipt to the exact source archive lock.

    This checks provenance metadata and the recorded resolver closure. It
    does not turn an unauthenticated receipt into proof of its generation;
    the operator must obtain it from the independently verified CI step.
    """
    if not isinstance(receipt, dict) or ASTERISK_LOCK not in tracked_source:
        raise ValueError("Asterisk receipt and tracked lock required")
    lock_bytes = tracked_source[ASTERISK_LOCK]
    lock = json.loads(lock_bytes)
    if (lock.get("schema") != 1 or receipt.get("schema") != 1 or
            lock.get("architecture") != "amd64" or
            receipt.get("architecture") != lock["architecture"] or
            receipt.get("lock_sha256") != _sha(lock_bytes) or
            not lock.get("asterisk_version") or
            receipt.get("asterisk_version") != lock["asterisk_version"] or
            not lock.get("expected_cli_version") or
            receipt.get("cli_version") != lock["expected_cli_version"] or
            not lock.get("asterisk_source") or receipt.get("source") != lock["asterisk_source"]):
        raise ValueError("Asterisk receipt does not match exact tracked lock")
    files = receipt.get("files")
    resolved = receipt.get("loader_resolution")
    if (not isinstance(files, dict) or ASTERISK not in files or
            any(not _asterisk_path(name) for name in files) or
            not isinstance(resolved, list) or not all(isinstance(name, str) for name in resolved) or
            not {"libc.so.6", "ld-linux-x86-64.so.2"}.issubset(resolved) or
            sorted(set(resolved)) != resolved or
            any(LIBRARIES + name not in files for name in resolved)):
        raise ValueError("Asterisk receipt has incomplete resolver closure")
    for value in files.values():
        _digest(value)
    return files


def read_asterisk_files(root, expected):
    if not isinstance(expected, dict) or not expected or any(not _asterisk_path(name) for name in expected):
        raise ValueError("invalid Asterisk artifact receipt")
    root = Path(root)
    if root.is_symlink() or not root.is_dir():
        raise ValueError("artifact root must be a real directory")
    result = {}
    for name in sorted(expected):
        _digest(expected[name])
        relative = PurePosixPath(name.removeprefix(EXTERNAL))
        path = root / relative
        for parent in path.parents:
            if parent == root:
                break
            if parent.is_symlink():
                raise ValueError("symlink in artifact path")
        data = _read_regular(path)
        if not data or _sha(data) != expected[name]:
            raise ValueError("Asterisk artifact digest differs")
        result[name] = data
    return result


def load_locked_asterisk(archive, revision, receipt_path, artifact_root):
    source = tracked_inputs(archive, revision)
    expected = checked_asterisk_receipt(json.loads(_read_regular(receipt_path)), source)
    return read_asterisk_files(artifact_root, expected)


def build_private_context(archive, destination, *, revision, adapter_path, receipt_path, artifact_root):
    """Assemble from an explicit independently verified input set, never host files."""
    from voice_container import ADAPTER_REVISION, ADAPTER_SHA
    source = tracked_inputs(archive, revision)
    archive.seek(0)
    artifacts = load_locked_asterisk(archive, revision, receipt_path, artifact_root)
    adapter = _read_regular(adapter_path)
    payload = build_manifest(revision=revision, tracked_files=source,
                             adapter_revision=ADAPTER_REVISION, adapter_sha256=ADAPTER_SHA,
                             adapter_payload=adapter, asterisk_files=artifacts,
                             expected_asterisk={name: _sha(data) for name, data in artifacts.items()})
    archive.seek(0)
    digest = _write_private_context(destination, archive, revision=revision, manifest=payload,
                                    adapter_payload=adapter, asterisk_files=artifacts)
    return {"context": str(destination), "revision": revision, "adapter_revision": ADAPTER_REVISION,
            "sha256": digest, "manifest_sha256": _sha(payload), "context_sha256": digest}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--source-archive", type=Path, required=True)
    parser.add_argument("--adapter", type=Path, required=True)
    parser.add_argument("--asterisk-receipt", type=Path, required=True)
    parser.add_argument("--artifact-root", type=Path, required=True,
                        help="explicit external root containing asterisk and asterisk-libs")
    destination = parser.add_mutually_exclusive_group(required=True)
    destination.add_argument("--output", type=Path, help="manifest only")
    destination.add_argument("--context-output", type=Path,
                             help="private assembly tar; never publish as a public artifact")
    args = parser.parse_args()
    # Import the current published pin, not an operator-supplied substitute.
    from voice_container import ADAPTER_REVISION, ADAPTER_SHA
    receipt = json.loads(_read_regular(args.asterisk_receipt))
    adapter = _read_regular(args.adapter)
    with args.source_archive.open("rb") as archive:
        source = tracked_inputs(archive, args.revision)
        expected = checked_asterisk_receipt(receipt, source)
        artifacts = read_asterisk_files(args.artifact_root, expected)
        payload = build_manifest(
            revision=args.revision, tracked_files=source,
            adapter_revision=ADAPTER_REVISION, adapter_sha256=ADAPTER_SHA,
            adapter_payload=adapter, asterisk_files=artifacts,
            expected_asterisk=expected,
        )
        result = {"revision": args.revision, "manifest_sha256": _sha(payload)}
        if args.context_output is not None:
            archive.seek(0)
            result["context_sha256"] = _write_private_context(
                args.context_output, archive, revision=args.revision, manifest=payload,
                adapter_payload=adapter, asterisk_files=artifacts,
            )
        else:
            fd = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, "wb") as output:
                output.write(payload)
    print(json.dumps(result))


if __name__ == "__main__":
    main()
