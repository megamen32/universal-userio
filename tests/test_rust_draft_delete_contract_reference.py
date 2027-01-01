"""Existing distinct draft DELETE, never Store.reject.

Actual legacy HTTP branch with a no-write recorder, and actual store method
only on a freshly owned fictional memory SQLite fixture. No real data,
credentials, provider, send, public route or production deletion.
"""
import ast
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
from urllib.parse import urlparse

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
SEED=ROOT/"rust/userio-read-store/tests/fixtures/draft_edit_effect.sql"


def test_actual_legacy_delete_route_raw_id_no_body_and_exact_response():
    tree=ast.parse((ROOT/"src/universal_userio/http_api.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="do_DELETE")
    branch=next(n for n in fn.body if isinstance(n,ast.If) and ast.unparse(n.test)=="path.startswith('/v1/drafts/')")
    wrapper=ast.parse("def admitted_delete(self,service,principal,path):\n    pass\n").body[0]
    wrapper.body=branch.body
    scope={}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])),"<existing draft DELETE>", "exec"),scope)
    for raw,selected,outcome in [("/v1/drafts/fixture-draft/?ignored=1","fixture-draft",True),
                                 ("/v1/drafts/%66ixture-draft","%66ixture-draft",False),
                                 ("/v1/drafts/","",False),
                                 ("/v1/drafts/a/b","a/b",True),
                                 ("/v1/drafts/fixture-draft","fixture-draft",ValueError("approved drafts are immutable receipts")),
                                 ("/v1/drafts/fixture-draft","fixture-draft",ValueError("draft changed during deletion"))]:
        calls=[]
        replies=[]
        def record(draft_id,*,user_id):
            calls.append((draft_id,user_id))
            if isinstance(outcome,Exception):
                raise outcome
            return outcome
        scope["admitted_delete"](SimpleNamespace(_reply=lambda status,body:replies.append((status,body))),
                                 SimpleNamespace(_store=SimpleNamespace(delete_draft=record)),
                                 SimpleNamespace(user_id="owner-a"),urlparse(raw).path)
        assert calls==[(selected,"owner-a")]
        assert replies==([(409,{"error":str(outcome)})] if isinstance(outcome,Exception)
                         else [(200,{"deleted":outcome})])


def fixture(status):
    connection=sqlite3.connect(":memory:")
    connection.row_factory=sqlite3.Row
    connection.executescript(SEED.read_text())
    if status is not None:
        connection.execute("INSERT INTO drafts VALUES ('owner-a','fixture-draft','fixture-chat','body',?,40000,'receipt')",(status,))
        connection.execute("INSERT INTO draft_context_snapshots VALUES ('owner-a','fixture-draft','fixture-context')")
    connection.commit()
    return connection


def count(connection,owner):
    return connection.execute("SELECT COUNT(*) FROM drafts WHERE user_id=? AND id='fixture-draft'",(owner,)).fetchone()[0]


def delete(connection):
    def owner(value):
        assert value=="owner-a"
        return value
    store=SimpleNamespace(_connection=connection,_lock=RLock(),_user=owner)
    return SQLiteUserIOStore.delete_draft(store,"fixture-draft",user_id="owner-a")


def test_actual_legacy_disposable_delete_exact_status_owner_no_expiry_and_repeat():
    for status in (None,"proposed","rejected","legacy-other","approved","sending","delivery_unknown"):
        db=fixture(status)
        try:
            before=db.total_changes
            blocked=status in {"approved","sending","delivery_unknown"}
            if blocked:
                with pytest.raises(ValueError,match="approved drafts are immutable receipts"):
                    delete(db)
            else:
                assert delete(db)==(status is not None)
                assert delete(db) is False
            assert count(db,"owner-a")==int(blocked)
            assert count(db,"owner-b")==1
            assert db.execute("SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old-other'").fetchone()[0]==1
            assert db.total_changes-before==int(status is not None and not blocked)
            assert not db.in_transaction
        finally:
            db.close()


def test_actual_legacy_disposable_delete_cas_and_commit_failure_keep_row():
    cases=[
        ("CREATE TRIGGER fixture_race BEFORE DELETE ON drafts WHEN old.user_id='owner-a' AND old.id='fixture-draft' BEGIN SELECT RAISE(IGNORE); END",ValueError),
        ("CREATE TRIGGER fixture_defer AFTER DELETE ON drafts WHEN old.user_id='owner-a' AND old.id='fixture-draft' BEGIN INSERT INTO fixture_child VALUES (999); END",sqlite3.IntegrityError),
    ]
    for trigger,error in cases:
        db=fixture("proposed")
        try:
            db.execute(trigger)
            with pytest.raises(error):
                delete(db)
            assert count(db,"owner-a")==1 and count(db,"owner-b")==1
            assert not db.in_transaction
        finally:
            db.close()
