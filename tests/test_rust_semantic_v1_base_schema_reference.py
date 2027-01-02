"""Fixed empty semantic V1 schema only, no body/vector/meta/queue values."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/semantic_index.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/semantic_v1_base_schema.rs").read_text()
NAMES=("CREATE_STATE","CREATE_STATE_INDEX","CREATE_QUEUE","CREATE_QUEUE_INDEX","CREATE_META")


def fixed_sql(name):
    return re.search(rf'const {name}:\s*&str\s*=\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return "".join(sql.split())


def test_exact_five_adjacent_legacy_definitions_in_order():
    legacy=normalized(LEGACY)
    positions=[legacy.index(normalized(fixed_sql(name))) for name in NAMES]
    assert positions==sorted(positions)
    assert positions[-1]<legacy.index("CREATETABLEIFNOTEXISTSsearch_vector_namespace_v2")


def test_exact_primary_defaults_and_indexes_metadata_only():
    db=sqlite3.connect(":memory:")
    for name in NAMES:
        db.execute(fixed_sql(name))
    for table,pk,typ,count in [("search_vector_state","message_rowid","INTEGER",9),
                               ("search_vector_queue","message_rowid","INTEGER",3),
                               ("search_vector_meta","name","TEXT",3)]:
        fields=db.execute(f"PRAGMA table_xinfo({table})").fetchall()
        assert len(fields)==count
        assert fields[0][1:] == (pk,typ,0,None,1,0)
    state={r[1]:r[4] for r in db.execute("PRAGMA table_xinfo(search_vector_state)")}
    queue={r[1]:r[4] for r in db.execute("PRAGMA table_xinfo(search_vector_queue)")}
    assert state["state"]=="'pending'" and state["error"]=="''" and state["chunks"]=="0"
    assert queue["operation"]=="'upsert'" and queue["created_at"]=="0"
    for index,expected in [("search_vector_state_state",["state","message_rowid"]),
                           ("search_vector_queue_created",["created_at","message_rowid"])]:
        assert [r[2] for r in db.execute(f"PRAGMA index_xinfo({index})") if r[5]]==expected
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='search_vector_namespace_v2'").fetchone()
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE type='trigger'").fetchone()


def test_compatible_existing_tables_then_repeat():
    db=sqlite3.connect(":memory:")
    for name in ("CREATE_STATE","CREATE_QUEUE","CREATE_META"):
        db.execute(fixed_sql(name))
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    for name in NAMES:
        db.execute(fixed_sql(name))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+2
    for name in NAMES:
        db.execute(fixed_sql(name))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+2


def test_nested_savepoint_rollback_caller_transaction():
    db=sqlite3.connect(":memory:")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    for name in NAMES:
        db.execute(fixed_sql(name))
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("SELECT name FROM sqlite_schema WHERE name LIKE 'search_vector%'").fetchall()
