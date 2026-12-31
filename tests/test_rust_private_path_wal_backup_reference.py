"""Exact scoped legacy backup projection; no production DB or backup access."""
from pathlib import Path
import ast
import hashlib

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_backup_verifier_retains_runtime_scope_and_refuses_global_recovery():
    p=RUST/"private_path_writer_wal_backup.rs"
    assert p.exists()
    src=p.read_text()
    assert "mod backup_recovery;" in (RUST/"private_path_writer_wal_runtime.rs").read_text()
    for part in ("self.recheck()", "Sha256", "quick_check", "MissingSameConnectionSnapshot",
                 "MissingIndependentBackupCustody", "MissingDurableDirectorySync", "MissingRestoreDrill",
                 "MissingGlobalRecoveryAuthority", "ScopedBackupShapeUnverified"):
        assert part in "".join(src.split())
    for part in ("std::fs", "File::open", "OpenOptions", "Connection::open", "execute(", ".commit(", "std::env"):
        assert part not in src

def test_exact_legacy_digest_on_fictional_bytes_only(tmp_path):
    p=ROOT/"scripts/reconcile_phone_conversations.py"
    tree=ast.parse(p.read_text())
    digest=next(x for x in tree.body if isinstance(x,ast.FunctionDef) and x.name=="digest")
    ns={"hashlib":hashlib}
    exec(compile(ast.Module(body=[digest],type_ignores=[]),"<legacy digest>","exec"),ns)
    payload=b"fictional bytes only"*(65537)
    path=tmp_path/"backup-123.sqlite3"
    path.write_bytes(payload)
    assert ns["digest"](path)==hashlib.sha256(payload).hexdigest()
    source=p.read_text()
    assert "fetchall() != [('ok',)]" in source
    assert "digest(backup) != record['backup_sha256']" in source
    assert "os.O_EXCL, 0o600" in source and "os.fsync(stream.fileno())" in source
    release=(ROOT/"scripts/container_release.py").read_text()
    assert 'Restore only the recorded pre-release backend; preserve all data volumes.' in release
