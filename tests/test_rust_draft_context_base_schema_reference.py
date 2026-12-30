"""Exact ordinary draft context/reply-origin empty schema parity."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = ROOT / "rust/userio-read-store/src/draft_context_base_schema.rs"
NAMES = ("draft_context_snapshots", "draft_reply_origins")


def ddl(name, source):
    pattern = rf"CREATE TABLE IF NOT EXISTS (?:main\.)?{name}\s*\(.*?PRIMARY KEY\(user_id,draft_id\)\s*\)"
    return re.search(pattern, source, re.S).group().replace("main.", "")


def normalized(sql):
    return "".join(sql.split()).lower()


def catalogue(db):
    return {
        name: (
            tuple(normalized(row[0]) for row in db.execute("SELECT sql FROM sqlite_schema WHERE name=?", (name,))),
            db.execute("SELECT * FROM pragma_table_xinfo(?)", (name,)).fetchall(),
        )
        for name in NAMES
    }


def test_exact_legacy_fixed_definitions():
    rust = RUST.read_text()
    for name in NAMES:
        assert normalized(ddl(name, rust)) == normalized(ddl(name, LEGACY))


def test_fictional_empty_metadata_and_idempotence():
    rust = RUST.read_text()
    old, candidate = [sqlite3.connect(":memory:") for _ in range(2)]
    for name in NAMES:
        old.execute(ddl(name, LEGACY))
        candidate.execute(ddl(name, rust))
    assert catalogue(old) == catalogue(candidate)
    v = candidate.execute("PRAGMA schema_version").fetchone()
    for name in NAMES:
        candidate.execute(ddl(name, rust))
    assert candidate.execute("PRAGMA schema_version").fetchone() == v


def test_partial_schema_and_outer_savepoint_rollback():
    rust = RUST.read_text()
    db = sqlite3.connect(":memory:")
    db.execute(ddl(NAMES[0], LEGACY))
    before = catalogue(db)
    db.execute("BEGIN")
    db.execute("SAVEPOINT candidate")
    for name in NAMES:
        db.execute(ddl(name, rust))
    assert catalogue(db)[NAMES[1]][0]
    db.execute("ROLLBACK TO candidate")
    db.execute("RELEASE candidate")
    assert db.in_transaction
    assert catalogue(db) == before
    db.rollback()


def test_exact_native_metadata_queries_on_fictional_empty_tables():
    rust = RUST.read_text()
    table_sql = re.search(r'''SELECT count\(\*\), coalesce.*?pragma_table_xinfo\(\?1,'main'\)''', rust, re.S).group().replace(r'\"', '"')
    index_sql = re.search(r'r#"SELECT xi.name,xi.coll,xi."desc".*?"#', rust, re.S).group()[3:-2]
    db = sqlite3.connect(":memory:")
    for name in NAMES:
        db.execute(ddl(name, rust))
    for name, count in zip(NAMES, (4,8)):
        assert db.execute(table_sql, (name,)).fetchone() == (count,count)
        assert db.execute(index_sql, (name,)).fetchall() == [("user_id","BINARY",0),("draft_id","BINARY",0)]
    db.execute("DROP TABLE draft_reply_origins")
    db.execute(ddl(NAMES[1], rust).replace("PRIMARY KEY(user_id,draft_id)", "PRIMARY KEY(draft_id,user_id)"))
    assert db.execute(table_sql, (NAMES[1],)).fetchone() == (8,6)
    assert db.execute(index_sql, (NAMES[1],)).fetchall() == [("draft_id","BINARY",0),("user_id","BINARY",0)]
