import ast
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "src/universal_userio/store.py"
SOURCE = ROOT / "rust/userio-read-store/src/inbound_message_key_occupancy.rs"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/inbound_message_key_occupancy.sql"


def sql_sources():
    tree = ast.parse(LEGACY.read_text())
    fn = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "ingest")
    previous = next(n.args[0].value for n in ast.walk(fn)
                    if isinstance(n, ast.Call) and isinstance(n.func, ast.Attribute)
                    and n.func.attr == "execute" and n.args and isinstance(n.args[0], ast.Constant)
                    and isinstance(n.args[0].value, str)
                    and "SELECT body,direction,received_at,edited_at,provider_read" in n.args[0].value)
    # Execute only exact old WHERE predicate, not its sensitive columns.
    previous_metadata = "SELECT 1 FROM messages" + previous.split("FROM messages",1)[1]
    occupancy = "SELECT conversation_id FROM main.messages" + SOURCE.read_text().split('"SELECT conversation_id FROM main.messages',1)[1].split('"',1)[0]
    return previous_metadata, occupancy


def test_exact_previous_predicate_vs_same_owner_key_occupancy():
    old, occupancy = sql_sources()
    db = sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    try:
        cases = [
            ("fictional-owner-a","local","same-key","first",True,"first"),
            ("fictional-owner-a","local","same-key","unrelated",False,"first"),
            ("fictional-owner-a","other","same-key","second",True,"second"),
            ("fictional-owner-a","LOCAL","same-key","first",False,None),
            ("fictional-owner-a","local","foreign-only","third",False,None),
            ("fictional-owner-b","local","foreign-only","third",True,"third"),
        ]
        for owner,source,key,selected,previous,stored in cases:
            assert bool(db.execute(old,(owner,source,key,selected)).fetchone()) is previous
            row=db.execute(occupancy,(owner,source,key)).fetchone()
            assert (None if row is None else row[0])==stored
    finally:
        db.close()


def test_legacy_unique_message_key_collision_ignores_insert_not_success():
    old, occupancy=sql_sources()
    db=sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    try:
        db.execute("BEGIN")
        args=("fictional-owner-a","local","same-key","unrelated")
        assert db.execute(old,args).fetchone() is None
        assert db.execute("INSERT OR IGNORE INTO messages VALUES (?,?,?,?)",args).rowcount==0
        assert db.execute(occupancy,args[:3]).fetchone()==("first",)
        assert db.execute("INSERT OR IGNORE INTO messages VALUES (?,?,?,?)",
                          ("fictional-owner-b","local","same-key","third")).rowcount==1
        db.rollback()
        assert db.execute(occupancy,("fictional-owner-b","local","same-key")).fetchone() is None
    finally:
        db.close()
