from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_postcommit_receipt_consumes_retained_evidence_and_checks_reader():
    source=(RUST/"configured_inbound_page.rs").read_text()
    body=source.split("fn verify_committed",1)[1]
    assert "self," in body and "is_autocommit()" in body
    compact="".join(body.split())
    assert "self.evidence.recheck(&writer_snapshot" in compact
    assert "self.evidence.recheck(&reader_snapshot" in compact
    assert "verify_cursor_readback(&writer_snapshot" in body
    assert "verify_cursor_readback(&reader_snapshot" in body
    assert "DurableTextPageReceipt" in body and "self.scope.matches" in body

def test_sqlite_committed_cursor_timestamp_visible_to_separate_reader(tmp_path):
    path=tmp_path/"fixture.sqlite3"
    writer=sqlite3.connect(path)
    writer.execute("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key))")
    writer.execute("INSERT INTO user_preferences VALUES('owner','cursor','old',1)")
    writer.commit()
    reader=sqlite3.connect(f"file:{path}?mode=ro",uri=True)
    writer.execute("BEGIN")
    writer.execute((RUST/"inbound_cursor_update.sql").read_text(),("new",2,"owner","cursor","old",1))
    assert reader.execute("SELECT value,updated_at FROM user_preferences").fetchone()==("old",1)
    writer.commit()
    assert reader.execute("SELECT value,updated_at FROM user_preferences").fetchone()==("new",2)
    writer.execute("UPDATE user_preferences SET updated_at=3")
    writer.commit()
    assert reader.execute("SELECT value,updated_at FROM user_preferences").fetchone()!=("new",2)
    reader.close();writer.close()
