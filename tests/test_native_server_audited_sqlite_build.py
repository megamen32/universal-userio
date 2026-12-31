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
