"""Exact legacy list selection versus new fixed SQL on toy owner metadata."""
import ast
import sqlite3
import threading
from pathlib import Path

import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store"
SQL=RUST/"src/workspace_policy_chat_list.sql"
FIELDS=("conversation_id","source","account_ref","peer_id","chat_name","conversation_kind","action","reason")

def legacy_methods():
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    names={"workspace_chat_rules","workspace_policy","account_ai_disabled","user_preference","resolve_conversation_id"}
    funcs=[x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name in names]
    assert len(funcs)==len(names)
    namespace={}
    exec(compile(ast.Module(body=funcs,type_ignores=[]),"<legacy list>","exec"),namespace)
    return {name:namespace[name] for name in names}

class Fixture:
    def __init__(self):
        self._connection=sqlite3.connect(":memory:")
        self._connection.row_factory=sqlite3.Row
        self._lock=threading.RLock()
        for name in ("workspace_chat_policy.sql","workspace_policy_chat_list.sql"):
            self._connection.executescript((RUST/"tests/fixtures"/name).read_text())
    def _user(self,user): return user or "fixture-owner"

for name,method in legacy_methods().items(): setattr(Fixture,name,method)

@pytest.mark.parametrize("filters",[
    {}, {"source":"telegram"}, {"account_ref":"toy-b"}, {"peer_id":"toy-peer-3"},
    {"conversation_kind":"direct"}, {"conversation_kind":"telegram_bot"}, {"action":"ignore"},
    {"action":"allow"}, {"action":"inherit"}, {"query":"Toy alpha"}, {"query":"toy_peer_%"},
    {"query":"x"*129}, {"limit":1,"offset":1}, {"source":"sms","action":"ignore","limit":2}
])
def test_exact_legacy_selection(filters):
    f=Fixture()
    rows=f.workspace_chat_rules(user_id="fixture-owner",**filters)
    arg=lambda k,d="":filters.get(k,d)
    query=arg("query")
    native=f._connection.execute(SQL.read_text(),("fixture-owner",arg("source"),arg("account_ref"),
        arg("peer_id"),arg("conversation_kind"),f"%{query[:128]}%" if query else None,
        arg("action"),arg("limit",100),arg("offset",0))).fetchall()
    assert [dict(row) for row in native]==[{k:row[k] for k in FIELDS} for row in rows]
    assert all(row["conversation_id"]!="old-alias" for row in rows)

def test_legacy_defaults_and_refusals():
    f=Fixture()
    rows=f.workspace_chat_rules(user_id="fixture-owner")
    assert [row["conversation_id"] for row in rows]==["c2","c3","c1","c4"]
    assert [(row["action"],row["allowed"],row["reason"]) for row in rows]==[
        ("allow",True,"toy allow"),("ignore",False,""),("inherit",False,""),("inherit",False,"")]
    assert f.workspace_policy(user_id="fixture-owner")["revision"]==7
    for args in ({"limit":0},{"limit":201},{"offset":-1},{"offset":100001},{"action":"x"},{"conversation_kind":"x"}):
        with pytest.raises(ValueError): f.workspace_chat_rules(user_id="fixture-owner",**args)

def test_retained_reader_boundary_and_single_revision():
    src=(RUST/"src/workspace_policy_chat_list.rs").read_text()
    assert "require_verified_read" in src and "unchecked_transaction()" in src
    assert "read_snapshot_with_revision" in src and 'remove("policy_revision")' in src
    assert src.count('preference(')==1
    assert all(part not in src for part in ("execute(", "execute_batch(", "from_admission(", "OpenFlags::"))

def test_native_primary_transport_dispatches_exact_workspace_policy_chat_list():
    surface=(ROOT/"src/universal_userio/mcp_surface.py").read_text()
    assert '"userio.workspace.policy.chats.list": "read"' in surface
    source=(RUST/"src/primary_mcp_admission.rs").read_text()
    assert 'Some("userio.workspace.policy.chats.list")' in source
    assert 'Self::WorkspacePolicyChatsList => "userio.workspace.policy.chats.list"' in source
    assert "workspace_policy_chats_list_in_snapshot(" in (RUST/"src/primary_mcp_read_body.rs").read_text()
    post=source.split("match (tool, arguments.as_object())",1)[1].split("if !inbound",1)[0]
    assert "PrimaryReadTool::WorkspacePolicyChatsList" in post
