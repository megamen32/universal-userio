"""Existing legacy rejection and actual Rust SQL on fictional SQLite only."""
import json
from pathlib import Path
import sqlite3

from test_rust_draft_rejection_transition_reference import reference

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store"


def translated(case):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/draft_rejection_store.sql").read_text())
        if case["row_status"] is not None:
            db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?)",
                       ("fixture-owner","fixture-draft","fixture-chat",case["body"],
                        case["row_status"],case["receipt"]))
        if case["cas_failure"]:
            db.execute("""CREATE TRIGGER ignore_fixture_update BEFORE UPDATE OF status ON drafts
                          WHEN NEW.user_id='fixture-owner' BEGIN SELECT RAISE(IGNORE); END""")
        db.commit()
        select = (NATIVE / "src/draft_rejection_select.sql").read_text()
        update = (NATIVE / "src/draft_rejection_update.sql").read_text()
        responses, changes = [], []
        for _ in range(case["repeat"]):
            db.execute("BEGIN")
            row = db.execute(select, ("fixture-owner","fixture-draft")).fetchone()
            if row is None:
                db.rollback()
                responses.append({"ok":False,"error_type":"KeyError","error":"draft not found"})
            elif row["status"] == "proposed" and db.execute(
                    update,("fixture-owner","fixture-draft")).rowcount != 1:
                db.rollback()
                responses.append({"ok":False,"error_type":"ValueError",
                                  "error":"draft changed during rejection"})
            else:
                db.commit()
                draft = dict(row)
                if draft["status"] == "proposed":
                    draft["status"] = "rejected"
                draft.update(receipt="",replayed=False)
                responses.append({"ok":True,"draft":draft})
            changes.append(db.execute("SELECT COUNT(*) FROM state_changes").fetchone()[0])
        row = db.execute("SELECT body,status,outbox_receipt FROM drafts WHERE user_id='fixture-owner'").fetchone()
        foreign = db.execute("SELECT body,status,outbox_receipt FROM drafts WHERE user_id='foreign-owner'").fetchone()
        assert tuple(foreign) == ("foreign body","proposed","foreign receipt")
        return {"responses":responses,"cumulative_status_updates":changes,
                "post_owner":dict(row) if row is not None else None}
    finally:
        db.close()


def test_native_store_rejection_sql_parity():
    cases=json.loads((ROOT / "rust/userio-core/tests/fixtures/draft_rejection_transition.json").read_text())
    for case in cases:
        assert translated(case) == reference(case) == case["expected"], case["name"]
