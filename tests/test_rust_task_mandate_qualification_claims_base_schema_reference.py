from pathlib import Path
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/task_mandate_qualification_claims_base_schema.rs"
PRIOR=ROOT/"rust/userio-read-store/src/task_mandate_operations_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"
PRIOR_NAMES=("task_mandates","task_mandates_active_idx","task_mandate_operations","task_mandate_operations_count_idx")
NAMES=("task_contact_identity_bindings","task_contact_qualifications",
       "task_contact_qualification_identity_idx","task_mandate_qualifications",
       "task_mandate_draft_claims","task_mandate_draft_claim_operation_idx")


def ddls(path,prefix,names):
    source=path.read_text()
    return [re.search(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS "+prefix+name+r"\b.*?;",source,re.S).group()
            for name in names]


def snapshot(db):
    return db.execute("SELECT name,type,tbl_name,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_exact_fixed_legacy_table_and_index_sequence():
    assert [s.replace("main.","",1) for s in ddls(MODULE,r"main\.",NAMES)]==ddls(STORE,"",NAMES)
    source=MODULE.read_text()
    assert "require_prior" in source
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO|ALTER TABLE)\b",source)


def test_empty_schema_metadata_fk_pk_and_index_order_rollback():
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        for ddl in ddls(PRIOR,r"main\.",PRIOR_NAMES)+ddls(MODULE,r"main\.",NAMES):
            native.execute(ddl)
        first=snapshot(native)
        for ddl in ddls(MODULE,r"main\.",NAMES):
            native.execute(ddl)
        for ddl in ddls(STORE,"",PRIOR_NAMES+NAMES):
            legacy.execute(ddl)
        assert snapshot(native)==first==snapshot(legacy)
        for table,expected in [
            ("task_contact_identity_bindings",("user_id","id")),
            ("task_contact_qualifications",("user_id","id")),
            ("task_mandate_qualifications",("user_id","mandate_id","qualification_id")),
            ("task_mandate_draft_claims",("user_id","draft_id")),
        ]:
            rows=native.execute("SELECT name FROM pragma_table_xinfo(?) WHERE pk>0 ORDER BY pk",(table,)).fetchall()
            assert tuple(r[0] for r in rows)==expected
        for table,count in [("task_contact_identity_bindings",0),("task_contact_qualifications",2),
                            ("task_mandate_qualifications",4),("task_mandate_draft_claims",5)]:
            fk=native.execute("SELECT id,seq,\"from\",\"to\" FROM pragma_foreign_key_list(?) ORDER BY id,seq",(table,)).fetchall()
            assert len(fk)==count
            assert all(row[2:]==("user_id","user_id") for row in fk if row[1]==0)
        native.rollback()
        assert snapshot(native)==[]



def test_native_exact_same_owner_fk_metadata_query_and_unique_catalogue_keys():
    sql=re.search(r'r#"(SELECT id,seq,"table","from","to".*?)"#',MODULE.read_text(),re.S).group(1)
    with sqlite3.connect(":memory:") as db:
        for ddl in ddls(PRIOR,r"main\.",PRIOR_NAMES)+ddls(MODULE,r"main\.",NAMES):
            db.execute(ddl)
        expected={
            "task_contact_identity_bindings":[],
            "task_contact_qualifications":[(0,0,"task_contact_identity_bindings","user_id","user_id"),
                                          (0,1,"task_contact_identity_bindings","identity_binding_id","id")],
            "task_mandate_qualifications":[(0,0,"task_contact_qualifications","user_id","user_id"),
                (0,1,"task_contact_qualifications","qualification_id","id"),
                (1,0,"task_mandates","user_id","user_id"),(1,1,"task_mandates","mandate_id","id")],
            "task_mandate_draft_claims":[(0,0,"task_contact_qualifications","user_id","user_id"),
                (0,1,"task_contact_qualifications","qualification_id","id"),
                (1,0,"task_mandate_operations","user_id","user_id"),
                (1,1,"task_mandate_operations","mandate_id","mandate_id"),
                (1,2,"task_mandate_operations","operation_id","operation_id")],
        }
        for table,rows in expected.items():
            assert db.execute(sql,(table,)).fetchall()==[row+("NO ACTION","NO ACTION","NONE") for row in rows]
        for table in expected:
            for index in db.execute("SELECT name FROM pragma_index_list(?) WHERE origin='u'",(table,)):
                keys=db.execute("SELECT name FROM pragma_index_xinfo(?) WHERE key=1 ORDER BY seqno",index).fetchall()
                assert keys and keys[0]==("user_id",)
