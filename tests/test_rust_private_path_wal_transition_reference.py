"""Source boundary and fictional header delta (no SQLite WAL transition)."""
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_dormant_wal_plan_same_retained_scope_and_no_execution():
    p=RUST/"private_path_writer_wal_transition.rs"
    assert p.exists()
    src=p.read_text()
    assert "mod wal_transition;" in (RUST/"private_path_writer_busy_policy.rs").read_text()
    for part in ("self.recheck()", "ExpectedWalHeader", "PrivatePathFacts", "MissingIndependentActivation",
                 "MissingExclusiveDeployment", "MissingBackupRecovery", "MissingExactRuntimeBuild",
                 "MissingSidecarCustody", "ProjectedWalShapeUnverified", "IndeterminateNeverRetry"):
        assert part in src
    for part in ("execute(", "execute_batch(", "query_row(", "pragma_update(", "Connection::open",
                 "OpenOptions", "remove_file(", "rename(", ".commit(", "wal_checkpoint("):
        assert part not in src

def test_pinned_header_delta_fictional_no_database():
    # sqlite3BtreeSetVersion changes bytes 18/19; pager_write_changecounter
    # updates bytes 24..27, 92..95, 96..99. No other header change.
    before=bytearray(100)
    before[:16]=b"SQLite format 3\x00"
    before[18:20]=b"\x01\x01"
    before[24:28]=(4).to_bytes(4,"big")
    before[92:96]=(4).to_bytes(4,"big")
    after=before.copy()
    after[18:20]=b"\x02\x02"
    after[24:28]=(5).to_bytes(4,"big")
    after[92:96]=(5).to_bytes(4,"big")
    after[96:100]=(3050002).to_bytes(4,"big")
    changed={i for i,(a,b) in enumerate(zip(before,after)) if a!=b}
    assert changed <= {18,19,*range(24,28),*range(92,100)}
    assert int.from_bytes(after[24:28],"big")==int.from_bytes(after[92:96],"big")==5
