"""Exact legacy public account classifier on typed, wholly fictional facts."""
import ast
import json
import re
import sqlite3
from functools import lru_cache
from pathlib import Path
from types import SimpleNamespace
from typing import Mapping

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/owner_account_classifier.json"


@lru_cache(maxsize=1)
def legacy_route():
    source = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    helpers = [node for node in source.body if isinstance(node, ast.FunctionDef)
               and node.name in {"_public_account_source", "_account_disconnect_reason"}]
    blocks = [node for node in ast.walk(source) if isinstance(node, ast.If)
              and ast.unparse(node.test) == "path == '/v1/accounts'"
              and any(isinstance(n, ast.Attribute) and n.attr == "latest_message_at"
                      for stmt in node.body for n in ast.walk(stmt))]
    assert len(helpers) == 2 and len(blocks) == 1
    route = ast.parse("def version(self, service, user_id, principal):\n    pass\n").body[0]
    route.body = blocks[0].body
    env = {"Mapping": Mapping, "re": re}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[*helpers, route], type_ignores=[])),
                 "<synthetic account handler>", "exec"), env)
    return env["version"]

def fictional_binding(case):
    # These are generated test strings, never credential or account storage.
    # Prefix classes model already-verified facts; no real reference is read.
    return {
        "telegram_qr_account": "telegram-qr:account-fixture",
        "chatgpt_session": "chatgpt-session:fixture",
        "himalaya": "himalaya:" + case.get("alias", ""),
        "connector": "connector:fixture",
        "sms_agent": "sms-agent:fixture",
        "sms_native_default": "sms-native:default",
        "sms_native_other": "sms-native:fixture",
        "environment": "env:fixture",
        "telemost": "telemost:fixture",
        "other": "fixture",
    }[case["binding"]]


def reference(case):
    prefix = fictional_binding(case)
    row = {
        "id": case["account_id"], "provider": case["provider"],
        "display_name": "synthetic", "enabled": True,
        "capabilities": [cap for cap, enabled in (("read", case["can_read"]), ("reply", case["can_reply"])) if enabled],
        "credential_ref": prefix,
    }
    route = legacy_route()
    store = SimpleNamespace(
        accounts=lambda *, user_id: [row.copy()],
        user_capabilities=lambda *, user_id: case["caps"],
        latest_message_at=lambda *args, **kwargs: None,
    )
    replies = []
    route(SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                   SimpleNamespace(_store=store), "fixture-owner",
                   SimpleNamespace(read_only=case["read_only"]))
    assert len(replies) == 1 and replies[0][0] == 200
    output = replies[0][1]["accounts"][0]
    assert "credential_ref" not in output
    return {key: output[key] for key in ("source", "can_disconnect", "disconnect_reason", "capabilities", "transport") if key in output}


def test_native_owner_account_classifier_reference():
    cases = json.loads(FIXTURE.read_text())
    for case in cases:
        assert reference(case) == case["expected"], case["id"]


if __name__ == "__main__":
    test_native_owner_account_classifier_reference()
    print("account classifier reference PASS")


def test_native_binding_observation_returns_only_scoped_public_category():
    # Execute the actual native query on the same legacy classifier cases.
    # Nothing here reads a real account or provider credential.
    source = (ROOT / "rust/userio-read-store/src/owner_account_public_facts.rs").read_text()
    sql = re.search(r'const BINDING_FACT_QUERY: &str = r#"(.*?)"#;', source, re.S).group(1)
    cases = json.loads(FIXTURE.read_text())
    with sqlite3.connect(":memory:") as db:
        db.execute("""CREATE TABLE provider_accounts(user_id TEXT COLLATE NOCASE,id TEXT COLLATE NOCASE,provider TEXT COLLATE NOCASE,display_name TEXT,
            can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT COLLATE NOCASE, PRIMARY KEY(user_id,id))""")
        for case in cases:
            row = (case["account_id"],case["provider"],"fixture",int(case["can_read"]),int(case["can_reply"]),1)
            db.execute("DELETE FROM provider_accounts")
            db.execute("INSERT INTO provider_accounts VALUES(?,?,?,?,?,?,?,?)",("owner",*row,fictional_binding(case)))
            db.execute("INSERT INTO provider_accounts VALUES(?,?,?,?,?,?,?,?)",("foreign",*row,"foreign-secret-fixture"))
            cursor = db.execute(sql,("owner",case["account_id"]))
            result = cursor.fetchall()
            alias = case.get("alias", "") if case["binding"] == "himalaya" and case["provider"] == "gmail" else ""
            assert result == [(*row,case["binding"],alias)], case["id"]
            assert "credential_ref" not in [col[0] for col in cursor.description]
            assert not db.execute(sql,("absent",case["account_id"])).fetchall()
            assert not db.execute(sql,("OWNER",case["account_id"])).fetchall()
            assert reference(case) == case["expected"]
        db.execute("UPDATE provider_accounts SET credential_ref='SMS-agent:fixture' WHERE user_id='owner'")
        assert db.execute(sql,("owner",cases[-1]["account_id"])).fetchone()[-2] == "other"
        db.execute("UPDATE provider_accounts SET credential_ref=X'0102' WHERE user_id='owner'")
        assert db.execute(sql,("owner",cases[-1]["account_id"])).fetchone()[-2] is None
