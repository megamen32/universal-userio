"""Fixed table/index DDL parity without any reconciliation event rows."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/reconciliation_events_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";', RUST).group(1).replace("main.", "")


def normalized(sql):
    return "".join(sql.split()).lower()


def test_exact_legacy_table_and_index():
    for name in ("CREATE_TABLE", "CREATE_INDEX"):
        assert normalized(fixed_sql(name)) in normalized(LEGACY)
    assert "reconciliation_leases" not in RUST


def test_catalogue_definitions_and_index_shape():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    for name, kind in [("CREATE_TABLE", "table"), ("CREATE_INDEX", "index")]:
        sql = fixed_sql(name)
        object_name = sql.split()[5]
        stored = db.execute("SELECT sql FROM sqlite_schema WHERE name=? AND type=?", (object_name,kind)).fetchone()[0]
        assert normalized(stored) == normalized(sql.replace("IF NOT EXISTS ", ""))
    fields=db.execute("PRAGMA table_xinfo(draft_delivery_reconciliation_events)").fetchall()
    assert len(fields)==12
    assert fields[0][1:] == ("event_id","INTEGER",0,None,1,0)
    keys=[r[2] for r in db.execute("PRAGMA index_xinfo(draft_delivery_reconciliation_events_idx)") if r[5]]
    assert keys==["user_id","draft_id","checked_at"]


def test_current_table_idempotence_and_missing_index():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_TABLE"))
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1


def test_late_catalogue_conflict_savepoint_rolls_back_first_create():
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE unrelated_fixture(value TEXT)")
    db.execute("CREATE INDEX draft_delivery_reconciliation_events_idx ON unrelated_fixture(value)")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql("CREATE_TABLE"))
    db.execute(fixed_sql("CREATE_INDEX"))
    assert db.execute("SELECT tbl_name FROM sqlite_schema WHERE name='draft_delivery_reconciliation_events_idx'").fetchone()==("unrelated_fixture",)
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(draft_delivery_reconciliation_events)").fetchall()
