from pathlib import Path
import ast
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/task_endpoint_metadata_additive.rs"
BASE_MODULE=ROOT/"rust/userio-read-store/src/task_mandate_qualification_claims_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"
NAMES=("task_contact_identity_bindings","task_contact_qualifications")


def native_additions():
    return re.findall(r'"(ALTER TABLE main\.task_contact_\w+ ADD COLUMN endpoint_id[^"]+)"',MODULE.read_text())


def legacy_additions():
    tree=ast.parse(STORE.read_text())
    fn=next(x for x in ast.walk(tree) if isinstance(x,ast.FunctionDef) and x.name=="_data_schema")
    loop=next(x for x in ast.walk(fn) if isinstance(x,ast.For)
              and isinstance(x.iter,ast.Tuple) and ast.literal_eval(x.iter)==NAMES)
    joined=next(x for x in ast.walk(loop) if isinstance(x,ast.JoinedStr)
                and "ADD COLUMN endpoint_id" in ast.unparse(x))
    return ["ALTER TABLE "+table+str(joined.values[-1].value) for table in NAMES]


def current_ddls():
    return [re.search(r"CREATE TABLE IF NOT EXISTS "+name+r"\b.*?;",STORE.read_text(),re.S).group()
            for name in NAMES]


def snapshot(db):
    return db.execute("SELECT name,type,rootpage,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_exact_two_fixed_legacy_additions_and_no_data_operation():
    assert [sql.replace("main.","",1) for sql in native_additions()]==legacy_additions()
    source=MODULE.read_text()
    assert "stage_task_endpoint_metadata(" in source
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO)\b",source)


def test_old_empty_schema_variants_exact_metadata_preserved_and_rollback():
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy,sqlite3.connect(":memory:") as fresh:
        for ddl in current_ddls():
            old=ddl.replace("endpoint_id TEXT NOT NULL,","")
            native.execute(old)
            legacy.execute(old)
            fresh.execute(ddl)
        native.execute("BEGIN")
        before=snapshot(native)
        for sql in native_additions():
            native.execute(sql)
        for sql in legacy_additions():
            legacy.execute(sql)
        assert snapshot(native)==snapshot(legacy)
        for name in NAMES:
            rows=native.execute("SELECT name,type,\"notnull\",dflt_value,pk,hidden FROM pragma_table_xinfo(?)",(name,)).fetchall()
            assert next(r for r in rows if r[0]=="endpoint_id")==("endpoint_id","TEXT",1,"''",0,0)
            fresh_default=fresh.execute("SELECT dflt_value FROM pragma_table_xinfo(?) WHERE name='endpoint_id'",(name,)).fetchone()
            assert fresh_default==(None,)
            assert native.execute("SELECT rootpage FROM sqlite_schema WHERE name=?",(name,)).fetchone()==legacy.execute("SELECT rootpage FROM sqlite_schema WHERE name=?",(name,)).fetchone()
        native.rollback()
        assert snapshot(native)==before



def test_native_endpoint_metadata_query_distinguishes_empty_default_from_space():
    source=BASE_MODULE.read_text()
    query=re.search(r'r#"(SELECT name,type,"notnull",dflt_value,pk,hidden.*?)"#',source,re.S).group(1)
    with sqlite3.connect(":memory:") as db:
        base=current_ddls()[0].replace("endpoint_id TEXT NOT NULL,","")
        db.execute(base)
        assert db.execute(query,(NAMES[0],)).fetchone() is None
        db.execute(native_additions()[0])
        assert db.execute(query,(NAMES[0],)).fetchone()==("endpoint_id","TEXT",1,"''",0,0)
    with sqlite3.connect(":memory:") as db:
        db.execute(base)
        db.execute("ALTER TABLE task_contact_identity_bindings ADD COLUMN endpoint_id TEXT NOT NULL DEFAULT ' '")
        assert db.execute(query,(NAMES[0],)).fetchone()==("endpoint_id","TEXT",1,"' '",0,0)
