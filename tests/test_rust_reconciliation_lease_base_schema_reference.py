from pathlib import Path
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/reconciliation_lease_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"
NAME="draft_delivery_reconciliation_leases"


def ddl(path,prefix):
    return re.search(r"CREATE TABLE IF NOT EXISTS "+prefix+NAME+r"\b.*?;",
                     path.read_text(),re.S).group()


def snapshot(db):
    return db.execute("SELECT name,type,tbl_name,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_exact_fixed_empty_legacy_table_definition():
    assert ddl(MODULE,r"main\.").replace("main.","",1)==ddl(STORE,"")
    source=MODULE.read_text()
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO|ALTER TABLE)\b",source)


def test_empty_metadata_pk_order_idempotence_and_rollback():
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        native.execute(ddl(MODULE,r"main\."))
        before=snapshot(native)
        native.execute(ddl(MODULE,r"main\."))
        legacy.execute(ddl(STORE,""))
        assert snapshot(native)==before==snapshot(legacy)
        assert [r[1:6] for r in native.execute("PRAGMA table_xinfo("+NAME+")")]==[
            ("user_id","TEXT",1,None,1),("draft_id","TEXT",1,None,2),
            ("worker_id","TEXT",1,None,0),("lease_until","REAL",1,None,0)]
        native.rollback()
        assert snapshot(native)==[]
