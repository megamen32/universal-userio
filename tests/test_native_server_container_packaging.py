"""Inactive standalone image artifact and pinned provenance; no image build."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tarfile
from unittest.mock import patch

import pytest
from scripts import container_release, runtime_release
from tools import select_image_targets

ROOT = Path(__file__).resolve().parents[1]
MARKER = "deploy/containers/check_userio_native_server.py"
CORE_MARKER = "deploy/containers/check_userio_core.py"
SOURCES = (
    "rust/userio-native-server/Cargo.toml",
    "rust/userio-native-server/Cargo.lock",
    "rust/userio-native-server/src/lib.rs",
    "rust/userio-native-server/src/main.rs",
)
NOT_COPIED = ("rust/userio-native-server/tests/transport.rs",
              "rust/userio-native-server/target/release/userio-native-server")


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args], text=True).strip()


def write(root, relative):
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("fictional committed " + relative)


def commit(root, message):
    git(root, "add", "-A")
    git(root, "commit", "-qm", message)
    revision = git(root, "rev-parse", "HEAD")
    git(root, "update-ref", "refs/remotes/origin/main", revision)
    return revision


def test_native_server_inactive_image_artifact_and_selector():
    docker = (ROOT / "Dockerfile").read_text()
    stage = docker.split("AS native-server-build", 1)[1].split("FROM ", 1)[0]
    assert "COPY rust/userio-native-server/Cargo.toml rust/userio-native-server/Cargo.lock /build/" in stage
    assert "COPY rust/userio-native-server/src /build/src" in stage
    assert "RUN cargo build --release --locked --bin userio-native-server" in stage
    assert "FROM rust:1.95-trixie AS native-server-build" in docker
    backend = docker.split("AS backend", 1)[1].split("FROM backend AS voice", 1)[0]
    assert "COPY --from=native-server-build --chmod=0755 /build/target/release/userio-native-server /usr/local/bin/userio-native-server" in backend
    assert "COPY --from=native-server-build --chmod=0644 /build/Cargo.toml /build/Cargo.lock /opt/universal-userio/native-core-source/rust/userio-native-server/" in backend
    assert "COPY --from=native-server-build --chmod=u=rwX,go=rX /build/src /opt/universal-userio/native-core-source/rust/userio-native-server/src" in backend
    assert "RUN python -I /opt/universal-userio/native-core-source/check_userio_native_server.py" in backend
    assert 'CMD ["python", "-m", "universal_userio.container_runtime"]' in backend
    assert not any("userio-native-server" in line for line in docker.splitlines()
                   if line.startswith(("CMD ", "ENTRYPOINT ", "EXPOSE ")))
    assert "native-server-build" not in docker.split("AS portable-voice", 1)[1]
    for path in (*SOURCES, MARKER):
        assert runtime_release.native_server_source(path)
        assert not runtime_release.native_core_source(path)  # portable voice's inputs
        assert select_image_targets.select([path]) == ("backend", "voice")
    for path in NOT_COPIED:
        assert not runtime_release.native_server_source(path)
    assert 'COPY --chmod=0755 scripts/userio_hermes_dispatcher.py /opt/userio-migration-deps/userio_hermes_dispatcher.py' in backend
    assert 'COPY --chmod=u=rwX,go=rX scripts/userio_hermes_dispatcher_lib/ /opt/userio-migration-deps/userio_hermes_dispatcher_lib/' in backend
    for path in ('scripts/userio_hermes_dispatcher.py', 'scripts/userio_hermes_dispatcher_lib/common.py'):
        assert select_image_targets.select([path]) == ('backend', 'voice', 'portable-voice')
    assert "rust/userio-native-server/target" in (ROOT / ".dockerignore").read_text().splitlines()
    for path, digest in select_image_targets.REVIEWED.items():
        assert hashlib.sha256((ROOT / path).read_bytes()).hexdigest() == digest


def test_marker_gates_historical_manifest_context_and_source_hash_order(tmp_path):
    root = tmp_path / "repo"
    root.mkdir()
    git(root, "init", "-q", "-b", "main")
    git(root, "config", "user.email", "fixture@example.invalid")
    git(root, "config", "user.name", "Fixture")
    for relative in (*runtime_release._REQUIRED_PATHS, CORE_MARKER, *SOURCES, *NOT_COPIED):
        write(root, relative)
    before = commit(root, "source exists but not packaged")
    with patch.object(container_release, "ROOT", root), patch.dict(
            sys.modules, {"runtime_release": runtime_release}):
        old = runtime_release.build_manifest(root, revision=before, container_native=True)
        old_paths = container_release.backend_recovery_hash_paths(before, {})
        legacy_paths = container_release.backend_recovery_hash_paths(
            before, {"/opt/userio-telegram-qr/server.mjs": "fictional"})
        assert all(path not in legacy_paths for path in (*SOURCES, MARKER))
        old_context = tmp_path / "old.tar"
        container_release.build_context(old_context, revision=before)
        with tarfile.open(old_context) as archive:
            assert all(path not in archive.getnames() for path in (*SOURCES, MARKER, *NOT_COPIED))
        assert all(path not in {entry["path"] for entry in old["entries"]} for path in (*SOURCES, MARKER))

        write(root, MARKER)
        after = commit(root, "inactive executable packaged")
        # Uncommitted working data must not change the pinned context.
        (root / SOURCES[1]).write_text("uncommitted fixture")
        new = runtime_release.build_manifest(root, revision=after, container_native=True)
        host = runtime_release.build_manifest(root, revision=after)
        current_paths = container_release.backend_recovery_hash_paths(after, {})
        new_context = tmp_path / "new.tar"
        container_release.build_context(new_context, revision=after)
        with tarfile.open(new_context) as archive:
            entries = {entry["path"]: entry["sha256"] for entry in new["entries"]}
            for path in (*SOURCES, MARKER):
                content = archive.extractfile(path).read()
                assert content == ("fictional committed " + path).encode()
                assert entries[path] == hashlib.sha256(content).hexdigest()
            assert all(path not in archive.getnames() for path in NOT_COPIED)
            identity = json.load(archive.extractfile("deploy/containers/release.json"))
            assert identity["manifest_sha256"] == new["manifest_sha256"]
        assert all(path not in {entry["path"] for entry in host["entries"]} for path in (*SOURCES, MARKER))
        # Synthetic prior published tip only: the production manifest rightly
        # refuses an older requested revision while the actual main is newer.
        git(root, "update-ref", "refs/remotes/origin/main", before)
        assert runtime_release.build_manifest(root, revision=before, container_native=True) == old
        assert container_release.backend_recovery_hash_paths(before, {}) == old_paths
        assert container_release.backend_recovery_hash_paths(
            before, {"/opt/userio-telegram-qr/server.mjs": "fictional"}) == legacy_paths
        assert tuple(p for p in current_paths if p not in (*SOURCES, MARKER)) == old_paths
        assert current_paths[-5:] == (MARKER, *SOURCES)
        assert container_release.BACKEND_NATIVE_SERVER_HASH_PATHS == (MARKER, *SOURCES)
        for path in SOURCES:
            assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path
        assert container_release.backend_source_target(MARKER) == "/opt/universal-userio/native-core-source/check_userio_native_server.py"


def test_installed_inactive_executable_checker_never_runs_artifact(tmp_path):
    checker = runpy.run_path(str(ROOT / MARKER))
    assert checker["EXECUTABLE"] == Path("/usr/local/bin/userio-native-server")
    artifact = tmp_path / "fictional-native"
    content = b"\x7fELFfictional packaging witness, not a runnable program"
    artifact.write_bytes(content)
    artifact.chmod(0o755)
    assert checker["check"](artifact) == {"native_server_sha256": hashlib.sha256(content).hexdigest()}
    alias = tmp_path / "alias"
    alias.symlink_to(artifact)
    for unsafe in (alias, tmp_path / "missing"):
        with pytest.raises(RuntimeError):
            checker["check"](unsafe)
    artifact.chmod(0o644)
    with pytest.raises(RuntimeError):
        checker["check"](artifact)
    artifact.chmod(0o755)
    artifact.write_bytes(b"not ELF")
    with pytest.raises(RuntimeError):
        checker["check"](artifact)
