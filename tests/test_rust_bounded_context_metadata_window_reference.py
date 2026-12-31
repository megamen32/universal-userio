import ast
import re
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/bounded_context_metadata_window.rs"
ANCHORS=ROOT/"rust/userio-read-store/src/owner_messages_after_metadata.rs"
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/bounded_context_metadata_window.sql"
LIMITS={"message_count":3,"max_message_count":10,"token_budget":100,"max_token_budget":1000}


def const(path,name):
    return re.search(r'const '+name+r':\s*&str\s*=\s*"([^"]*)";',path.read_text()).group(1)


def legacy_window(db,owner,chat,**args):
    tree=ast.parse(LEGACY.read_text())
    functions=[next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name==name)
               for name in ("bounded_conversation_context","_message_anchor","resolve_conversation_id")]
    fn=functions[0]
    end=next(i for i,n in enumerate(fn.body) if isinstance(n,ast.Assign)
             and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="records")
    fn.body=fn.body[:end]+ast.parse("return [tuple(row) for row in reversed(rows)]").body
    ns={}
    exec(compile(ast.fix_missing_locations(ast.Module(body=functions,type_ignores=[])),str(LEGACY),"exec"),ns)

    class MetadataConnection:
        def execute(self,sql,values):
            if "SELECT rowid AS message_rowid" in sql:
                sql=sql.replace("SELECT rowid AS message_rowid,source,message_id,sender,body,direction,received_at",
                                "SELECT rowid,source,message_id,direction,received_at")
            return db.execute(sql,values)
    store=SimpleNamespace(_lock=nullcontext(),_connection=MetadataConnection(),_user=lambda u:u,
                          context_settings=lambda **_:LIMITS)
    store.resolve_conversation_id=lambda cid,*,user_id:ns["resolve_conversation_id"](store,cid,user_id=user_id)
    store._message_anchor=lambda user,cid,mid,source="",rowid=None:ns["_message_anchor"](store,user,cid,mid,source,rowid)
    return ns[fn.name](store,chat,user_id=owner,**args)


def native_window(db,owner,chat,**args):
    alias=db.execute(const(ANCHORS,"ALIAS_SQL"),(owner,chat)).fetchone()
    cid=alias[0] if alias else chat
    count=args.get("message_limit",LIMITS["message_count"])
    tokens=args.get("token_limit",LIMITS["token_budget"])
    if not 0<=count<=LIMITS["max_message_count"]:
        raise ValueError("message_limit")
    if not 0<=tokens<=LIMITS["max_token_budget"]:
        raise ValueError("token_limit")
    if count==0 or tokens==0:return []
    if not db.execute(const(SOURCE,"CONVERSATION_EXISTS"),(owner,cid)).fetchone():
        raise KeyError("conversation not found")
    current=args.get("before_message_id") or args.get("current_message_id","")
    source=args.get("current_message_source","")
    rowid=args.get("current_message_rowid")
    anchor=None
    if current or rowid is not None:
        if rowid is None and current.startswith("rowid:"):
            try:rowid=int(current[6:])
            except ValueError:return []
        if rowid is not None:
            rows=db.execute(const(ANCHORS,"ANCHOR_ROWID_SQL"),(owner,cid,rowid)).fetchall()
        elif source:
            rows=db.execute(const(ANCHORS,"ANCHOR_SOURCE_KEY_SQL"),(owner,cid,current,source)).fetchall()
        else:
            rows=db.execute(const(ANCHORS,"ANCHOR_KEY_SQL"),(owner,cid,current)).fetchall()
        if len(rows)!=1:return []
        anchor=rows[0][0]
    base=const(SOURCE,"WINDOW_BASE")
    tail=const(SOURCE,"WINDOW_TAIL")
    rows=db.execute(base+tail,(owner,cid,count)) if anchor is None else db.execute(
        base+const(SOURCE,"BEFORE_ANCHOR")+tail,(owner,cid,anchor,count))
    return [tuple(row) for row in reversed(rows.fetchall())]


def both(owner,chat,**args):
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript(FIXTURE.read_text())
    try:
        actual=native_window(db,owner,chat,**args)
        assert legacy_window(db,owner,chat,**args)==actual
        return [r[0] for r in actual]
    finally:
        db.close()


def test_default_latest_reverse_one_alias_and_owner():
    assert both("fictional-a","canonical")==[4,5,7]
    assert both("fictional-a","old")==[4,5,7]
    assert both("fictional-a","chain")==[8,9]
    assert both("fictional-b","canonical")==[10]


def test_source_and_ambiguity_before_override_and_explicit_rowid():
    assert both("fictional-a","canonical",current_message_id="ambiguous")==[]
    assert both("fictional-a","canonical",current_message_id="ambiguous",current_message_source="other")==[1,2,4]
    assert both("fictional-a","canonical",current_message_id="missing",before_message_id="anchor")==[1,2]
    assert both("fictional-a","canonical",current_message_id="missing",before_message_id="anchor",current_message_rowid=5)==[1,2,4]
    assert both("fictional-a","canonical",current_message_id="rowid: +٣ ")==[1,2]


def test_zero_limit_before_missing_conversation():
    assert both("fictional-a","missing",message_limit=0)==[]
    assert both("fictional-a","missing",token_limit=0)==[]
    with pytest.raises(KeyError):both("fictional-a","missing")
    with pytest.raises(ValueError):both("fictional-a","canonical",message_limit=11)
