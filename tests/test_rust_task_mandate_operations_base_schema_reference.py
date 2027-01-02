from pathlib import Path
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/task_mandate_operations_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"
NAMES=("task_mandates","task_mandates_active_idx","task_mandate_operations","task_mandate_operations_count_idx")


def ddls(path,prefix):
    source=path.read_text()
    return [re.search(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS "+prefix+name+r"\b.*?;",source,re.S).group()
            for name in NAMES]


def snapshot(db):
    return db.execute("SELECT name,type,tbl_name,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_exact_fixed_legacy_table_and_index_sequence():
    assert [s.replace("main.","",1) for s in ddls(MODULE,r"main\.")] == ddls(STORE,"")
    source=MODULE.read_text()
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO|ALTER TABLE)\b",source)


def test_empty_schema_metadata_pk_fk_index_order_and_rollback():
    with sqlite3.connect(":memory:") as native, sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        for ddl in ddls(MODULE,r"main\."):
            native.execute(ddl)
        first=snapshot(native)
        for ddl in ddls(MODULE,r"main\."):
            native.execute(ddl)
        for ddl in ddls(STORE,""):
            legacy.execute(ddl)
        assert snapshot(native)==first==snapshot(legacy)
        foreign=native.execute("PRAGMA foreign_key_list(task_mandate_operations)").fetchall()
        assert [(r[1],r[2],r[3],r[4]) for r in foreign]==[
            (0,"task_mandates","user_id","user_id"),
            (1,"task_mandates","mandate_id","id")]
        for table,expected in [("task_mandates",("user_id","id")),
                               ("task_mandate_operations",("user_id","mandate_id","operation_id"))]:
            assert tuple(r[0] for r in native.execute(
                "SELECT name FROM pragma_table_xinfo(?) WHERE pk>0 ORDER BY pk",(table,)))==expected
        for index,expected in [("task_mandates_active_idx",("user_id","revoked_at","expires_at")),
                               ("task_mandate_operations_count_idx",("user_id","mandate_id"))]:
            assert tuple(r[0] for r in native.execute(
                "SELECT name FROM pragma_index_xinfo(?) WHERE key=1 ORDER BY seqno",(index,)))==expected
        native.rollback()
        assert snapshot(native)==[]



def test_native_exact_fk_and_index_metadata_queries():
    source=MODULE.read_text()
    fk_query=re.search(r'r#"(SELECT id,seq,"table","from","to".*?)"#',source,re.S).group(1)
    index_query=re.search(r'r#"(SELECT name,desc,coll,cid.*?)"#',source,re.S).group(1)
    with sqlite3.connect(":memory:") as db:
        for ddl in ddls(MODULE,r"main\."):
            db.execute(ddl)
        assert db.execute(fk_query).fetchall()==[
            (0,0,"task_mandates","user_id","user_id","NO ACTION","NO ACTION","NONE"),
            (0,1,"task_mandates","mandate_id","id","NO ACTION","NO ACTION","NONE")]
        for index,keys in [("task_mandates_active_idx",("user_id","revoked_at","expires_at")),
                           ("task_mandate_operations_count_idx",("user_id","mandate_id"))]:
            assert [r[:3] for r in db.execute(index_query,(index,))]==[(key,0,"BINARY") for key in keys]
