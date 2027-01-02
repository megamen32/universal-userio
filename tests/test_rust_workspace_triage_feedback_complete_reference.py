"""Compare actual legacy ignore-rule mutation with the native fixed SQL.

The source-only native transaction tests separately check committed full
feedback shape and rollback of all effects on missing scope/readback.
"""
import ast
import json
import sqlite3
import pytest
from pathlib import Path
from threading import RLock
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
SRC=ROOT/"rust/userio-read-store/src"
FIXTURE=SRC.parent/"tests/fixtures/workspace_triage_feedback_complete.sql"
RULE=SRC/"workspace_feedback_ignore_rule.sql"
EXCLUSION=SRC/"workspace_feedback_ignore_exclusion.sql"
RETIRE=SRC/"workspace_feedback_ignore_retire.sql"
REVISION=SRC/"workspace_feedback_ignore_revision.sql"


def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIXTURE.read_text())
    return db


def actual_legacy_ignore(db,owner,chat):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(node for node in tree.body if isinstance(node,ast.ClassDef) and node.name=="SQLiteUserIOStore")
    names={"set_workspace_chat_rule","resolve_conversation_id","_workspace_conversation_id",
           "_invalidate_workspace_events_for_chat","_bump_workspace_policy","user_preference"}
    fns=[node for node in cls.body if isinstance(node,ast.FunctionDef) and node.name in names]
    assert len(fns)==len(names)
    clock=iter((14.0,15.0))
    scope={"time":SimpleNamespace(time=lambda:next(clock))}
    exec(compile(ast.Module(body=fns,type_ignores=[]),"<legacy ignore policy>","exec"),scope)
    store=SimpleNamespace(_connection=db,_lock=RLock(),_user=lambda user:user,
                          evaluate_workspace_chat=lambda **kw:{"allowed":False})
    for fn in fns:
        if fn.name=="_workspace_conversation_id":
            setattr(store,fn.name,scope[fn.name])
        else:
            setattr(store,fn.name,lambda *a,name=fn.name,**k:scope[name](store,*a,**k))
    return scope["set_workspace_chat_rule"](store,conversation_id=chat,action="ignore",
                                           reason="importance triage feedback",user_id=owner)


def contents(db):
    return {table:[tuple(row) for row in db.execute(f"SELECT * FROM {table} ORDER BY 1,2")]
            for table in ("workspace_chat_rules","workspace_exclusions","workspace_events","user_preferences")}


def test_fixed_ignore_sql_matches_legacy_and_retires_only_exact_owner_chat():
    legacy,native=fixture(),fixture()
    try:
        assert actual_legacy_ignore(legacy,"owner-a","chat")=={"allowed":False}
        with native:
            assert native.execute(RULE.read_text(),("owner-a","chat",14.0)).rowcount==1
            assert native.execute(EXCLUSION.read_text(),("owner-a","chat","mail",14.0)).rowcount==1
            assert native.execute(RETIRE.read_text(),("owner-a","chat")).rowcount==2
            assert native.execute(REVISION.read_text(),("owner-a",15.0)).rowcount==1
        assert contents(native)==contents(legacy)
        assert tuple(native.execute("SELECT action,reason,created_at,updated_at FROM workspace_chat_rules WHERE user_id='owner-a'").fetchone())==("ignore","importance triage feedback",10.0,14.0)
        assert native.execute("SELECT COUNT(*) FROM workspace_events WHERE eligible=0").fetchone()[0]==2
    finally:
        legacy.close()
        native.close()


def legacy_expiry_in_transaction(db):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    fn=next(node for node in ast.walk(tree) if isinstance(node,ast.FunctionDef)
            and node.name=="_expire_proposed_drafts_locked")
    scope={"DRAFT_RETENTION_SECONDS":3*24*60*60,"json":json}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy transactional expiry>","exec"),scope)
    return scope[fn.name](SimpleNamespace(_connection=db),user_id="owner-a",now=3000000.0)


def all_state(db):
    base=contents(db)
    for table in ("workspace_triage","drafts","draft_context_snapshots","draft_reply_origins"):
        base[table]=[tuple(row) for row in db.execute(f"SELECT * FROM {table} ORDER BY 1,2")]
    return base


def apply_fixed_sql_with_legacy_expiry(db):
    # Real checked-in fixed SQL plus the legacy in-transaction expiry
    # reference. This does not claim that Rust was compiled/executed.
    feedback=SRC/"workspace_triage_feedback_update.sql"
    assert db.execute(feedback.read_text(),("ignore_chat","mcp:fixture",12.0,13.0,"owner-a",1,"req")).rowcount==1
    assert legacy_expiry_in_transaction(db)==1
    assert db.execute(RULE.read_text(),("owner-a","chat",14.0)).rowcount==1
    assert db.execute(EXCLUSION.read_text(),("owner-a","chat","mail",14.0)).rowcount==1
    assert db.execute(RETIRE.read_text(),("owner-a","chat")).rowcount==2
    assert db.execute(REVISION.read_text(),("owner-a",15.0)).rowcount==1
    # Native stage checks corresponding readback before commit.
    actual=tuple(db.execute("SELECT action,reason,created_at,updated_at FROM workspace_chat_rules WHERE user_id='owner-a'").fetchone())
    if actual!=("ignore","importance triage feedback",10.0,14.0):
        raise ValueError("rule readback mismatch")


def test_atomic_sql_boundary_success_and_full_rollback_reference():
    success,failed=fixture(),fixture()
    try:
        with success:
            apply_fixed_sql_with_legacy_expiry(success)
        assert tuple(success.execute("SELECT feedback_label,feedback_actor,feedback_at,draft_ids_json FROM workspace_triage WHERE user_id='owner-a'").fetchone())==("ignore_chat","mcp:fixture",12.0,'["fresh"]')
        assert success.execute("SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old'").fetchone()[0]==0
        assert success.execute("SELECT COUNT(*) FROM drafts WHERE user_id='owner-b' AND id='old'").fetchone()[0]==1
        failed.execute("""CREATE TRIGGER sabotage_rule AFTER UPDATE ON workspace_chat_rules
             WHEN NEW.user_id='owner-a' BEGIN UPDATE workspace_chat_rules SET action='allow'
             WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END""")
        before=all_state(failed)
        with pytest.raises(ValueError,match="rule readback mismatch"):
            with failed:
                apply_fixed_sql_with_legacy_expiry(failed)
        assert all_state(failed)==before
    finally:
        success.close()
        failed.close()
