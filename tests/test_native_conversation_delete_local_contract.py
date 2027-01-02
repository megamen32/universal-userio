"""Language-neutral local delete graph contract; isolated SQLite only."""
import ast
import pathlib
import sqlite3
import threading
from types import SimpleNamespace
from typing import Any
import pytest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src"
EVENT = ("conversation_secretary_jobs", "workspace_triage", "workspace_claim_log", "workspace_claims")
CHAT = ("workspace_events", "drafts", "poll_observations_v1", "messages",
        "conversation_summaries", "workspace_exclusions", "workspace_chat_rules")
FIXTURE = ROOT / "rust/userio-read-store/fixtures/conversation_delete_local.sql"

def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript(FIXTURE.read_text())
    return db

def legacy(db, owner, args):
    root = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(x for x in root.body if isinstance(x, ast.ClassDef) and x.name == "SQLiteUserIOStore")
    functions = [x for x in cls.body if isinstance(x, ast.FunctionDef) and x.name in
                 ("delete_conversation", "resolve_conversation_id")]
    obj = type("Legacy", (), {"_user": lambda self, user: user})()
    obj._connection, obj._lock = db, threading.RLock()
    ns = {}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<actual legacy>", "exec"), ns)
    obj.resolve_conversation_id = ns["resolve_conversation_id"].__get__(obj)
    obj.delete_conversation = ns["delete_conversation"].__get__(obj)
    dispatch = ast.parse((ROOT / "src/universal_userio/mcp_dispatch.py").read_text())
    methods = next(x.body for x in dispatch.body if isinstance(x, ast.ClassDef)
                   and any(isinstance(y, ast.FunctionDef) and y.name == "_delete_conversation" for y in x.body))
    functions = [x for x in methods if isinstance(x, ast.FunctionDef)
                 and x.name in ("_delete_conversation", "_required")]
    ns = {"Any": Any, "UserPrincipal": SimpleNamespace}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<actual MCP>", "exec"), ns)
    dispatcher = SimpleNamespace(_store=obj, _required=ns["_required"].__func__)
    return ns["_delete_conversation"](dispatcher, args, SimpleNamespace(user_id=owner))

def candidate(db, owner, args):
    if args.get("confirm") is not True:
        return {"ok":False,"error":"exact_confirmation_required"}
    if not isinstance(args.get("conversation_id"),str) or not args["conversation_id"].strip():
        raise ValueError("conversation_id is required")
    query = lambda name, *bind: db.execute((SQL / ("conversation_delete_local_" + name + ".sql")).read_text(), bind)
    with db:
        db.execute("BEGIN IMMEDIATE")
        raw = args["conversation_id"].strip()
        alias = query("alias", owner, raw).fetchone()
        chat = raw if alias is None else alias[0]
        if query("protected", owner, chat).fetchone():
            raise ValueError("conversation has a delivery in progress")
        if query("exists", owner, chat).fetchone() is None:
            return {"ok":True,"deleted":False,"scope":"local_userio_only"}
        events = [r[0] for r in query("events", owner, chat)]
        for table in EVENT:
            for seq in events:
                query(table, owner, seq)
        for table in CHAT + ("conversations",):
            query(table, owner, chat)
        for seq in events:
            if query("remaining_event", owner, seq).fetchone():
                raise ValueError("retained event graph")
        if query("remaining_chat", owner, chat).fetchone():
            raise ValueError("retained chat graph")
        return {"ok":True,"deleted":True,"scope":"local_userio_only"}

def graph(db):
    return {t: [tuple(r) for r in db.execute("SELECT * FROM " + t + " ORDER BY 1,2")]
            for t in EVENT + CHAT + ("conversations", "phone_conversation_aliases")}

@pytest.mark.parametrize("operation", [
    {"conversation_id": "alias", "confirm": True},
    {"conversation_id": "missing", "confirm": True},
    {"conversation_id": "protected", "confirm": True},
    {"conversation_id": "unknown", "confirm": True},
    {"conversation_id": "orphan", "confirm": True},
    {"conversation_id": "target", "confirm": 1},
    {"conversation_id": "target", "confirm": False},
    {"conversation_id": "  ", "confirm": True},
    {"confirm": True},
])
def test_legacy_and_fixed_native_sql_have_same_graph(operation):
    a,b = fixture(),fixture()
    try:
        expected = legacy(a, "owner-a", operation)
    except ValueError:
        with pytest.raises(ValueError):
            candidate(b, "owner-a", operation)
    else:
        assert candidate(b, "owner-a", operation) == expected
    assert graph(a) == graph(b)

def test_ignore_delete_trigger_refuses_and_rolls_back_whole_graph():
    db = fixture()
    before = graph(db)
    db.execute("CREATE TRIGGER sabotage BEFORE DELETE ON messages WHEN OLD.user_id='owner-a' BEGIN SELECT RAISE(IGNORE); END")
    with pytest.raises(ValueError, match="retained"):
        candidate(db, "owner-a", {"conversation_id":"target", "confirm":True})
    assert graph(db) == before
