"""Actual Python pending drafts GET, owner expiry and SQL on fictional SQLite.

The route has an expiry write; this reference captures the actual committed
post-expiry state. The private Rust read candidate never performs expiry or
admits a public request. No real data, auth construction or provider calls.
"""
import ast
import json
import re
from pathlib import Path
import sqlite3
import sys
from threading import RLock
from types import SimpleNamespace
from urllib.parse import parse_qs

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
NOW = 300000.0


def existing_methods():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    names = {"pending_drafts", "expire_proposed_drafts", "_expire_proposed_drafts_locked",
             "capability_enabled", "user_preference"}
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef) and node.name in names]
    constant, = [node for node in tree.body if isinstance(node, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == "DRAFT_RETENTION_SECONDS"
                         for t in node.targets)]
    assert len(functions) == len(names)
    scope = {"json": json, "time": SimpleNamespace(time=lambda: NOW)}
    exec(compile(ast.Module(body=[constant, *functions], type_ignores=[]),
                 "<existing pending draft and expiry methods>", "exec"), scope)
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
                and node.name == "do_GET"]
    wanted = ast.parse("path == '/v1/drafts/pending'", mode="eval").body
    branch, = [node for node in handler.body if isinstance(node, ast.If)
               and ast.dump(node.test) == ast.dump(wanted)]
    wrapper = ast.parse("def admitted_get(self, service, user_id, query):\n    pass\n").body[0]
    wrapper.body = branch.body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                 "<existing admitted pending drafts GET>", "exec"), scope)
    return scope


def reference(case):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    pending_calls = []
    try:
        db.executescript((FIXTURES / "pending_draft_list_seed.sql").read_text())
        db.execute("INSERT INTO user_preferences VALUES ('owner-a','capability:read',?)",
                   ("1" if case["read"] else "0",))
        db.commit()

        def draft_state():
            return [list(row) for row in db.execute(
                "SELECT user_id,id,conversation_id,body,status,created_at,outbox_receipt FROM drafts ORDER BY user_id,id")]

        before = draft_state()

        def owner(user):
            assert user == "owner-a"
            return user

        methods = existing_methods()
        store = SimpleNamespace(_user=owner, _lock=RLock(), _connection=db, USER_CAPABILITIES={"read"})
        for name in ("expire_proposed_drafts", "_expire_proposed_drafts_locked", "capability_enabled", "user_preference"):
            setattr(store, name, lambda *args, _name=name, **kw: methods[_name](store, *args, **kw))

        def pending(**kwargs):
            pending_calls.append(kwargs["limit"])
            return methods["pending_drafts"](store, **kwargs)

        store.pending_drafts = pending
        response = []
        methods["admitted_get"](
            SimpleNamespace(_reply=lambda status, body: response.append((status, body))),
            SimpleNamespace(_store=store), "owner-a", parse_qs(case["raw_query"]),
        )
        assert len(response) == 1
        after = draft_state()
        assert [row for row in after if row[0] == "owner-b"] == [row for row in before if row[0] == "owner-b"]
        if not case["read"]:
            assert not pending_calls and after == before
        else:
            assert len(pending_calls) == 1 and after != before
        assert not db.in_transaction
        result = {"status": response[0][0], "body": response[0][1]}
        return {"python_response": result, "selected_limit": pending_calls[0] if pending_calls else None}, after
    finally:
        db.close()


def test_exact_existing_pending_draft_list_python_reference():
    fixture = json.loads((FIXTURES / "pending_draft_list_reference.json").read_text())
    for case in fixture["cases"]:
        actual, after = reference(case)
        assert actual == {k: case[k] for k in ("python_response", "selected_limit")}, case["name"]
        if case["read"]:
            assert after == fixture["post_expiry_drafts"], case["name"]


def test_private_select_matches_actual_python_post_expiry_fixture():
    # The candidate's own SQL, on the same captured fictional rows.
    fixture = json.loads((FIXTURES / "pending_draft_list_reference.json").read_text())
    source = (ROOT / "rust/userio-read-store/src/pending_draft_list.rs").read_text()
    sql, = re.findall(r'prepare\(\s*"(SELECT d\.id.*?LIMIT \?2)"', source, re.S)
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "pending_draft_list_seed.sql").read_text())
        db.execute("DELETE FROM drafts")
        db.executemany("INSERT INTO drafts VALUES (?,?,?,?,?,?,?)", fixture["post_expiry_drafts"])
        db.commit()
        db.execute("PRAGMA query_only=ON")
        before = db.total_changes
        for case in fixture["cases"]:
            if case["read"]:
                rows = [dict(row) for row in db.execute(sql, ("owner-a", case["selected_limit"]))]
                assert {"drafts": rows} == case["python_response"]["body"], case["name"]
                assert all("receipt" not in row and "outbox_receipt" not in row for row in rows)
        assert db.total_changes == before
    finally:
        db.close()


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        path = FIXTURES / "pending_draft_list_reference.json"
        fixture = json.loads(path.read_text())
        for case in fixture["cases"]:
            actual, after = reference(case)
            case.update(actual)
            if case["read"]:
                if "post_expiry_drafts" in fixture:
                    assert after == fixture["post_expiry_drafts"]
                fixture["post_expiry_drafts"] = after
        path.write_text(json.dumps(fixture, ensure_ascii=False, indent=2) + "\n")
    else:
        test_exact_existing_pending_draft_list_python_reference()
        test_private_select_matches_actual_python_post_expiry_fixture()
        print("Pending draft list synthetic reference PASS")
