"""Execute existing Python draft editing on disposable fictional SQLite only.

No send path, provider, model, credentials or authorization construction.
The expiry hook records the existing sequencing and may remove a synthetic
row before the locked selection; production expiry has its own separate port.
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
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/draft_edit_transition.json"


def old_edit():
    tree = ast.parse((ROOT / "src/universal_userio/contracts.py").read_text())
    reply, = [node for node in tree.body if isinstance(node, ast.ClassDef)
              and node.name == "ReplyDraft"]
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    edit, = [node for node in cls.body if isinstance(node, ast.FunctionDef)
             and node.name == "update_draft"]
    scope = {"dataclass": dataclass, "__name__": __name__}
    exec(compile(ast.Module(body=[reply, edit], type_ignores=[]),
                 "<existing draft edit and response>", "exec"), scope)
    return scope["update_draft"]


def reference(case):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    expiry_calls = []
    try:
        db.executescript("""
            CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,
                body TEXT,status TEXT,outbox_receipt TEXT,PRIMARY KEY(user_id,id));
            INSERT INTO drafts VALUES ('foreign-owner','fixture-draft','foreign-chat',
                'foreign body','proposed','foreign receipt');
        """)
        if case["row_status"] is not None:
            db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?)",
                       ("fixture-owner","fixture-draft","fixture-chat",case["existing_body"],
                        case["row_status"],case["existing_receipt"]))
        if case["cas_failure"]:
            db.execute("""CREATE TRIGGER ignore_fixture_update BEFORE UPDATE OF body ON drafts
                          WHEN NEW.user_id='fixture-owner' BEGIN SELECT RAISE(IGNORE); END""")
        db.commit()

        def owner(user):
            assert user == "fixture-owner"
            return user

        def expire(*, user_id):
            expiry_calls.append(owner(user_id))
            if case["expired"]:
                db.execute("DELETE FROM drafts WHERE user_id=? AND status='proposed'", (user_id,))
                db.commit()

        store = SimpleNamespace(_user=owner, _lock=RLock(), _connection=db,
                                expire_proposed_drafts=expire)
        try:
            draft = old_edit()(store, "fixture-draft", body=case["body"], user_id="fixture-owner")
            response = {"ok": True, "draft": asdict(draft)}
        except (KeyError, ValueError) as error:
            response = {"ok": False, "error_type": type(error).__name__, "error": error.args[0]}
        row = db.execute("SELECT body,status,outbox_receipt FROM drafts WHERE user_id='fixture-owner'").fetchone()
        foreign = db.execute("SELECT body,status,outbox_receipt FROM drafts WHERE user_id='foreign-owner'").fetchone()
        assert tuple(foreign) == ("foreign body", "proposed", "foreign receipt")
        return {"response": response, "expiry_called": bool(expiry_calls),
                "post_owner": dict(row) if row is not None else None}
    finally:
        db.close()


def test_exact_existing_draft_edit_transition_reference():
    for case in json.loads(FIXTURE.read_text()):
        assert reference(case) == case["expected"], case["name"]


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        cases = json.loads(FIXTURE.read_text())
        for case in cases:
            case["expected"] = reference(case)
        FIXTURE.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    else:
        test_exact_existing_draft_edit_transition_reference()
        print("Draft edit transition reference PASS")
