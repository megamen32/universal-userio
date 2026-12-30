"""Exact existing owner conversation list analysis_policy on synthetic state.

The verified owner/read decision is an input. No authentication, listener,
credentials, provider or AI action is performed by this reference.
"""
import ast
import json
import sqlite3
import threading
from functools import lru_cache
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/workspace_chat_policy.json"


@lru_cache(maxsize=1)
def legacy_fixture_type():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    names = {
        "workspace_chat_rules", "evaluate_workspace_chat", "workspace_policy",
        "account_ai_disabled", "user_preference", "capability_enabled",
        "resolve_conversation_id", "_workspace_conversation_id",
    }
    methods = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert len(methods) == len(names)
    fixture = ast.parse(
        "class Fixture:\n"
        "    USER_CAPABILITIES = {'read'}\n"
        "    def _user(self, owner):\n"
        "        assert owner == 'fixture-owner'\n"
        "        return owner\n"
    ).body[0]
    fixture.body.extend(methods)
    env = {}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[fixture], type_ignores=[])),
                 "<existing workspace policy methods>", "exec"), env)
    return env["Fixture"]


def reference(case):
    store = legacy_fixture_type()()
    store._lock = threading.RLock()
    store._connection = sqlite3.connect(":memory:")
    db = store._connection
    db.row_factory = sqlite3.Row
    try:
        db.executescript("""
            CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,
              peer_id TEXT,sender TEXT,conversation_kind TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
            CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,
              PRIMARY KEY(user_id,conversation_id));
            CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,reason TEXT,
              PRIMARY KEY(user_id,conversation_id));
            CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,
              PRIMARY KEY(user_id,conversation_kind));
            CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,
              PRIMARY KEY(user_id,key));
            CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,
              PRIMARY KEY(user_id,old_id));
        """)
        owner = "fixture-owner"
        db.executemany("INSERT INTO conversations VALUES (?,?,?,?,?,?,?,?)", [
            (owner, "fixture-chat", "telegram", case["account_ref"], "fixture-peer",
             "Fixture chat", case["kind"], 12),
            ("foreign-owner", "fixture-chat", "telegram", case["account_ref"], "foreign-peer",
             "Foreign chat", case["kind"], 999),
        ])
        db.execute("INSERT INTO workspace_chat_rules VALUES (?,?,?,?)",
                   ("foreign-owner", "fixture-chat", "ignore", "foreign rule"))
        db.execute("INSERT INTO workspace_policy_defaults VALUES (?,?,?)",
                   ("foreign-owner", case["kind"], 1))
        db.execute("INSERT INTO user_preferences VALUES (?,?,?,?)",
                   ("foreign-owner", "workspace_policy_revision", "999", 0))
        if case["rule"] is not None:
            db.execute("INSERT INTO workspace_chat_rules VALUES (?,?,?,?)",
                       (owner, "fixture-chat", case["rule"]["action"], case["rule"]["reason"]))
        if case["excluded"] is not None:
            db.execute("INSERT INTO workspace_exclusions VALUES (?,?,?)",
                       (owner, "fixture-chat", case["excluded"]["reason"]))
        if case["override"] is not None:
            db.execute("INSERT INTO workspace_policy_defaults VALUES (?,?,?)",
                       (owner, case["kind"], int(case["override"])))
        db.execute("INSERT INTO user_preferences VALUES (?,?,?,?)",
                   (owner, "workspace_policy_revision", str(case["revision"]), 0))
        for key, value in (("capability:read", case["read_pref"]),
                           ("ai_disabled_account:" + case["account_ref"], case["account_pref"])):
            if value is not None:
                db.execute("INSERT INTO user_preferences VALUES (?,?,?,?)", (owner, key, value, 0))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        # Same existing first gate in /v1/conversations (no fake authentication).
        if not store.capability_enabled("read", user_id=owner):
            return {"status": 403, "body": {"error": "read_capability_disabled"}}
        return {"status": 200, "body": store.evaluate_workspace_chat(
            conversation_id="fixture-chat", user_id=owner)}
    finally:
        db.close()


def test_native_workspace_chat_policy_reference():
    cases = json.loads(FIXTURE.read_text())
    for case in cases:
        assert reference(case) == case["expected"], case["id"]


if __name__ == "__main__":
    test_native_workspace_chat_policy_reference()
    print("workspace policy reference PASS")
