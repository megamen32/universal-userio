import ast
import re
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/message_metadata_ambiguity_read.rs"
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/message_metadata_ambiguity_read.sql"


def native_sql(source):
    text=SOURCE.read_text()
    def const(name):
        return re.search(r'const '+name+r':\s*&str\s*=\s*"([^"]*)";',text).group(1)
    if source in {"mail","email","gmail"}:
        fragment=const("MAIL_FAMILY")
    elif source:
        fragment=const("EXACT_SOURCE")
    else:
        fragment=""
    return const("SELECT_METADATA")+fragment+const("ACTIVE_ORDER_LIMIT")


def legacy_selection(db, owner, key, source):
    node=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
              if isinstance(n,ast.FunctionDef) and n.name=="message")
    end=next(i for i,n in enumerate(node.body) if isinstance(n,ast.Assign)
             and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="result")
    node.body=node.body[:end]+[ast.Return(value=ast.Call(func=ast.Name(id="tuple",ctx=ast.Load()),
        args=[ast.Subscript(value=ast.Name(id="rows",ctx=ast.Load()),slice=ast.Constant(0),ctx=ast.Load())],keywords=[]))]
    ast.fix_missing_locations(node)
    ns={}
    exec(compile(ast.Module(body=[node],type_ignores=[]),str(LEGACY),"exec"),ns)

    class MetadataConnection:
        def execute(self,sql,args):
            # Preserve exact legacy WHERE/order/limit; omit actual sensitive
            # SELECT columns. This fictional schema has no body or sender.
            return db.execute("SELECT source,message_id,conversation_id FROM messages"+sql.split("FROM messages",1)[1],args)

    store=SimpleNamespace(_user=lambda u:u,_lock=nullcontext(),_connection=MetadataConnection())
    return ns[node.name](store,key,source=source,user_id=owner)


def both(owner,key,source):
    db=sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    try:
        args=(owner,key) if not source or source in {"mail","email","gmail"} else (owner,key,source)
        rows=db.execute(native_sql(source),args).fetchall()
        if len(rows)>1:
            with pytest.raises(ValueError,match="ambiguous"):
                legacy_selection(db,owner,key,source)
            return "ambiguous"
        result=rows[0] if rows else None
        assert legacy_selection(db,owner,key,source)==result
        return result
    finally:
        db.close()


def test_broad_and_exact_source_ambiguity():
    assert both("fictional-a","same",None)=="ambiguous"
    assert both("fictional-a","same","")=="ambiguous"
    assert both("fictional-a","same","local")==("local","same","local-chat")
    assert both("fictional-a","same","LOCAL") is None


def test_mail_family_aliases_deleted_and_owner_isolation():
    for source in ("mail","email","gmail"):
        assert both("fictional-a","mail-key",source)=="ambiguous"
        assert both("fictional-a","unique-mail",source)==("gmail:fictional","unique-mail","gmail-chat")
    assert both("fictional-a","mail-key","gmail:fictional")==("gmail:fictional","mail-key","gmail-chat")
    assert both("fictional-a","foreign-only",None) is None
    assert both("fictional-b","same",None)==("local","same","foreign-chat")
    assert both("fictional-a","missing",None) is None
