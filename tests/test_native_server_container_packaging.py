"""Inactive standalone image artifact and pinned provenance; no image build."""
import hashlib
import json
import os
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
    "rust/userio-native-server/src/worker_lifecycle.rs",
    "rust/userio-native-server/src/owned_child.rs",
    "rust/userio-native-server/src/startup_effects.rs",
)
NOT_COPIED = ("rust/userio-native-server/tests/transport.rs",
              "rust/userio-native-server/tests/worker_generation.rs",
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
    # Only the explicit native target may select the binary as its process.
    legacy = docker.split("FROM rust:1.95-trixie AS himalaya-build", 1)[1]
    assert not any("userio-native-server" in line for line in legacy.splitlines()
                   if line.startswith(("CMD ", "ENTRYPOINT ", "EXPOSE ")))
    assert "native-server-build" not in docker.split("AS portable-voice", 1)[1]
    for path in (*SOURCES, MARKER):
        assert runtime_release.native_server_source(path)
        assert not runtime_release.native_core_source(path)  # portable voice's inputs
        expected = ("backend", "voice") if path == MARKER else ("backend", "voice", "native-server")
        assert select_image_targets.select([path]) == expected
    for path in NOT_COPIED:
        assert not runtime_release.native_server_source(path)
    assert 'COPY --chmod=0755 scripts/userio_hermes_dispatcher.py /opt/userio-migration-deps/userio_hermes_dispatcher.py' in backend
    assert 'COPY --chmod=u=rwX,go=rX scripts/userio_hermes_dispatcher_lib/ /opt/userio-migration-deps/userio_hermes_dispatcher_lib/' in backend
    for path in ('scripts/userio_hermes_dispatcher.py', 'scripts/userio_hermes_dispatcher_lib/common.py'):
        assert select_image_targets.select([path]) == ('backend', 'voice', 'portable-voice')
    assert "rust/userio-native-server/target" in (ROOT / ".dockerignore").read_text().splitlines()
    for path, digest in select_image_targets.REVIEWED.items():
        assert hashlib.sha256((ROOT / path).read_bytes()).hexdigest() == digest


def test_explicit_native_runtime_image_has_no_python_or_implicit_listen():
    docker = (ROOT / "Dockerfile").read_text()
    marker = "FROM debian:trixie-slim AS native-server\n"
    assert marker in docker, "standalone binary must have its own runtime image"
    stage = docker.split(marker, 1)[1].split("\nFROM ", 1)[0]
    assert "COPY --from=native-server-build --chmod=0755 /build/target/release/userio-native-server /usr/local/bin/userio-native-server" in stage
    assert 'ENTRYPOINT ["/usr/local/bin/userio-native-server"]' in stage
    assert "USER 65532:65532" in stage
    assert "sha256sum" in stage
    assert [line for line in stage.splitlines() if line.startswith("CMD ")] == [
        'CMD ["--configured-metadata", "--legacy-loopback-env"]'
    ]
    assert not any(line.startswith(("EXPOSE ", "ENV ")) for line in stage.splitlines())
    assert "python" not in "\n".join(line for line in stage.splitlines() if not line.startswith("#"))
    assert docker.splitlines()[-1] == 'CMD ["serve"]'  # historical default image unchanged
    smoke = (ROOT / "tests/public_image_smoke.sh").read_text()
    assert "native-server)" in smoke and "--network none --read-only" in smoke
    assert "readlink /proc/1/exe" in smoke and "sha256sum -c" in smoke
    assert "native_request 200 /healthz" in smoke
    assert "native_request 503 /readyz" in smoke
    assert "native_request 404 /v1/accounts" in smoke
    assert 'serves_native_configured' in smoke and 'USERIO_DB_PATH=/fixture.sqlite' in smoke
    assert 'src=$fixture,dst=/fixture.sqlite,readonly' in smoke
    assert 'native_configured_primary_read' in smoke
    assert select_image_targets.select(["scripts/check_native_server_process.py"]) == ("portable-voice", "native-server")
    assert select_image_targets.select(["rust/userio-read-store/tests/fixtures/core_read_schema.json"]) == ("native-server",)
    for path in SOURCES:
        assert select_image_targets.select([path]) == ("backend", "voice", "native-server")
    assert select_image_targets.select([MARKER]) == ("backend", "voice")
    assert select_image_targets.select(["src/universal_userio/static/index.html"]) == ("backend", "voice", "frontend", "portable-voice", "native-server")



def test_native_runtime_manifest_recipe_is_readable_for_nonroot_runtime(tmp_path):
    """Run the actual final-stage manifest recipe with restrictive preexisting
    package directory modes and umask. No binaries, Docker or provider calls.
    """
    import stat

    docker = (ROOT / "Dockerfile").read_text()
    stage = docker.split("FROM debian:trixie-slim AS native-server\n", 1)[1].split("\nFROM ", 1)[0]
    assert "USER 65532:65532" in stage
    # The manifest generation is after the connector link check and before USER.
    recipe = stage.split("    && rm /tmp/telegram-connector-libs \\\n", 1)[1].split("\nUSER ", 1)[0]
    recipe = recipe.removeprefix("    && ")
    public = "/opt/universal-userio"
    source = f"{public}/native-core-source"
    crates = ("userio-native-server", "userio-core", "userio-read-store",
              "userio-provider-http", "userio-max-adapter", "userio-yandex-adapter")
    dirs = ("/opt/userio-telegram-grammers", public, source, f"{source}/rust",
            *(f"{source}/rust/{crate}" for crate in crates),
            f"{public}/src", f"{public}/src/universal_userio")
    # Synthetic root-owned public source package. Run as the test owner; mode
    # bits prove that a different uid (65532 in the image) can traverse/read.
    for directory in dirs:
        (tmp_path / directory.lstrip("/")).mkdir(parents=True, exist_ok=True)
    files = ("/usr/local/bin/userio-native-server", "/usr/local/bin/userio-telegram-grammers",
             "/opt/userio-telegram-grammers/Cargo.toml",
             *(f"{source}/rust/{crate}/Cargo.toml" for crate in crates),
             f"{public}/src/universal_userio/static/index.html")
    for file in files:
        target = tmp_path / file.lstrip("/")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("fictional package file\n")
        target.chmod(0o644)
    for directory in dirs:
        (tmp_path / directory.lstrip("/")).chmod(0o700)
    recipe = recipe.replace("/opt/", f"{tmp_path}/opt/").replace("/usr/local/bin/", f"{tmp_path}/usr/local/bin/")
    subprocess.run(["/bin/sh", "-euc", "umask 077\n" + recipe], check=True, timeout=10)
    actual_modes = {directory: stat.S_IMODE((tmp_path / directory.lstrip("/")).stat().st_mode)
                    for directory in dirs}
    expected_modes = dict.fromkeys(dirs, 0o755)
    for name in ("native-server.sha256", "native-server-sources.sha256"):
        manifest = tmp_path / source.lstrip("/") / name
        actual_modes[name] = stat.S_IMODE(manifest.stat().st_mode)
        expected_modes[name] = 0o644
        subprocess.run(["sha256sum", "-c", "--quiet", str(manifest)], check=True, timeout=10)
    assert actual_modes == expected_modes


def test_native_core_path_dependency_and_receipt_closure():
    docker = (ROOT / "Dockerfile").read_text()
    build = docker.split("AS native-server-build", 1)[1].split("FROM ", 1)[0]
    target = docker.split("AS native-server\n", 1)[1].split("FROM ", 1)[0]
    # The crate at /build resolves ../userio-core, same public source as wheel.
    for source, dest in (
        ("Cargo.toml rust/userio-core/Cargo.lock", ""),
        ("src", "src"),
        ("tests/fixtures/unicode-15.0.0", "tests/fixtures/unicode-15.0.0"),
    ):
        assert f"COPY rust/userio-core/{source} /userio-core/{dest}" in build
    for path in ("Cargo.toml", "Cargo.lock", "src", "tests/fixtures/unicode-15.0.0"):
        assert f"/userio-core/{path}" in target
    assert "native-core-source/rust/userio-native-server /opt/universal-userio/native-core-source/rust/userio-core /opt/universal-userio/native-core-source/rust/userio-read-store /opt/universal-userio/native-core-source/rust/userio-provider-http /opt/universal-userio/native-core-source/rust/userio-max-adapter /opt/universal-userio/native-core-source/rust/userio-yandex-adapter /opt/userio-telegram-grammers -type f" in target
    assert "COPY rust/userio-read-store/src /userio-read-store/src" in build
    # The candidate now compiles the reviewed bundled SQLite; the legacy
    # image may still carry system SQLite for its existing Python runtime.
    assert "libsqlite3-dev" not in build and "libsqlite3-0" in target
    assert "--features audited-writer-sqlite,configured-metadata-transport" in build
    for relative in ("Cargo.toml", "Cargo.lock", "src/lib.rs",
                     "tests/fixtures/unicode-15.0.0/CaseFolding.txt"):
        path = "rust/userio-core/" + relative
        assert select_image_targets.select([path]) == ("backend", "voice", "portable-voice", "native-server")
        assert runtime_release.native_core_source(path)
        assert path in container_release.BACKEND_NATIVE_CORE_HASH_PATHS


def test_native_image_contains_same_locked_telegram_artifact_without_activation():
    docker = (ROOT / "Dockerfile").read_text()
    build = docker.split("AS telegram-rust-build", 1)[1].split("FROM ", 1)[0]
    target = docker.split("AS native-server\n", 1)[1].split("FROM ", 1)[0]
    assert "cargo build --release --locked --bin userio-telegram-grammers" in build
    assert "COPY --from=telegram-rust-build --chmod=0755 /build/target/release/userio-telegram-grammers /usr/local/bin/userio-telegram-grammers" in target
    assert "COPY --from=telegram-rust-build --chmod=0644 /build/Cargo.toml /build/Cargo.lock /opt/userio-telegram-grammers/" in target
    assert "COPY --from=telegram-rust-build --chmod=u=rwX,go=rX /build/src /opt/userio-telegram-grammers/src" in target
    assert "sha256sum /usr/local/bin/userio-native-server /usr/local/bin/userio-telegram-grammers" in target
    assert "/opt/userio-telegram-grammers -type f" in target
    assert "ldd /usr/local/bin/userio-telegram-grammers" in target
    assert "libsqlite3-0 libatomic1 libstdc++6" in target
    assert "USER 65532:65532" in target
    assert 'ENTRYPOINT ["/usr/local/bin/userio-native-server"]' in target
    assert [line for line in target.splitlines() if line.startswith("CMD ")] == [
        'CMD ["--configured-metadata", "--legacy-loopback-env"]'
    ]
    assert not any(line.startswith(("ENV ", "EXPOSE ")) for line in target.splitlines())
    assert "telegram-rust.process.example.json" not in target
    assert "connectors/telegram-grammers/target" in (ROOT / ".dockerignore").read_text().splitlines()
    for path in ("Cargo.toml", "Cargo.lock", "src/main.rs", "src/native_http.rs"):
        assert select_image_targets.select(["connectors/telegram-grammers/" + path]) == ("backend", "voice", "native-server")
    smoke = (ROOT / "tests/public_image_smoke.sh").read_text()
    assert "test -x /usr/local/bin/userio-telegram-grammers" in smoke
    assert "/opt/userio-telegram-grammers/Cargo.toml" in smoke
    assert "/opt/userio-telegram-grammers/src/main.rs" in smoke


def test_native_image_smoke_controller_accepts_only_the_selected_native_contract(tmp_path):
    # No Docker daemon or sockets: a synthetic CLI fixture returns only
    # the process probes expected from the future hosted image smoke.
    fake = tmp_path / "docker"
    fake.write_text("""#!/usr/bin/env python3
import json, os, sys, sqlite3
args = sys.argv[1:]
mode_path = os.environ['FIXTURE_STOPPED'] + '.mode'
if args[:2] == ['run','--rm']:
    assert '--network' in args and args[args.index('--network')+1] == 'none'
    assert args[-1] == 'fictional-image'
    sys.exit(2)
if args[:2] == ['run','-d']:
    assert '--read-only' in args and args[args.index('--network')+1] == 'none'
    assert args[args.index('--cap-drop')+1] == 'ALL'
    assert args[args.index('--security-opt')+1] == 'no-new-privileges'
    if args[-2:] == ['--port','0']:
        mode = 'probe'
    else:
        assert args[-1] == 'fictional-image'  # no manual native startup command
        mode = 'configured'
        assert 'USERIO_HOST=127.0.0.1' in args and 'USERIO_PORT=18095' in args
        assert 'USERIO_DB_PATH=/fixture.sqlite' in args and 'USERIO_API_TOKEN=fictional-service' in args
        assert 'USERIO_INBOUND_CONNECTORS=[]' in args
        mount = args[args.index('--mount')+1]
        assert mount.startswith('type=bind,src=') and mount.endswith(',dst=/fixture.sqlite,readonly')
        path = mount.split(',src=',1)[1].split(',dst=',1)[0]
        with sqlite3.connect("file:"+path+"?mode=ro", uri=True) as db:
            assert db.execute("SELECT revision FROM workspace_triage_settings WHERE user_id='fictional-configured-owner'").fetchone()==(8,)
    with open(mode_path,'w') as stream:
        stream.write(mode)
    print('fixture-container'); sys.exit(0)
if args[0] == 'rm': sys.exit(0)
mode = open(mode_path).read()
port = '12345' if mode == 'probe' else '18095'
if args[0] == 'logs':
    print('USERIO_NATIVE_LISTEN=127.0.0.1:'+port); sys.exit(0)
if args[0] == 'stop':
    assert args[:3] == ['stop','--time','5']
    open(os.environ['FIXTURE_STOPPED'],'w').close(); sys.exit(0)
if args[0] == 'inspect':
    print('137' if os.environ.get('FIXTURE_FORCED_STOP') else '0'); sys.exit(0)
assert args[0] == 'exec'
if '/bin/sh' in args:
    assert 'readlink /proc/1/exe' in args[-1] and '65532' in args[-1]
    if mode == 'probe':
        assert 'sha256sum -c' in args[-1]
        assert 'test -x /usr/local/bin/userio-telegram-grammers' in args[-1]
        assert '/opt/userio-telegram-grammers/Cargo.toml' in args[-1]
    sys.exit(0)
assert '/bin/bash' in args
if args[-2] == port and mode == 'configured':
    assert 'Authorization: Bearer fictional-service' in args[-4]
    req = json.loads(args[-1])
    assert req['params']['name']=='userio.workspace.triage.get'
    assert req['params']['arguments']['user_id']=='fictional-other-owner'
    code = 200
    revision = 99 if os.environ.get('FIXTURE_WRONG_MCP') else 8
    body = {'jsonrpc':'2.0','id':9,'result':{'structuredContent':{'ok':True,
        'settings':{'revision':revision,'threshold':0.8},
        'warnings':['field user_id is unknown and was ignored; known: ']}}}
else:
    assert args[-3] == port
    path, auth = args[-2:]
    if path == '/v1/connection-principal':
        assert mode == 'configured'
        if auth == 'Bearer fictional-service':
            owner = 'fictional-other-owner' if os.environ.get('FIXTURE_WRONG_OWNER') else 'fictional-configured-owner'
            code,body = 200,{'user_id':owner,'username':'fictional-owner','can_manage':False}
        else:
            assert auth == 'Bearer fictional-wrong'
            code,body = 503,{'error':'read service unavailable'}
    else:
        assert not auth
        code, body = {'/healthz':(200,{'status':'ok','service':'userio-native-server'}),
                      '/readyz':(503,{'status':'unavailable','error':'dependencies_unavailable'}),
                      '/v1/accounts':(404,{'error':'route_not_available'})}[path]
        if path == '/readyz' and os.environ.get('FIXTURE_WRONG_READY'):
            code = 200
raw = json.dumps(body).encode()
header = 'HTTP/1.1 %d fixture\\r\\nContent-Type: application/json\\r\\nCache-Control: no-store\\r\\nContent-Length: %d\\r\\nConnection: close\\r\\n\\r\\n' % (code,len(raw))
sys.stdout.buffer.write(header.encode()+raw)
""")
    fake.chmod(0o755)
    # The separate hosted stage check uses real Docker and UID ownership.
    # This CLI-controller unit test must never invoke host sudo or Docker.
    stage_marker = tmp_path / "stage-check"
    sudo = tmp_path / "sudo"
    sudo.write_text("""#!/usr/bin/env python3
import os, sys
assert sys.argv[1:] == ['python3', 'scripts/check_native_stage_image.py', 'fictional-image']
open(os.environ['FIXTURE_STAGE_CHECK'], 'w').close()
sys.exit(1 if os.environ.get('FIXTURE_STAGE_FAILED') else 0)
""")
    sudo.chmod(0o755)
    stop_marker = tmp_path / "stopped"
    env = dict(os.environ, PATH=str(tmp_path) + os.pathsep + os.environ["PATH"], FIXTURE_STOPPED=str(stop_marker),
               FIXTURE_STAGE_CHECK=str(stage_marker))
    cmd = ["sh", str(ROOT / "tests/public_image_smoke.sh"), "native-server", "fictional-image"]
    subprocess.run(cmd, check=True, env=env, capture_output=True, timeout=15)
    assert stop_marker.is_file(), "native smoke must check graceful stop"
    assert stage_marker.is_file(), "native smoke must run the separate staged writer check"
    failed_stage = subprocess.run(cmd, env=dict(env, FIXTURE_STAGE_FAILED="1"), capture_output=True, timeout=15)
    assert failed_stage.returncode != 0, "native smoke must refuse failed staged writer acceptance"
    killed = subprocess.run(cmd, env=dict(env, FIXTURE_FORCED_STOP="1"), capture_output=True, timeout=15)
    assert killed.returncode != 0, "forced termination is not graceful"
    failed = subprocess.run(cmd, env=dict(env, FIXTURE_WRONG_READY="1"), capture_output=True, timeout=15)
    assert failed.returncode != 0
    for name in ("FIXTURE_WRONG_OWNER", "FIXTURE_WRONG_MCP"):
        failed = subprocess.run(cmd, env=dict(env, **{name:"1"}), capture_output=True, timeout=15)
        assert failed.returncode != 0, "configured smoke must reject wrong retained owner"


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
        assert current_paths[-len(SOURCES)-1:] == (MARKER, *SOURCES)
        assert container_release.BACKEND_NATIVE_SERVER_HASH_PATHS[:len(SOURCES)+1] == (MARKER, *SOURCES)
        for path in SOURCES:
            assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path
        assert container_release.backend_source_target(MARKER) == "/opt/universal-userio/native-core-source/check_userio_native_server.py"


@pytest.mark.parametrize("module", ["worker_lifecycle", "owned_child", "startup_effects"])
def test_owned_worker_lifecycle_is_revision_added_source(tmp_path, module):
    path = f"rust/userio-native-server/src/{module}.rs"
    assert (ROOT / path).is_file()
    assert f"mod {module};" in (ROOT / "rust/userio-native-server/src/lib.rs").read_text()
    assert runtime_release.native_server_source(path)
    assert path in container_release.BACKEND_NATIVE_SERVER_HASH_PATHS
    assert path in container_release.BACKEND_REVISION_ADDED_SOURCES
    root = tmp_path / "repo"
    root.mkdir()
    git(root, "init", "-q", "-b", "main")
    git(root, "config", "user.email", "fixture@example.invalid")
    git(root, "config", "user.name", "Fixture")
    for relative in (MARKER, *(item for item in SOURCES if item != path)):
        write(root, relative)
    before = commit(root, "packaged server before worker lifecycle")
    write(root, path)
    after = commit(root, "new worker lifecycle")
    with patch.object(container_release, "ROOT", root):
        assert path not in container_release.backend_recovery_hash_paths(before, {})
        assert path in container_release.backend_recovery_hash_paths(after, {})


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


def test_native_server_compile_sources_are_exact_after_module_splits():
    root = "rust/userio-native-server/"
    paths = set(git(ROOT, "ls-files", root + "Cargo.toml", root + "Cargo.lock",
                    root + "src").splitlines())
    listed = {path for path in container_release.BACKEND_NATIVE_SERVER_HASH_PATHS
              if path.startswith(root)}
    assert paths == listed
    for path in paths:
        assert runtime_release.native_server_source(path)
        assert path in container_release.BACKEND_REVISION_ADDED_SOURCES
        assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path


def test_linked_read_store_embedded_json_fixture_is_exactly_revision_gated():
    fixture = "rust/userio-read-store/src/native_raw_configured_transport_tests/personal_tokens_fixture.json"
    assert runtime_release.native_read_store_source(fixture)
    assert runtime_release.native_server_source(fixture)
    assert not runtime_release.native_core_source(fixture)
    assert select_image_targets.select([fixture]) == ("backend", "voice", "native-server")
    assert container_release.backend_source_target(fixture) == "/opt/universal-userio/native-core-source/" + fixture
    for arbitrary in ("rust/userio-read-store/src/unreviewed.json",
                      "rust/userio-read-store/tests/fixtures/personal_tokens_fixture.json"):
        assert not runtime_release.native_read_store_source(arbitrary)
        with pytest.raises(ValueError):
            container_release.backend_source_target(arbitrary)


def test_linked_read_store_compile_sources_are_exact_and_revision_gated(tmp_path):
    paths = set(git(ROOT, "ls-files", "rust/userio-read-store/Cargo.toml", "rust/userio-read-store/Cargo.lock", "rust/userio-read-store/src").splitlines())
    assert paths == set(container_release.BACKEND_NATIVE_READ_STORE_HASH_PATHS)
    marker = runtime_release.NATIVE_READ_STORE_MARKER
    assert marker in container_release.BACKEND_NATIVE_SERVER_HASH_PATHS
    for path in paths:
        assert runtime_release.native_read_store_source(path)
        assert container_release.BACKEND_EXISTING_HASH_GATES[path] == marker
        assert select_image_targets.select([path]) == ("backend", "voice", "native-server")
        assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path
    assert not runtime_release.native_read_store_source("rust/userio-read-store/tests/fixtures/test.sql")
    with patch.object(container_release, "output", return_value="\n".join([MARKER, *sorted(paths)])):
        assert not paths.intersection(container_release.backend_recovery_hash_paths("old", {}))
    with patch.object(container_release, "output", return_value="\n".join([MARKER, marker, *sorted(paths)])):
        assert paths <= set(container_release.backend_recovery_hash_paths("new", {}))


def test_linked_lock_preserves_both_existing_dependency_graphs():
    import re

    def records(path):
        text = (ROOT / path).read_text()
        result = {}
        for block in text.split("[[package]]")[1:]:
            name = re.search(r'^name = "([^"]+)"', block, re.M)[1]
            version = re.search(r'^version = "([^"]+)"', block, re.M)[1]
            source = re.search(r'^source = "([^"]+)"', block, re.M)
            key = (name, version, source[1] if source else None)
            # Multiple versions of the same name must retain both checksums
            # and dependency lists; the full identity is the lookup key.
            assert key not in result
            result[key] = block.strip()
        return result

    native = records("rust/userio-native-server/Cargo.lock")
    store = records("rust/userio-read-store/Cargo.lock")
    for key, package in store.items():
        if key[:2] == ("hashlink", "0.10.0"):
            package = package.replace(' "hashbrown",', ' "hashbrown 0.15.5",')
        assert native[key] == package
    server = next(package for key, package in native.items()
                  if key[0] == "userio-native-server")
    assert '"userio-read-store"' in server
    for name in ('tiny_http', 'httpdate', 'ascii', 'chunked_transfer', 'libc'):
        assert any(key[0] == name for key in native)
    assert {version for name, version, _ in store if name == "base64"} == {"0.22.1", "0.23.1"}
    assert any(name == "mailparse" and version == "0.18.0" for name, version, _ in store)
    assert any(name == "time" and version == "0.3.55" for name, version, _ in store)

def test_optional_provider_source_closure_and_default_off():
    import re
    paths = set(git(ROOT, "ls-files", "rust/userio-provider-http/Cargo.toml", "rust/userio-provider-http/Cargo.lock", "rust/userio-provider-http/src").splitlines())
    assert paths == set(container_release.BACKEND_NATIVE_PROVIDER_HTTP_HASH_PATHS)
    marker = container_release.SMS_NATIVE_PROVIDER_MARKER
    assert marker in container_release.BACKEND_NATIVE_SERVER_HASH_PATHS
    for path in paths:
        assert runtime_release.native_provider_http_source(path)
        assert container_release.BACKEND_EXISTING_HASH_GATES[path] == marker
        assert select_image_targets.select([path]) == ("backend", "voice", "native-server")
        assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path
    with patch.object(container_release, "output", return_value="\n".join([MARKER, *sorted(paths)])):
        assert not paths.intersection(container_release.backend_recovery_hash_paths("old", {}))
    with patch.object(container_release, "output", return_value="\n".join([MARKER, marker, *sorted(paths)])):
        assert paths <= set(container_release.backend_recovery_hash_paths("new", {}))
    manifest=(ROOT/"rust/userio-native-server/Cargo.toml").read_text()
    assert 'sms-native-history-provider = ["dep:userio-provider-http", "dep:subtle"]' in manifest
    assert 'userio-provider-http = { path = "../userio-provider-http", optional = true }' in manifest
    assert not re.search(r'^default\s*=', manifest, re.M)
    docker=(ROOT/"Dockerfile").read_text()
    assert "COPY rust/userio-provider-http/src /userio-provider-http/src" in docker
    assert docker.count("COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-provider-http/src") == 2
    assert "RUN cargo build --release --locked --bin userio-native-server" in docker

def test_optional_provider_lock_preserves_every_existing_pin():
    import re
    def records(path):
        return {(re.search(r'^name = "([^"]+)"', block, re.M)[1], re.search(r'^version = "([^"]+)"', block, re.M)[1]): block.strip() for block in (ROOT/path).read_text().split("[[package]]")[1:]}
    native=records("rust/userio-native-server/Cargo.lock")
    provider=records("rust/userio-provider-http/Cargo.lock")
    for key, block in provider.items():
        if key == ("ureq", "2.12.1"):
            block=block.replace(' "base64",', ' "base64 0.22.1",')
        if key == ("ring", "0.17.14"):
            block = block.replace(' "getrandom",', ' "getrandom 0.2.17",')
        assert native[key]==block

def test_optional_provider_actual_historical_context_gate(tmp_path):
    root=tmp_path/"repo"
    root.mkdir()
    git(root,"init","-q","-b","main")
    git(root,"config","user.email","fixture@example.invalid")
    git(root,"config","user.name","Fixture")
    paths=container_release.BACKEND_NATIVE_PROVIDER_HTTP_HASH_PATHS
    marker=container_release.SMS_NATIVE_PROVIDER_MARKER
    for relative in (*runtime_release._REQUIRED_PATHS, CORE_MARKER, MARKER, *paths):
        write(root,relative)
    before=commit(root,"provider sources without optional native link")
    with patch.object(container_release,"ROOT",root), patch.dict(sys.modules,{"runtime_release":runtime_release}):
        old=runtime_release.build_manifest(root,revision=before,container_native=True)
        old_context=tmp_path/"old.tar"
        container_release.build_context(old_context,revision=before)
        with tarfile.open(old_context) as archive:
            assert not set(paths).intersection(archive.getnames())
        assert not set(paths).intersection(e["path"] for e in old["entries"])
        write(root,marker)
        after=commit(root,"optional provider manifest")
        new=runtime_release.build_manifest(root,revision=after,container_native=True)
        new_context=tmp_path/"new.tar"
        container_release.build_context(new_context,revision=after)
        with tarfile.open(new_context) as archive:
            assert set(paths) <= set(archive.getnames())
        assert set(paths) <= {e["path"] for e in new["entries"]}
        assert set(paths) <= set(container_release.backend_recovery_hash_paths(after,{}))

def test_read_store_provider_features_are_separate_and_default_off():
    import re
    store=(ROOT/"rust/userio-read-store/Cargo.toml").read_text()
    native=(ROOT/"rust/userio-native-server/Cargo.toml").read_text()
    for feature in ("semantic-provider-endpoint", "sms-native-provider-config", "matrix-native-provider-config"):
        assert (f'{feature} = ["dep:userio-provider-http"' in store)
        assert f'{feature} = ["userio-read-store/{feature}"]' in native
    assert 'userio-provider-http = { path = "../userio-provider-http", optional = true }' in store
    assert not re.search(r'^default\s*=',store,re.M) and not re.search(r'^default\s*=',native,re.M)

def test_optional_mailbox_toml_pinned_and_default_off():
    manifest=(ROOT/"rust/userio-native-server/Cargo.toml").read_text()
    lock=(ROOT/"rust/userio-native-server/Cargo.lock").read_text()
    assert 'gmail-mailbox-config = ["dep:toml", "userio-read-store/gmail-mailbox-config"]' in manifest
    store=(ROOT/"rust/userio-read-store/Cargo.toml").read_text()
    assert 'gmail-mailbox-config = ["dep:toml"]' in store
    assert 'toml = { version = "=1.2.3", default-features = false, features = ["std", "serde", "parse"], optional = true }' in manifest
    assert 'name = "toml"\nversion = "1.2.3+spec-1.1.0"' in lock


def test_optional_keyed_qdrant_linux_only_pinned_default_off():
    import re
    provider=(ROOT/"rust/userio-provider-http/Cargo.toml").read_text()
    store=(ROOT/"rust/userio-read-store/Cargo.toml").read_text()
    native=(ROOT/"rust/userio-native-server/Cargo.toml").read_text()
    for manifest in (provider,store):
        assert "[target.'cfg(target_os = \"linux\")'.dependencies]" in manifest
        assert 'reqwest = { version = "=0.13.5", default-features = false, features = ["blocking", "rustls-no-provider"], optional = true }' in manifest
    assert 'webpki-roots = { version = "=0.26.11", optional = true }' in provider
    assert 'semantic-qdrant-keyed-reqwest = ["userio-read-store/semantic-qdrant-keyed-reqwest"]' in native
    for package in ("userio-provider-http","userio-read-store","userio-native-server"):
        lock=(ROOT/f"rust/{package}/Cargo.lock").read_text()
        assert 'name = "reqwest"\nversion = "0.13.5"' in lock
    assert not any(re.search(r'^default\s*=',manifest,re.M) for manifest in (provider,store,native))


def test_selected_native_provider_and_recording_callers_have_revision_provenance():
    pairs = {
        'src/universal_userio/channels/vk_personal.py': 'rust/userio-provider-http/src/vk_history.rs',
        'src/universal_userio/voice/agentcall_recording.py': 'rust/userio-core-python/src/archive_track_writer.rs',
        'src/universal_userio/voice/agentcall_incoming_protocol.py': 'src/universal_userio/voice/agentcall_incoming_protocol.py',
        'src/universal_userio/voice/agentcall_realtime_bridge.py': 'src/universal_userio/voice/agentcall_incoming_protocol.py',
        'src/universal_userio/voice/agentcall_gateway_lifecycle.py': 'src/universal_userio/voice/agentcall_gateway_lifecycle.py',
        'src/universal_userio/voice/agentcall_prepared_registry.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
        'src/universal_userio/matrix_call_worker.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
        'src/universal_userio/telegram_call_worker.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
        'src/universal_userio/voice/matrix_call_answer_worker.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
        'src/universal_userio/voice/agentcall_speech_pcm.py': 'src/universal_userio/voice/agentcall_speech_pcm.py',
    }
    for path, introduced in pairs.items():
        assert path in container_release.BACKEND_SOURCE_HASH_PATHS
        assert container_release.BACKEND_EXISTING_HASH_GATES[path] == introduced
        with patch.object(container_release, 'output', return_value=CORE_MARKER):
            assert path not in container_release.backend_recovery_hash_paths('old', {})
        with patch.object(container_release, 'output', return_value='\n'.join((CORE_MARKER, introduced))):
            assert path in container_release.backend_recovery_hash_paths('new', {})
        assert container_release.backend_source_target(path) == '/opt/universal-userio/' + path


def test_selected_max_factory_is_packaged_with_exact_dependency_closure():
    root = "rust/userio-max-adapter/"
    paths = set(git(ROOT, "ls-files", root + "Cargo.toml", root + "Cargo.lock", root + "src").splitlines())
    assert paths == set(container_release.BACKEND_NATIVE_MAX_HASH_PATHS)
    marker = runtime_release.NATIVE_MAX_FACTORY_MARKER
    assert marker in container_release.BACKEND_NATIVE_SERVER_HASH_PATHS
    for path in paths:
        assert runtime_release.native_max_source(path)
        assert runtime_release.native_server_source(path)
        assert container_release.BACKEND_EXISTING_HASH_GATES[path] == marker
        assert select_image_targets.select([path]) == ("backend", "voice", "native-server")
        assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path
    assert not runtime_release.native_max_source(root + "tests/max_web_v10_wire.rs")
    with patch.object(container_release, "output", return_value="\n".join([MARKER, *sorted(paths)])):
        assert not paths.intersection(container_release.backend_recovery_hash_paths("old", {}))
    with patch.object(container_release, "output", return_value="\n".join([MARKER, marker, *sorted(paths)])):
        assert paths <= set(container_release.backend_recovery_hash_paths("new", {}))
    docker = (ROOT / "Dockerfile").read_text()
    assert "COPY rust/userio-max-adapter/src /userio-max-adapter/src" in docker
    assert docker.count("COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-max-adapter/src") == 2
    assert "--features audited-writer-sqlite,configured-metadata-transport,max-native-provider-config" in docker
    assert "native-core-source/rust/userio-max-adapter /opt/universal-userio/native-core-source/rust/userio-yandex-adapter /opt/userio-telegram-grammers -type f" in docker


def test_selected_dot_streaming_pcm_caller_is_a_revision_hash_input():
    path = "src/universal_userio/voice/agentcall_dot.py"
    marker = "rust/userio-core/src/voice_resample.rs"
    assert path in container_release.BACKEND_SOURCE_HASH_PATHS
    assert container_release.BACKEND_EXISTING_HASH_GATES[path] == marker
    with patch.object(container_release, "output", return_value="\n".join([CORE_MARKER])):
        assert path not in container_release.backend_recovery_hash_paths("old", {})
    with patch.object(container_release, "output", return_value="\n".join([CORE_MARKER, marker])):
        assert path in container_release.backend_recovery_hash_paths("new", {})


def test_native_candidate_compiles_all_reviewed_existing_runtime_features_without_activation():
    import re
    from scripts import native_writer_candidate
    docker=(ROOT/"Dockerfile").read_text()
    stage=docker.split("AS native-server-build",1)[1].split("FROM debian:trixie-slim AS native-server",1)[0]
    line=next(line for line in stage.splitlines() if line.startswith("RUN cargo build --release --locked --bin userio-native-server"))
    compiled=set(line.split("--features ",1)[1].split(","))
    manifest=(ROOT/"rust/userio-native-server/Cargo.toml").read_text().split("[features]",1)[1].split("[dependencies]",1)[0]
    reviewed=set(re.findall(r"^([a-z0-9-]+) = \[",manifest,re.M))
    assert compiled==reviewed
    assert {"matrix-native-provider-config","vk-native-provider-config","yandex-native-provider-config","whatsapp-native-draft-send","sms-native-draft-send"}<=compiled
    assert "USERIO_CONNECTORS_V1" not in native_writer_candidate.AUTH_FIELDS
    assert "USERIO_WHATSAPP_BRIDGE_URL" not in native_writer_candidate.AUTH_FIELDS
    assert "USERIO_SMS_GATEWAY_URL" not in native_writer_candidate.AUTH_FIELDS
    assert 'CMD ["--configured-metadata", "--legacy-loopback-env"]' in docker

def test_native_frontend_artifact_owns_exact_current_web_asset_inputs():
    root="src/universal_userio/static/"
    files=("index.html","landing.html","assets/userio-onboarding.css","assets/userio-onboarding-theme.js",
           "assets/index-BxuAv54N.js","assets/index-DClPV7ZK.css",
           "assets/geist-cyrillic-ext-wght-normal-DjL33-gN.woff2","assets/geist-cyrillic-wght-normal-BEAKL7Jp.woff2",
           "assets/geist-latin-ext-wght-normal-DC-KSUi6.woff2","assets/geist-latin-wght-normal-BgDaEnEv.woff2",
           "assets/geist-vietnamese-wght-normal-6IgcOCM7.woff2")
    docker=(ROOT/"Dockerfile").read_text()
    for name in files:
        path=root+name
        assert path in container_release.BACKEND_SOURCE_HASH_PATHS
        assert container_release.BACKEND_EXISTING_HASH_GATES[path]=="rust/userio-read-store/src/native_raw_frontend.rs"
        assert "native-server" in select_image_targets.select([path])
        assert path in docker
    assert "COPY --from=native-server-build --chmod=u=rwX,go=rX /src/universal_userio/static /opt/universal-userio/src/universal_userio/static" in docker
    import re
    # Actual source index and styles reference only the embedded current graph.
    index=(ROOT/root/"index.html").read_text()
    assert {f"assets/{name}" for name in re.findall(r'(?:src|href)="/assets/([^"]+)"',index)} <= set(files)
    for css in ("assets/index-DClPV7ZK.css","assets/userio-onboarding.css"):
        assert {f"assets/{name}" for name in re.findall(r"([A-Za-z0-9_-]+\.woff2)",(ROOT/root/css).read_text())} <= set(files)


def test_selected_yandex_factory_is_packaged_with_exact_dependency_closure():
    root = "rust/userio-yandex-adapter/"
    paths = set(git(ROOT, "ls-files", root + "Cargo.toml", root + "Cargo.lock", root + "src").splitlines())
    assert paths == set(container_release.BACKEND_NATIVE_YANDEX_HASH_PATHS)
    marker = runtime_release.NATIVE_YANDEX_FACTORY_MARKER
    assert marker in container_release.BACKEND_NATIVE_SERVER_HASH_PATHS
    for path in paths:
        assert runtime_release.native_yandex_source(path)
        assert runtime_release.native_server_source(path)
        assert container_release.BACKEND_EXISTING_HASH_GATES[path] == marker
        assert select_image_targets.select([path]) == ("backend", "voice", "native-server")
        assert container_release.backend_source_target(path) == "/opt/universal-userio/native-core-source/" + path
    assert not runtime_release.native_yandex_source(root + "tests/yandex_wire.rs")
    with patch.object(container_release, "output", return_value="\n".join([MARKER, *sorted(paths)])):
        assert not paths.intersection(container_release.backend_recovery_hash_paths("old", {}))
    with patch.object(container_release, "output", return_value="\n".join([MARKER, marker, *sorted(paths)])):
        assert paths <= set(container_release.backend_recovery_hash_paths("new", {}))
    docker = (ROOT / "Dockerfile").read_text()
    assert "COPY rust/userio-yandex-adapter/src /userio-yandex-adapter/src" in docker
    assert docker.count("COPY --from=native-server-build --chmod=u=rwX,go=rX /userio-yandex-adapter/src") == 2
    assert "--features audited-writer-sqlite,configured-metadata-transport,max-native-provider-config" in docker
    assert "native-core-source/rust/userio-yandex-adapter /opt/userio-telegram-grammers -type f" in docker


def test_native_frontend_embedded_pages_close_container_context_and_rebuild_inputs():
    import posixpath
    import re
    import shlex

    route = "rust/userio-read-store/src/native_frontend_routes.rs"
    includes = re.findall(r'include_bytes!\("([^"]+)"\)', (ROOT/route).read_text())
    docker = (ROOT/"Dockerfile").read_text()
    stage = docker.split("AS native-server-build", 1)[1].split("RUN cargo build", 1)[0]
    # Docker's crate is a sibling of /build; resolve each include from the
    # actual copied source directory, not from host repository layout.
    copies = {}
    for line in stage.splitlines():
        if line.startswith("COPY src/universal_userio/static/"):
            *sources, destination = shlex.split(line)[1:]
            assert destination.endswith("/")
            for source in sources:
                copies[posixpath.join(destination, posixpath.basename(source))] = source
    required = {posixpath.normpath(posixpath.join("/userio-read-store/src", path))
                for path in includes}
    assert required == {"/src/universal_userio/static/"+name for name in (
        "index.html", "landing.html", "connect-accounts.html", "docs.html",
        "connect-mcp.html", "connect-phone.html",
    )}
    assert required <= copies.keys(), f"missing native build inputs: {sorted(required-copies.keys())}"
    for path in required:
        source = copies[path]
        assert source == path.lstrip("/") and (ROOT/source).is_file()
        assert source in container_release.BACKEND_SOURCE_HASH_PATHS
        assert "native-server" in select_image_targets.select([source])
    for name in ("connect-accounts.html", "docs.html", "connect-mcp.html", "connect-phone.html"):
        source = "src/universal_userio/static/"+name
        assert container_release.BACKEND_EXISTING_HASH_GATES[source] == route
