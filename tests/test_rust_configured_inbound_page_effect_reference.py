from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_complete_page_cursor_after_row_and_workspace_readback():
    source=(RUST/"configured_inbound_page.rs").read_text()
    body=source.split("fn stage_complete_text_page",1)[1]
    assert body.index("savepoint()")<body.index("stage_complete_text_rows_with_sms(")<body.index("after(&phase)")<body.index("apply_cursor(")<body.index("result.recheck(")<body.index("phase.commit()")

def test_actual_cursor_cas_sql_is_exact_and_rollbackable():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));INSERT INTO user_preferences VALUES('owner','cursor','before',1),('other','cursor','foreign',1);")
    db.execute("BEGIN")
    sql=(RUST/"inbound_cursor_update.sql").read_text()
    assert db.execute(sql,("after",2,"owner","cursor","wrong",1)).rowcount==0
    assert db.execute(sql,("after",2,"owner","cursor","before",1)).rowcount==1
    assert db.execute("SELECT value FROM user_preferences WHERE user_id='owner'").fetchone()==("after",)
    db.rollback()
    assert db.execute("SELECT user_id,value FROM user_preferences ORDER BY user_id").fetchall()==[("other","foreign"),("owner","before")]
