"""Source guards for runtime identity, no SQLite library or DB opened."""
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_same_retained_runtime_identity_no_build_attestation():
    p=RUST/"private_path_writer_wal_runtime.rs"
    assert p.exists()
    src=p.read_text()
    assert "mod runtime_identity;" in (RUST/"private_path_writer_wal_transition.rs").read_text()
    for part in ("sqlite3_libversion_number","sqlite3_sourceid","sqlite3_compileoption_used",
                 "sqlite3_compileoption_get","sqlite3_threadsafe","sqlite3_vfs_find","SQLITE_FCNTL_FILE_POINTER",
                 "SQLITE_FCNTL_VFS_POINTER","xLock","xUnlock","xCheckReservedLock","xShmMap",
                 "xShmLock","xShmBarrier","xShmUnmap","self.busy.recheck()","locking_mode",
                 "synchronous","MissingReviewedBuildManifest"):
        assert part in "".join(src.split())
    for part in ("execute(", "execute_batch(", "pragma_update(", "Connection::open","journal_mode=WAL",
                 "xLock(", "xShmMap(", ".commit(", "std::env"):
        assert part not in src

def test_pinned_amalgamation_not_a_linked_binary_attestation():
    manifest=(RUST.parent/"Cargo.toml").read_text()
    line=next(x for x in manifest.splitlines() if x.startswith("rusqlite ="))
    assert '=0.37.0' in line and "bundled" not in line
    lock=(RUST.parent/"Cargo.lock").read_text()
    assert 'name = "libsqlite3-sys"\nversion = "0.35.0"' in lock
    transition=(RUST/"private_path_writer_wal_transition.rs").read_text()
    assert "3_050_002" in transition and "2025-06-28 14:00:48" in transition
    assert "MissingExactRuntimeBuild" in transition
