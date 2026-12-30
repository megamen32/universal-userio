"""Execute existing Python draft rejection on disposable fictional SQLite.

No sends, provider, model, credentials or authorization construction.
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
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/draft_rejection_transition.json"


def old_reject():
    tree = ast.parse((ROOT / "src/universal_userio/contracts.py").read_text())
    reply, = [node for node in tree.body if isinstance(node, ast.ClassDef)
              and node.name == "ReplyDraft"]
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    reject, = [node for node in cls.body if isinstance(node, ast.FunctionDef)
               and node.name == "reject"]
    scope = {"dataclass": dataclass, "__name__": __name__}
    exec(compile(ast.Module(body=[reply, reject], type_ignores=[]),
                 "<existing draft rejection and response>", "exec"), scope)
    return scope["reject"]


def reference(case):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    updates = []
    try:
        db.executescript("""
            CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,
                body TEXT,status TEXT,outbox_receipt TEXT,PRIMARY KEY(user_id,id));
            INSERT INTO drafts VALUES ('foreign-owner','fixture-draft','foreign-chat',
                'foreign body','proposed','foreign receipt');
            CREATE TABLE state_changes(user_id TEXT,old_status TEXT,new_status TEXT);
            CREATE TRIGGER record_fixture_update AFTER UPDATE OF status ON drafts
                BEGIN INSERT INTO state_changes VALUES (OLD.user_id,OLD.status,NEW.status); END;
        """)
        if case["row_status"] is not None:
            db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?)",
                       ("fixture-owner","fixture-draft","fixture-chat",case["body"],
                        case["row_status"],case["receipt"]))
        if case["cas_failure"]:
            db.execute("""CREATE TRIGGER ignore_fixture_update BEFORE UPDATE OF status ON drafts
                          WHEN NEW.user_id='fixture-owner' BEGIN SELECT RAISE(IGNORE); END""")
        db.commit()

        def owner(user):
            assert user == "fixture-owner"
            return user

        store = SimpleNamespace(_user=owner, _lock=RLock(), _connection=db)
        responses = []
        reject = old_reject()
        for _ in range(case["repeat"]):
            before = db.total_changes
            try:
                draft = reject(store, "fixture-draft", user_id="fixture-owner")
                responses.append({"ok": True, "draft": asdict(draft)})
            except (KeyError, ValueError) as error:
                responses.append({"ok": False, "error_type": type(error).__name__, "error": error.args[0]})
            changes = db.execute("SELECT COUNT(*) FROM state_changes").fetchone()[0]
            updates.append(changes)
            assert db.total_changes >= before
        row = db.execute("SELECT body,status,outbox_receipt FROM drafts WHERE user_id='fixture-owner'").fetchone()
        foreign = db.execute("SELECT body,status,outbox_receipt FROM drafts WHERE user_id='foreign-owner'").fetchone()
        assert tuple(foreign) == ("foreign body", "proposed", "foreign receipt")
        assert all(r[0]=="fixture-owner" and r[1]=="proposed" and r[2]=="rejected"
                   for r in db.execute("SELECT * FROM state_changes"))
        return {"responses": responses, "cumulative_status_updates": updates,
                "post_owner": dict(row) if row is not None else None}
    finally:
        db.close()


def test_exact_existing_draft_rejection_transition_reference():
    for case in json.loads(FIXTURE.read_text()):
        assert reference(case) == case["expected"], case["name"]


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        cases = json.loads(FIXTURE.read_text())
        for case in cases:
            case["expected"] = reference(case)
        FIXTURE.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    else:
        test_exact_existing_draft_rejection_transition_reference()
        print("Draft rejection transition reference PASS")
