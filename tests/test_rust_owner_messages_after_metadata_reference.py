import ast
import re
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/owner_messages_after_metadata.rs"
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/owner_messages_after_metadata.sql"


def native_const(name):
    return re.search(r'const '+name+r':\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)


def legacy_rows(db,owner,chat,message_id):
    tree=ast.parse(LEGACY.read_text())
    functions=[next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name==name)
               for name in ("owner_messages_after","_message_anchor","resolve_conversation_id")]
    # Preserve all legacy query predicates and reverse order; avoid body
    # selection and return metadata tuples only.
    functions[0].body[-1]=ast.parse("return [tuple(row) for row in reversed(rows)]").body[0]
    module=ast.fix_missing_locations(ast.Module(body=functions,type_ignores=[]))
    ns={}
    exec(compile(module,str(LEGACY),"exec"),ns)

    class MetadataConnection:
        def execute(self,sql,args):
            if "SELECT message_id,body,received_at,direction" in sql:
                sql=sql.replace("SELECT message_id,body,received_at,direction","SELECT message_id,received_at,direction")
            return db.execute(sql,args)

    store=SimpleNamespace(_lock=nullcontext(),_connection=MetadataConnection(),_user=lambda u:u)
    store.resolve_conversation_id=lambda cid,*,user_id:ns["resolve_conversation_id"](store,cid,user_id=user_id)
    store._message_anchor=lambda user,cid,mid:ns["_message_anchor"](store,user,cid,mid)
    return ns["owner_messages_after"](store,chat,message_id,user_id=owner)


def native_rows(db,owner,chat,message_id):
    alias=db.execute(native_const("ALIAS_SQL"),(owner,chat)).fetchone()
    cid=alias[0] if alias else chat
    if message_id.startswith("rowid:"):
        try:
            rowid=int(message_id[6:])
        except ValueError:
            return []
        rows=db.execute(native_const("ANCHOR_ROWID_SQL"),(owner,cid,rowid)).fetchall()
    else:
        rows=db.execute(native_const("ANCHOR_KEY_SQL"),(owner,cid,message_id)).fetchall()
    if len(rows)!=1:
        return []
    return [tuple(row) for row in reversed(db.execute(native_const("OUTGOING_SQL"),(owner,cid,rows[0][0])).fetchall())]


def both(owner,chat,message):
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIXTURE.read_text())
    try:
        actual=native_rows(db,owner,chat,message)
        assert legacy_rows(db,owner,chat,message)==actual
        return [r[0] for r in actual]
    finally:
        db.close()


def test_deleted_anchor_latest_five_reverse_strict_tie_and_unicode_rowid():
    latest=["out-13","out-14","out-15","out-16","out-17"]
    assert both("fictional-a","canonical","anchor")==latest
    assert both("fictional-a","old","anchor")==latest
    assert both("fictional-a","canonical","rowid: +١_٠ ")==latest
    assert both("fictional-a","canonical","rowid:16")==["out-17"]


def test_ambiguous_missing_alias_and_foreign_scope():
    for anchor in ("ambiguous","missing","rowid:invalid","rowid:999"):
        assert both("fictional-a","canonical",anchor)==[]
    assert both("fictional-a","foreign-alias","anchor")==[]
    assert both("fictional-a","chain","old-anchor")==["old-out"]
    assert both("fictional-b","canonical","anchor")==["foreign-out"]


def test_out_of_range_legacy_bind_is_not_successful_absence():
    with pytest.raises(OverflowError):
        both("fictional-a","canonical","rowid:9223372036854775808")
