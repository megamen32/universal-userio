"""Fixed empty semantic V2 schema metadata; no namespace/active/queue values."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/semantic_index.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/semantic_v2_base_schema.rs").read_text()
NAMES=("CREATE_NAMESPACE","CREATE_ACTIVE","CREATE_STATE","CREATE_STATE_INDEX","CREATE_QUEUE","CREATE_QUEUE_INDEX")


def fixed_sql(name):
    return re.search(rf'const {name}:\s*&str\s*=\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return "".join(sql.split())


def test_exact_six_adjacent_legacy_definitions_in_order():
    legacy=normalized(LEGACY)
    positions=[legacy.index(normalized(fixed_sql(name))) for name in NAMES]
    assert positions==sorted(positions)
    assert legacy.index("CREATETABLEIFNOTEXISTSsearch_vector_meta")<positions[0]


def test_exact_composite_owner_namespace_keys_and_defaults():
    db=sqlite3.connect(":memory:")
    for name in NAMES:
        db.execute(fixed_sql(name))
    for table,expected in [
        ("search_vector_namespace_v2",["user_id","fingerprint"]),
        ("search_vector_active_v2",["user_id"]),
        ("search_vector_state_v2",["user_id","fingerprint","message_rowid"]),
        ("search_vector_queue_v2",["user_id","fingerprint","message_rowid"]),
    ]:
        fields=db.execute(f"PRAGMA table_xinfo({table})").fetchall()
        assert [r[1] for r in sorted((r for r in fields if r[5]),key=lambda r:r[5])]==expected
    namespace=db.execute("PRAGMA index_list(search_vector_namespace_v2)").fetchall()
    unique=next(r[1] for r in namespace if r[3]=="u")
    assert [r[2] for r in db.execute(f"PRAGMA index_xinfo({unique})") if r[5]]==["user_id","collection"]
    defaults={r[1]:r[4] for r in db.execute("PRAGMA table_xinfo(search_vector_queue_v2)")}
    assert defaults["operation"]=="'upsert'" and defaults["created_at"]=="0" and defaults["revision"]=="1"
    for index,expected in [
        ("search_vector_state_v2_status",["user_id","fingerprint","state","message_rowid"]),
        ("search_vector_queue_v2_created",["user_id","fingerprint","created_at","message_rowid"]),
    ]:
        assert [r[2] for r in db.execute(f"PRAGMA index_xinfo({index})") if r[5]]==expected
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='search_vector_state' OR type='trigger'").fetchone()


def test_compatible_existing_tables_then_repeat():
    db=sqlite3.connect(":memory:")
    for name in ("CREATE_NAMESPACE","CREATE_ACTIVE","CREATE_STATE","CREATE_QUEUE"):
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
