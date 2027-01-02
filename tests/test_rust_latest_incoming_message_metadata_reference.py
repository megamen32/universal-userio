import ast
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/latest_incoming_message_metadata.rs"
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/latest_incoming_message_metadata.sql"


def latest(owner,chat):
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIXTURE.read_text())
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="latest_incoming_message")
    alias=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="resolve_conversation_id")
    ns={}
    exec(compile(ast.Module(body=[fn,alias],type_ignores=[]),str(LEGACY),"exec"),ns)
    try:
        # Capture only the selected source/id, before message() could access
        # body or attachments. Fixture has no such columns.
        store=SimpleNamespace(_user=lambda u:u,_lock=nullcontext(),_connection=db,
                              message=lambda mid,*,source,user_id:(source,mid))
        store.resolve_conversation_id=lambda cid,*,user_id:ns["resolve_conversation_id"](store,cid,user_id=user_id)
        expected=ns["latest_incoming_message"](store,chat,user_id=owner)
        sql="SELECT source,message_id FROM main.messages"+SOURCE.read_text().split('"SELECT source,message_id FROM main.messages',1)[1].split('"',1)[0]
        row=db.execute(sql,(owner,chat)).fetchone()
        actual=None if row is None else tuple(row)
        assert actual==expected
        return actual
    finally:
        db.close()


def test_latest_incoming_received_rowid_and_one_alias_hop():
    assert latest("fictional-a","canonical")==("other","latest-tie")
    assert latest("fictional-a","old")==("other","latest-tie")
    assert latest("fictional-a","chain")==("local","old-only")


def test_foreign_owner_alias_and_no_incoming_are_absent():
    assert latest("fictional-b","canonical")==("local","foreign-latest")
    assert latest("fictional-a","foreign-alias") is None
    assert latest("fictional-a","only-outgoing") is None
    assert latest("fictional-a","missing") is None
    assert latest("fictional-missing","canonical") is None
