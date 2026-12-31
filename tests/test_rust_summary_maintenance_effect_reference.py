from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_summary_stage_precedes_search():
    parent=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert parent.index("stage_isolated_summary_maintenance(")<parent.index("stage_search_structure_without_scalar(tx)")
    assert "MissingPostBasePhase::ConversationSummariesMaintenance" not in parent

def test_sql_effects_preserve_other_owner_and_rollback():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,updated_at REAL,PRIMARY KEY(user_id,conversation_id));INSERT INTO conversation_summaries VALUES('a','c',' old ',1),('b','c','untouched',2),('a','d','stale',3);")
    db.execute("BEGIN")
    update=(RUST/"summary_maintenance_update.sql").read_text()
    delete=(RUST/"summary_maintenance_delete.sql").read_text()
    assert db.execute(update,("old","a","c"," old ",1)).rowcount==1
    assert db.execute(update,("oops","b","c"," old ",1)).rowcount==0
    assert db.execute(delete,("a","d","stale",3)).rowcount==1
    assert db.execute("SELECT user_id,conversation_id,summary FROM conversation_summaries ORDER BY 1,2").fetchall()==[("a","c","old"),("b","c","untouched")]
    db.rollback()
    assert db.execute("SELECT COUNT(*) FROM conversation_summaries").fetchone()==(3,)
    assert db.execute("SELECT summary FROM conversation_summaries WHERE user_id='a' AND conversation_id='c'").fetchone()==(" old ",)
