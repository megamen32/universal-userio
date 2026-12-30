from pathlib import Path
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
NATIVE=ROOT/"rust/userio-read-store/src/phone_alias_base_schema.rs"
LEGACY=ROOT/"src/universal_userio/store.py"


def ddl(path,prefix):
    return re.search(r"CREATE TABLE IF NOT EXISTS "+prefix+
                     r"phone_conversation_aliases\b.*?;",path.read_text(),re.S).group()


def test_exact_fixed_legacy_table_definition():
    assert ddl(NATIVE,r"main\.").replace("main.","")==ddl(LEGACY,"")


def snapshot(db):
    return db.execute("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY name").fetchall()


def test_fixed_create_idempotence_and_rollback():
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        native.execute(ddl(NATIVE,r"main\."))
        before=snapshot(native)
        native.execute(ddl(NATIVE,r"main\."))
        legacy.execute(ddl(LEGACY,""))
        assert snapshot(native)==before==snapshot(legacy)
        assert [r[1:6] for r in native.execute("PRAGMA table_xinfo(phone_conversation_aliases)")] == [
            ("user_id","TEXT",1,None,1),("old_id","TEXT",1,None,2),
            ("canonical_id","TEXT",1,None,0)]
        native.rollback()
        assert snapshot(native)==[]



def test_native_metadata_queries_match_exact_legacy_composite_owner_key():
    source=NATIVE.read_text()
    columns=re.search(r'r#"(SELECT name,type,"notnull".*?)"#',source,re.S).group(1)
    keys=re.search(r'r#"(SELECT name,desc,coll,cid.*?)"#',source,re.S).group(1)
    with sqlite3.connect(":memory:") as db:
        db.execute(ddl(LEGACY,""))
        assert db.execute(columns,("phone_conversation_aliases",)).fetchall()==[
            ("user_id","TEXT",1,None,1,0),("old_id","TEXT",1,None,2,0),
            ("canonical_id","TEXT",1,None,0,0)]
        index=db.execute("""SELECT name FROM pragma_index_list('phone_conversation_aliases')
                          WHERE origin='pk'""").fetchone()[0]
        assert [r[:3] for r in db.execute(keys,(index,))]==[
            ("user_id",0,"BINARY"),("old_id",0,"BINARY")]
    assert not re.search(r"(?i)(?:FROM|INTO|UPDATE)\s+(?:main\.)?phone_conversation_aliases",source)
