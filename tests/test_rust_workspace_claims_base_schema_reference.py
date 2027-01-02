"""Fixed empty workspace claim/log schema parity, no row/token values."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/workspace_claims_base_schema.rs").read_text()
NAMES=("CREATE_CLAIMS","CREATE_CLAIMS_INDEX","CREATE_LOG","CREATE_LOG_INDEX")


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return " ".join(sql.split())


def test_exact_four_adjacent_legacy_definitions_in_order():
    legacy=normalized(LEGACY)
    positions=[legacy.index(normalized(fixed_sql(name))) for name in NAMES]
    assert positions==sorted(positions)


def test_primary_keys_autoincrement_and_exact_index_metadata():
    db=sqlite3.connect(":memory:")
    for name in NAMES:
        db.execute(fixed_sql(name))
    claims=db.execute("PRAGMA table_xinfo(workspace_claims)").fetchall()
    assert [r[5] for r in claims[:2]]==[1,2]
    assert next(r for r in claims if r[1]=="attempts")[4]=="1"
    log=db.execute("PRAGMA table_xinfo(workspace_claim_log)").fetchall()
    assert log[0][1:] == ("id","INTEGER",0,None,1,0)
    assert "AUTOINCREMENT" in db.execute("SELECT sql FROM sqlite_schema WHERE name='workspace_claim_log'").fetchone()[0]
    for index,expected in [("workspace_claims_user_status_idx",["user_id","status","lease_expires_at","event_seq"]),
                           ("workspace_claim_log_event_idx",["user_id","event_seq","id"])]:
        keys=[r[2] for r in db.execute(f"PRAGMA index_xinfo({index})") if r[5]]
        assert keys==expected


def test_compatible_existing_tables_then_repeat():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_CLAIMS"))
    db.execute(fixed_sql("CREATE_LOG"))
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    for name in NAMES:
        db.execute(fixed_sql(name))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+2
    for name in NAMES:
        db.execute(fixed_sql(name))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+2


def test_empty_schema_rollback_including_last_index():
    db=sqlite3.connect(":memory:")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    for name in NAMES:
        db.execute(fixed_sql(name))
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("SELECT name FROM sqlite_schema WHERE name LIKE 'workspace_claim%'").fetchall()
