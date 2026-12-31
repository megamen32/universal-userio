"""Execute exact native aggregate SQL and actual legacy status on toy rows."""
import ast
import json
import pathlib
import re
import sqlite3
import typing

ROOT = pathlib.Path(__file__).resolve().parents[1]
CRATE = ROOT / "rust/userio-read-store"
FP = "a" * 32

def fixed_sql(name):
    text = (CRATE / "src/semantic_coverage_observation.rs").read_text()
    return re.search(r'const ' + name + r': &str = r#"(.*?)"#;', text, re.S).group(1)

def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript((CRATE / "tests/fixtures/semantic_coverage_observation.sql").read_text())
    return db

def native_counts(db, owner, fingerprint, scope):
    selected = json.dumps(scope) if scope else None
    live = db.execute(fixed_sql("LIVE_SQL"), (owner, selected)).fetchone()[0]
    indexed, chunks, errors, partial = db.execute(fixed_sql("STATE_SQL"), (owner, fingerprint, selected)).fetchone()
    pending = db.execute(fixed_sql("PENDING_SQL"), (owner, fingerprint, selected)).fetchone()[0]
    maximum = db.execute(fixed_sql("FRONTIER_SQL"), (owner,)).fetchone()[0]
    rows = db.execute(fixed_sql("CHECKPOINT_SQL"), (owner, fingerprint)).fetchall()
    assert len(rows) <= 1
    checkpoint = rows[0][0] if rows else 0
    return dict(checkpoint=checkpoint, max_rowid=maximum, live_messages=live,
        indexed_messages=indexed, indexed_chunks=chunks, pending=pending, errors=errors,
        partial=partial, scope_conversations=len(scope))

def legacy_counts(db, owner, fingerprint, scope):
    source = ast.parse((ROOT / "src/universal_userio/semantic_index.py").read_text())
    node = next(n for n in source.body if isinstance(n,ast.FunctionDef) and n.name=="_status_from_db")
    def checkpoint(_store, uid, fp):
        row = db.execute("SELECT checkpoint FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?", (uid,fp)).fetchone()
        return row[0] if row else 0
    env={"Any":typing.Any,"Sequence":typing.Sequence,"scope_checkpoint":checkpoint}
    exec(compile(ast.Module(body=[node],type_ignores=[]),"legacy","exec"),env)
    result=env["_status_from_db"](None,db,owner,fingerprint,scope)
    result.pop("coverage_ratio");result.pop("complete")
    return result

def test_global_and_duplicate_conversation_scope_match_legacy():
    db=fixture()
    for scope in ([],["a","a"],["b"],["a","b"],["missing"]):
        assert native_counts(db,"fictional-owner",FP,scope)==legacy_counts(db,"fictional-owner",FP,scope)
    assert native_counts(db,"fictional-owner",FP,[])==dict(checkpoint=12,max_rowid=20,live_messages=4,indexed_messages=3,indexed_chunks=9,pending=7,errors=2,partial=1,scope_conversations=0)
    assert native_counts(db,"fictional-owner",FP,["a","a"])==dict(checkpoint=12,max_rowid=20,live_messages=2,indexed_messages=2,indexed_chunks=5,pending=3,errors=1,partial=0,scope_conversations=2)
    db.close()

def test_foreign_fingerprint_absent_checkpoint_and_pending_scope_fallback():
    db=fixture()
    for owner,fingerprint,scope in [("fictional-foreign",FP,["a"]),("fictional-owner","b"*32,[]),("fictional-owner","c"*32,[]),("fictional-owner",FP,["b"])]:
        assert native_counts(db,owner,fingerprint,scope)==legacy_counts(db,owner,fingerprint,scope)
    assert db.execute(fixed_sql("CHECKPOINT_SQL"),("fictional-owner","c"*32)).fetchall()==[]
    assert native_counts(db,"fictional-owner",FP,["b"])["pending"]==2
    assert native_counts(db,"fictional-owner",FP,["missing"])["pending"]==0
    db.close()
