"""Execute the exact Rust fixed SQL against fictional SQLite rows only."""
import ast
import hashlib
import pathlib
import re
import sqlite3

ROOT = pathlib.Path(__file__).resolve().parents[1]
CRATE = ROOT / "rust/userio-read-store"
SOURCE = CRATE / "src/semantic_live_row_observation.rs"

def fixed_sql(name):
    source = SOURCE.read_text()
    return re.search(r'const ' + name + r': &str = r#"(.*?)"#;', source, re.S).group(1)

def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript((CRATE / "tests/fixtures/semantic_live_row_observation.sql").read_text())
    return db

def legacy_hash(body):
    tree = ast.parse((ROOT / "src/universal_userio/semantic_index.py").read_text())
    node = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "body_hash")
    scope = {"hashlib": hashlib}
    exec(compile(ast.Module(body=[node], type_ignores=[]), "legacy", "exec"), scope)
    return scope["body_hash"](body)

def test_ordinary_current_owner_row_hash_and_account():
    db = fixture()
    row = db.execute(fixed_sql("LIVE_SQL"), (10, "fictional-owner", None)).fetchone()
    assert row[:10] == (10, 10, "fictional-owner", "fictional-owner", "fictional-owner", "chat", "chat", "m10", "account-a", 0)
    assert legacy_hash(row[10]) == hashlib.sha256(b"Alpha beta gamma").hexdigest()
    assert row[11:] == ("chat", "message", "telegram", "telegram", 0)
    assert db.execute(fixed_sql("ACCOUNT_SQL"), ("fictional-owner", row[8])).fetchall() == [
        ("fictional-owner", "account-a", 1, 1)
    ]
    db.close()

def test_foreign_deleted_wrong_account_missing_and_ambiguity():
    db = fixture()
    sql = fixed_sql("LIVE_SQL")
    assert db.execute(sql, (11, "fictional-owner", "account-a")).fetchall() == []
    assert db.execute(sql, (12, "fictional-owner", "account-a")).fetchall() == []
    assert db.execute(sql, (10, "fictional-owner", "account-other")).fetchall() == []
    assert db.execute(sql, (19, "fictional-owner", None)).fetchall() == []
    assert len(db.execute(sql, (20, "fictional-owner", None)).fetchall()) == 2
    assert db.execute(sql, (13, "fictional-owner", None)).fetchone()[15] == 1
    assert db.execute(sql, (14, "fictional-owner", None)).fetchone()[13:15] == ("telegram", "matrix")
    assert db.execute(sql, (17, "fictional-owner", None)).fetchone()[12] == "contact"
    assert db.execute(sql, (18, "fictional-owner", None)).fetchone()[11] == "other"
    assert db.execute(fixed_sql("ACCOUNT_SQL"), ("fictional-owner", "account-d")).fetchall() == [
        ("fictional-owner", "account-d", 1, 0)
    ]
    db.close()
