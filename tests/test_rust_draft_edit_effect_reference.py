"""Execute existing Python draft edit and actual expiry on disposable SQLite.

Synthetic clock/input/owner selection only; no live data, sends, provider,
credential access or authorization construction.
"""
import ast
from dataclasses import asdict, dataclass
import json
from pathlib import Path
import sqlite3
import sys
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
NOW = 300000.0


def existing_methods():
    tree = ast.parse((ROOT / "src/universal_userio/contracts.py").read_text())
    reply, = [node for node in tree.body if isinstance(node, ast.ClassDef)
              and node.name == "ReplyDraft"]
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"update_draft", "expire_proposed_drafts", "_expire_proposed_drafts_locked"}]
    constant, = [node for node in tree.body if isinstance(node, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == "DRAFT_RETENTION_SECONDS"
                         for t in node.targets)]
    assert len(functions) == 3
    scope = {"dataclass": dataclass, "__name__": __name__, "json": json,
             "time": SimpleNamespace(time=lambda: NOW)}
    exec(compile(ast.Module(body=[reply, constant, *functions], type_ignores=[]),
                 "<existing draft edit and expiry>", "exec"), scope)
    return scope


def reference(case):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((FIXTURES / "draft_edit_effect.sql").read_text())
        if case["target_status"] is not None:
            db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?,?)",
                       ("owner-a","fixture-draft","fixture-chat","original body",
                        case["target_status"],case["target_created_at"],"fixture receipt"))
            db.execute("INSERT INTO draft_context_snapshots VALUES ('owner-a','fixture-draft','fixture-context')")
            db.execute("INSERT INTO draft_reply_origins VALUES ('owner-a','fixture-draft','fixture-account')")
        if case["protected"] is not None:
            db.execute("INSERT INTO workspace_triage VALUES ('owner-a',2,?, 'fixture-draft',?)",
                       ('["fixture-draft"]',case["protected"]))
        if case["failure"] is not None:
            db.executescript((FIXTURES / ("draft_edit_effect_" + case["failure"] + ".sql")).read_text())
        db.commit()

        def owner(user):
            assert user == "owner-a"
            return user

        methods = existing_methods()
        store = SimpleNamespace(_user=owner, _lock=RLock(), _connection=db)
        store.expire_proposed_drafts = lambda **kwargs: methods["expire_proposed_drafts"](store, **kwargs)
        store._expire_proposed_drafts_locked = lambda **kwargs: methods["_expire_proposed_drafts_locked"](store, **kwargs)
        try:
            draft = methods["update_draft"](store, "fixture-draft", body=case["body"], user_id="owner-a")
            response = {"ok": True, "draft": asdict(draft)}
        except (KeyError, ValueError, sqlite3.IntegrityError) as error:
            response = {"ok": False, "error_type": type(error).__name__, "error": error.args[0]}
        foreign = db.execute("SELECT id,body,status,outbox_receipt FROM drafts WHERE user_id='owner-b'").fetchall()
        assert [list(row) for row in foreign] == [["fixture-draft","foreign body","proposed","foreign receipt"]]
        for table in ("draft_context_snapshots","draft_reply_origins"):
            assert db.execute(f"SELECT COUNT(*) FROM {table} WHERE user_id='owner-b'").fetchone()[0] == 1
        assert list(db.execute("SELECT draft_ids_json,selected_draft_id FROM workspace_triage WHERE user_id='owner-b'").fetchone()) == ['["fixture-draft"]','fixture-draft']
        assert not db.in_transaction
        return {
            "response": response,
            "owner_drafts": [list(r) for r in db.execute("SELECT id,body,status,outbox_receipt FROM drafts WHERE user_id='owner-a' ORDER BY id")],
            "owner_triage": [list(r) for r in db.execute("SELECT event_seq,draft_ids_json,selected_draft_id,send_state FROM workspace_triage WHERE user_id='owner-a' ORDER BY event_seq")],
            "context_ids": [r[0] for r in db.execute("SELECT draft_id FROM draft_context_snapshots WHERE user_id='owner-a' ORDER BY draft_id")],
            "origin_ids": [r[0] for r in db.execute("SELECT draft_id FROM draft_reply_origins WHERE user_id='owner-a' ORDER BY draft_id")],
            "guard_count": db.execute("SELECT COUNT(*) FROM fixture_child").fetchone()[0],
        }
    finally:
        db.close()


def test_exact_existing_draft_edit_and_expiry_effect_reference():
    for case in json.loads((FIXTURES / "draft_edit_effect_cases.json").read_text()):
        assert reference(case) == case["expected"], case["name"]


def test_empty_database_filename_does_not_prove_disposable_isolation():
    from contextlib import closing
    from uuid import uuid4

    shared = f"file:synthetic-draft-{uuid4().hex}?mode=memory&cache=shared"
    with closing(sqlite3.connect(shared, uri=True)) as first, closing(
        sqlite3.connect(shared, uri=True)
    ) as second:
        first.execute("CREATE TABLE fixture(value TEXT)")
        first.execute("INSERT INTO fixture VALUES ('synthetic')")
        first.commit()
        assert first.execute("PRAGMA database_list").fetchall() == [(0, "main", "")]
        assert second.execute("SELECT value FROM fixture").fetchall() == [("synthetic",)]
    with closing(sqlite3.connect(":memory:")) as private:
        private.execute("CREATE TABLE drafts(value TEXT)")
        private.execute("INSERT INTO drafts VALUES ('main fixture')")
        private.execute("CREATE TEMP TABLE drafts(value TEXT)")
        private.execute("INSERT INTO temp.drafts VALUES ('shadow fixture')")
        aliases = private.execute("PRAGMA database_list").fetchall()
        assert all(not filename for _, _, filename in aliases)
        assert private.execute("SELECT value FROM drafts").fetchone()[0] == "shadow fixture"
        assert private.execute("SELECT value FROM main.drafts").fetchone()[0] == "main fixture"


def test_edit_composition_and_raw_expiry_wrapper_are_test_only():
    read_store = ROOT / "rust/userio-read-store/src"
    lib = (read_store / "lib.rs").read_text()
    effect = (read_store / "draft_edit_effect.rs").read_text()
    expiry = (read_store / "draft_expiry_effect.rs").read_text()
    assert "#[cfg(test)]\nmod draft_edit_effect;" in lib
    assert "connection: Connection::open_in_memory()?" in effect
    assert "fixture: &'a mut DisposableDraftFixture" in effect
    assert 'name != "main"' in effect
    assert "#[cfg(test)]\npub(crate) fn apply_existing_owner_expiry(" in expiry


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        path = FIXTURES / "draft_edit_effect_cases.json"
        cases = json.loads(path.read_text())
        for case in cases:
            case["expected"] = reference(case)
        path.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    else:
        test_exact_existing_draft_edit_and_expiry_effect_reference()
        print("Draft edit and expiry synthetic effect reference PASS")
