"""Fixed empty workspace batches constructor DDL metadata only."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/workspace_batches_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}:\s*&str\s*=\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return "".join(sql.split())


def test_exact_legacy_constructor_table_index_after_queued_at():
    legacy=normalized(LEGACY)
    table=legacy.index(normalized(fixed_sql("CREATE_TABLE")))
    index=legacy.index(normalized(fixed_sql("CREATE_INDEX")))
    assert legacy.index(normalized("UPDATE workspace_events SET queued_at=?"))<table<index
    assert index<legacy.index("self.maintain_conversation_summaries()")


def test_exact_composite_key_and_index_metadata():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    fields=db.execute("PRAGMA table_xinfo(workspace_batches)").fetchall()
    assert [r[1:] for r in fields]==[
        ("user_id","TEXT",1,None,1,0),
        ("leader_seq","INTEGER",1,None,0,0),
        ("event_seq","INTEGER",1,None,2,0)]
    keys=[(r[2],r[3],r[4]) for r in db.execute("PRAGMA index_xinfo(workspace_batches_leader_idx)") if r[5]]
    assert keys==[("user_id",0,"BINARY"),("leader_seq",0,"BINARY"),("event_seq",0,"BINARY")]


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


def test_nested_savepoint_rollback_caller_transaction():
    db=sqlite3.connect(":memory:")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(workspace_batches)").fetchall()
