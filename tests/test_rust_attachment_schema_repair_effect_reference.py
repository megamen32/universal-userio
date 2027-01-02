from pathlib import Path
import sqlite3,re

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def ddl(file,name):
    text=(RUST/file).read_text()
    return re.search(r"const "+name+r': &str = r#"(.*?)"#;',text,re.S).group(1)

def test_actual_existing_lexical_attachment_repair_binding():
    source=(RUST/"search_structure_prefix.rs").read_text()
    assert "repair_missing_attachment_structure(tx)" in source
    assert "validate_existing_lexical_base(tx)" in source

def test_missing_trigger_can_be_restored_without_replacing_existing():
    db=sqlite3.connect(":memory:")
    db.execute(ddl("search_relational_base_schema.rs","ATTACHMENT_TEXT"))
    db.execute(ddl("attachment_fts_base_schema.rs","FTS"))
    insert=ddl("attachment_fts_base_schema.rs","INSERT_TRIGGER")
    delete=ddl("attachment_fts_base_schema.rs","DELETE_TRIGGER")
    db.execute(insert)
    db.execute(delete)
    db.execute("INSERT INTO attachment_search_text VALUES('a','fixture','m',0,'existing text')")
    db.commit()
    db.execute("BEGIN")
    db.execute("DROP TRIGGER attachment_text_delete")
    db.execute(insert)
    db.execute(delete)
    assert db.execute("SELECT COUNT(*) FROM attachment_search_fts WHERE attachment_search_fts MATCH 'existing'").fetchone()==(1,)
    db.execute("DELETE FROM attachment_search_text")
    assert db.execute("SELECT COUNT(*) FROM attachment_search_fts WHERE attachment_search_fts MATCH 'existing'").fetchone()==(0,)
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM attachment_search_fts WHERE attachment_search_fts MATCH 'existing'").fetchone()==(1,)
