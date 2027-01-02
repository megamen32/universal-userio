"""Narrow busy-timeout prerequisite, toy rollback database only."""
from pathlib import Path
import ast
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_actual_same_connection_busy_only_boundary():
    p=RUST/"private_path_writer_busy_policy.rs"
    assert p.exists()
    src=p.read_text()
    assert "mod busy_policy;" in (RUST/"private_path_writer_owner.rs").read_text()
    for part in ("observe_existing_owner()", "select_busy_timeout", "busy_timeout(", "pragma_query_value", "recheck()", "MissingWalTransition", "MissingSynchronousNormal", "MissingWalAutocheckpoint", "MissingJournalSizeLimit"):
        assert part in src
    for part in ("journal_mode=WAL", "foreign_keys", "pragma_update", "execute(", "execute_batch(", ".commit(", "Connection::open", "ReadStore::"):
        assert part not in src

def test_exact_legacy_busy_timeout_reference_keeps_file_unchanged(tmp_path,monkeypatch):
    legacy=(ROOT/"src/universal_userio/store.py").read_text()
    tree=ast.parse(legacy)
    function=next(x for x in tree.body if isinstance(x,ast.FunctionDef) and x.name=="_sqlite_env_int")
    assignment=next(x for x in tree.body if isinstance(x,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="SQLITE_BUSY_TIMEOUT_MS" for t in x.targets))
    import os
    namespace={"os":os}
    code=compile(ast.Module(body=[function,assignment],type_ignores=[]),"<legacy busy>", "exec")
    path=tmp_path/"toy.sqlite"
    with sqlite3.connect(path) as fixture: fixture.execute("CREATE TABLE toy(x)")
    fixture.close()
    original=path.read_bytes()
    db=sqlite3.connect(path)
    try:
        for raw,expected in [(None,30000),("15_000",15000),("9",1000),("999999",120000),("bad",30000)]:
            if raw is None: monkeypatch.delenv("USERIO_SQLITE_BUSY_TIMEOUT_MS",raising=False)
            else: monkeypatch.setenv("USERIO_SQLITE_BUSY_TIMEOUT_MS",raw)
            exec(code,namespace)
            assert namespace["SQLITE_BUSY_TIMEOUT_MS"]==expected
            db.execute(f"PRAGMA busy_timeout={expected}")
            assert db.execute("PRAGMA busy_timeout").fetchone()==(expected,)
            assert db.execute("PRAGMA journal_mode").fetchone()==("delete",)
    finally:
        db.close()
    assert path.read_bytes()==original
    assert not any(Path(str(path)+suffix).exists() for suffix in ("-wal","-shm","-journal"))
