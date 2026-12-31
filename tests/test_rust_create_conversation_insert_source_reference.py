import ast
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "src/universal_userio/store.py"
SOURCE = ROOT / "rust/userio-read-store/src/create_conversation_insert_source.rs"


def statements():
    fn = next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
              if isinstance(n, ast.FunctionDef) and n.name == "create_conversation")
    insert = next(n.args[0].value for n in ast.walk(fn)
                  if isinstance(n, ast.Call) and isinstance(n.func, ast.Attribute)
                  and n.func.attr == "execute" and n.args and isinstance(n.args[0], ast.Constant)
                  and isinstance(n.args[0].value, str)
                  and "INSERT OR IGNORE INTO conversations" in n.args[0].value)
    rust = SOURCE.read_text().split('const INSERT_CONVERSATION: &str = "', 1)[1].split('";', 1)[0]
    return insert, rust


def test_fixed_statement_matches_legacy():
    legacy, native = statements()
    assert " ".join(legacy.split()) == " ".join(native.split())


def exercise(statement):
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,identity_id TEXT,response_mode TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key))")
    try:
        db.execute("BEGIN")
        counts = []
        for owner, cid, key in [
            ("fictional-owner", "fictional-id", "local:Fictional-Marker"),
            ("fictional-owner", "other-fictional-id", "local:Fictional-Marker"),
            ("fictional-owner", "fictional-id", "other-fictional-key"),
            ("foreign-fictional-owner", "fictional-id", "local:Fictional-Marker"),
        ]:
            counts.append(db.execute(statement, (owner, cid, key, "local", "local", "Fictional-Marker", 17.5)).rowcount)
        row = db.execute("SELECT id,route_id,identity_id,response_mode,updated_at FROM conversations WHERE user_id=? AND conversation_key=?",
                         ("fictional-owner", "local:Fictional-Marker")).fetchone()
        db.rollback()
        return counts, row, db.execute("SELECT COUNT(*) FROM conversations").fetchone()[0]
    finally:
        db.close()


def test_duplicate_owner_key_and_id_collision_do_not_claim_success_and_rollback():
    legacy, native = statements()
    expected = ([1, 0, 0, 1], ("fictional-id", "local", None, "approve", 17.5), 0)
    assert exercise(legacy) == expected
    assert exercise(native) == expected
