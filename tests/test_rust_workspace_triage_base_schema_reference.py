"""Fixed empty workspace triage DDL parity, no row/operation values."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/workspace_triage_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return " ".join(sql.split())


def test_exact_three_adjacent_legacy_definitions_in_order():
    names=("CREATE_SETTINGS","CREATE_TRIAGE","CREATE_INDEX")
    legacy=normalized(LEGACY)
    positions=[legacy.index(normalized(fixed_sql(name))) for name in names]
    assert positions==sorted(positions)


def test_composite_primary_unique_keys_and_defaults_metadata_only():
    db=sqlite3.connect(":memory:")
    for name in ("CREATE_SETTINGS","CREATE_TRIAGE","CREATE_INDEX"):
        db.execute(fixed_sql(name))
    settings=db.execute("PRAGMA table_xinfo(workspace_triage_settings)").fetchall()
    assert settings[0][1:] == ("user_id","TEXT",0,None,1,0)
    assert [r[4] for r in settings]==[None,"1","0.75","0.65","1",None]
    triage=db.execute("PRAGMA table_xinfo(workspace_triage)").fetchall()
    assert len(triage)==19
    assert [r[5] for r in triage[:3]]==[1,2,0]
    indexes=db.execute("PRAGMA index_list(workspace_triage)").fetchall()
    keys={}
    for _,name,unique,origin,partial in indexes:
        keys[origin]=(unique,partial,[r[2] for r in db.execute(f"PRAGMA index_xinfo({name})") if r[5]])
    assert keys=={"pk":(1,0,["user_id","event_seq"]),"u":(1,0,["user_id","request_id"]),"c":(0,0,["user_id","status","event_seq"])}


def test_existing_compatible_schema_and_idempotence():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_SETTINGS"))
    db.execute(fixed_sql("CREATE_TRIAGE"))
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    for name in ("CREATE_SETTINGS","CREATE_TRIAGE","CREATE_INDEX"):
        db.execute(fixed_sql(name))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1
    for name in ("CREATE_SETTINGS","CREATE_TRIAGE","CREATE_INDEX"):
        db.execute(fixed_sql(name))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1


def test_late_conflicting_catalogue_savepoint_rollback():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE unrelated_fixture(value TEXT)")
    db.execute("CREATE INDEX workspace_triage_status_idx ON unrelated_fixture(value)")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    for name in ("CREATE_SETTINGS","CREATE_TRIAGE","CREATE_INDEX"):
        db.execute(fixed_sql(name))
    assert db.execute("SELECT tbl_name FROM sqlite_schema WHERE name='workspace_triage_status_idx'").fetchone()==("unrelated_fixture",)
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(workspace_triage_settings)").fetchall()
    assert not db.execute("PRAGMA table_info(workspace_triage)").fetchall()
