"""Actual legacy feedback UPDATE and same-owner transaction readback facts.

Fictional data only; the Rust tests cover actual rollback and refusal. This
does not exercise the separate legacy triage projection/draft expiry or rule
continuation for ignore_chat.
"""
import sqlite3
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
SRC=ROOT/"rust/userio-read-store/src"
FIXTURE=SRC.parent/"tests/fixtures/workspace_triage_feedback_store.sql"
OBSERVE=SRC/"workspace_triage_feedback_observe.sql"
SEND=SRC/"owner_send_preference_value.sql"
UPDATE=SRC/"workspace_triage_feedback_update.sql"


def fixture():
    db=sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    return db


def test_feedback_observation_exact_owner_event_request_status_and_readback():
    db=fixture()
    try:
        observe,update=OBSERVE.read_text(),UPDATE.read_text()
        assert db.execute(observe,("owner-a",1,"req")).fetchall()==[
            ("owner-a",1,"req","completed",None,None,None,1.0)]
        assert db.execute(observe,("owner-a",1,"wrong")).fetchall()==[]
        assert db.execute(observe,("owner-a",2,"req2")).fetchone()[3]=="review"
        for label,stamp,updated in [("important",12.0,13.0),("important",14.0,15.0),("ignore_chat",16.0,17.0)]:
            with db:
                assert db.execute(update,(label,"mcp:fixture",stamp,updated,"owner-a",1,"req")).rowcount==1
                assert db.execute(observe,("owner-a",1,"req")).fetchall()==[
                    ("owner-a",1,"req","completed",label,"mcp:fixture",stamp,updated)]
        assert db.execute(observe,("owner-b",1,"req")).fetchall()==[
            ("owner-b",1,"req","completed",None,None,None,3.0)]
        assert db.execute("SELECT COUNT(*) FROM workspace_chat_rules").fetchone()[0]==0
    finally:
        db.close()


def test_feedback_readback_detects_sabotage_and_send_preference_has_exact_precedence():
    db=fixture()
    try:
        observe,update,send=OBSERVE.read_text(),UPDATE.read_text(),SEND.read_text()
        assert db.execute(send,("owner-a",)).fetchone()==("1",)
        assert db.execute(send,("owner-b",)).fetchone()==("0",)
        with db:
            db.execute("INSERT INTO user_preferences VALUES ('owner-a','capability:send','off',0)")
            assert db.execute(send,("owner-a",)).fetchone()==("off",)
        before=db.execute(observe,("owner-a",1,"req")).fetchall()
        db.execute("""CREATE TRIGGER sabotage AFTER UPDATE ON workspace_triage
                       WHEN NEW.user_id='owner-a' BEGIN UPDATE workspace_triage
                       SET feedback_label='wrong' WHERE user_id=NEW.user_id AND event_seq=NEW.event_seq; END""")
        db.execute("BEGIN")
        assert db.execute(update,("important","mcp:fixture",12.0,13.0,"owner-a",1,"req")).rowcount==1
        assert db.execute(observe,("owner-a",1,"req")).fetchall()!=[
            ("owner-a",1,"req","completed","important","mcp:fixture",12.0,13.0)]
        db.rollback()
        assert db.execute(observe,("owner-a",1,"req")).fetchall()==before
    finally:
        db.close()
