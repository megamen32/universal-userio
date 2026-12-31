"""Fixed conversation summary schema on fictional empty SQLite only."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/conversation_summary_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return "".join(sql.split()).lower()


def test_exact_two_legacy_definitions():
    for name in ("CREATE_TABLE","CREATE_INDEX"):
        assert normalized(fixed_sql(name)) in normalized(LEGACY)


def test_composite_key_and_defaults_metadata_only():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    fields=db.execute("PRAGMA table_xinfo(conversation_summaries)").fetchall()
    assert [r[5] for r in fields]==[1,2,0,0,0,0,0]
    assert [r[4] for r in fields]==[None,None,None,"0","''","0",None]
    assert all(r[3]==1 for r in fields)
    keys=[r[2] for r in db.execute("PRAGMA index_xinfo(conversation_summaries_updated_idx)") if r[5]]
    assert keys==["user_id","updated_at"]


def test_compatible_existing_schema_and_repeat():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_TABLE"))
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1


def test_late_catalogue_conflict_savepoint_rollback():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE unrelated_fixture(value TEXT)")
    db.execute("CREATE INDEX conversation_summaries_updated_idx ON unrelated_fixture(value)")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    assert db.execute("SELECT tbl_name FROM sqlite_schema WHERE name='conversation_summaries_updated_idx'").fetchone()==("unrelated_fixture",)
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(conversation_summaries)").fetchall()
