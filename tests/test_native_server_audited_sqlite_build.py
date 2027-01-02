"""Actual inactive artifact verification and selected build recipe, no DB."""
import hashlib
import importlib.util
from pathlib import Path
import pytest

ROOT=Path(__file__).resolve().parents[1]
def check_module():
    spec=importlib.util.spec_from_file_location("check_native_fixture",ROOT/"deploy/containers/check_userio_native_server.py")
    mod=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod
def test_artifact_manifest_matches_exact_binary_and_refuses_tamper(tmp_path):
    checker=check_module()
    binary=tmp_path/"inactive"
    binary.write_bytes(b"\x7fELFfictional")
    binary.chmod(0o755)
    digest=hashlib.sha256(binary.read_bytes()).hexdigest()
    manifest=tmp_path/"manifest"
    data=("sqlite_binding=libsqlite3-sys@0.35.0\n"
          "sqlite_linkage=static\n"
          "sqlite_runtime_metadata=compatible\n"
          f"native_server_sha256={digest}\n")
    manifest.write_text(data)
    assert checker.check(binary,manifest=manifest)["native_server_sha256"]==digest
    for bad in (data.replace(digest,"0"*64),data.replace("static","dynamic"),data+data,data.replace("compatible","not_verified")):
        manifest.write_text(bad)
        with pytest.raises(RuntimeError):
            checker.check(binary,manifest=manifest)
    manifest.write_text(data)
    binary.write_bytes(b"\x7fELFchanged")
    with pytest.raises(RuntimeError):
        checker.check(binary,manifest=manifest)
def test_selected_binary_build_uses_pinned_bundled_feature_and_runtime_check():
    docker=(ROOT/"Dockerfile").read_text()
    stage=docker.split("AS native-server-build",1)[1].split("FROM ",1)[0]
    assert "cargo build --release --locked --bin userio-native-server --features audited-writer-sqlite" in stage
    assert "LIBSQLITE3_SYS_USE_PKG_CONFIG=0" in stage
    assert "readelf -d" in stage and "NEEDED.*sqlite" in stage
    assert "--check-audited-writer-sqlite" in stage
    assert "native-writer-sqlite-manifest.txt" in stage
    assert docker.count("COPY --from=native-server-build --chmod=0644 /build/native-writer-sqlite-manifest.txt")==2
    read_store=(ROOT/"rust/userio-read-store/Cargo.toml").read_text()
    server=(ROOT/"rust/userio-native-server/Cargo.toml").read_text()
    assert 'audited-writer-sqlite = ["rusqlite/bundled"]' in read_store
    assert 'audited-writer-sqlite = ["userio-read-store/audited-writer-sqlite"]' in server
    for target in ("userio-read-store","userio-native-server"):
        lock=(ROOT/f"rust/{target}/Cargo.lock").read_text()
        block=lock.split('name = "libsqlite3-sys"\n',1)[1].split("[[package]]",1)[0]
        assert 'version = "0.35.0"' in block and '"cc",' in block
        assert '133c182a6a2c87864fe97778797e46c7e999672690dc9fa3ee8e241aa4a9c13f' in block


def _audited_build_recipe(kind):
    """Select the exact environment/command boundary that launches bundled SQLite."""
    if kind == "docker":
        docker = (ROOT / "Dockerfile").read_text()
        lines = docker.split("AS native-server-build", 1)[1].split("FROM ", 1)[0].splitlines()
        commands = []
        for line in lines:
            if line.startswith("ENV LIBSQLITE3_"):
                commands.append("export " + line.removeprefix("ENV "))
            elif line.startswith("RUN test -z ") and "LIBSQLITE3_FLAGS" in line:
                commands.append(line.removeprefix("RUN "))
            elif line.startswith("RUN cargo build "):
                commands.append(line.removeprefix("RUN "))
                break
        return "\n".join(commands)
    workflow = (ROOT / ".github/workflows/public-build.yml").read_text()
    step = workflow.split(f"      - name: {kind}\n", 1)[1].split("\n      - ", 1)[0]
    commands = []
    for line in step.splitlines():
        command = line.strip()
        if command.startswith("export LIBSQLITE3_") or (
            command.startswith("test -z ") and "LIBSQLITE3_FLAGS" in command
        ):
            commands.append(command)
        elif command.startswith("cargo ") and "--all-features" in command:
            # Keep the actual cargo invocation; its output tee is not relevant
            # to the environment delivered to the subprocess.
            commands.append(command.split(" | tee ", 1)[0])
    return "\n".join(commands)


@pytest.mark.parametrize("kind", [
    "docker",
    "Test standalone scoped Rust SQLite read-store slice",
    "Test native standalone loopback process",
])
def test_audited_build_passes_explicit_linux_locking_option_and_rejects_overrides(tmp_path, kind):
    """Exercise the selected build launch with a recording, no-build cargo stub."""
    import subprocess

    cargo = tmp_path / "cargo"
    cargo.write_text('#!/bin/sh\nprintf "%s|%s\\n" "${LIBSQLITE3_FLAGS:-missing}" "${LIBSQLITE3_SYS_USE_PKG_CONFIG:-missing}"\n')
    cargo.chmod(0o755)
    recipe = _audited_build_recipe(kind)
    assert "cargo " in recipe
    env = {"PATH": f"{tmp_path}:/usr/bin:/bin", "RUNNER_TEMP": str(tmp_path)}

    def launch(extra):
        return subprocess.run(["/bin/bash", "-euo", "pipefail", "-c", recipe],
                              env={**env, **extra}, capture_output=True, text=True, timeout=5)

    clean = launch({})
    assert clean.returncode == 0, clean.stderr
    expected = "SQLITE_ENABLE_LOCKING_STYLE=0|0\n" * (2 if kind == "Test native standalone loopback process" else 1)
    assert clean.stdout == expected
    assert launch({"LIBSQLITE3_SYS_USE_PKG_CONFIG": "1"}).stdout == expected
    for name in ("LIBSQLITE3_FLAGS", "SQLITE_MAX_VARIABLE_NUMBER", "SQLITE_MAX_EXPR_DEPTH",
                 "SQLITE_MAX_COLUMN", "CFLAGS", "CPPFLAGS"):
        refused = launch({name: "unreviewed"})
        assert refused.returncode != 0, name
        assert refused.stdout == "", name
