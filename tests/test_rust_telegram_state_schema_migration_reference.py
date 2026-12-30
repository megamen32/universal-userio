"""Fixed DDL parity, exercised exclusively on fictional in-memory SQLite."""
import re
import sqlite3
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/telegram_state_schema_migration.rs").read_text()


def fixed_sql(name):
    sql = re.search(rf'const {name}: &str =\s*"([^"]+)";', RUST).group(1)
    return sql.replace("main.", "")


def normalized(sql):
    return " ".join(sql.split())


def test_fixed_ddl_matches_legacy():
    for name in ("CREATE_READ", "CREATE_HISTORY", "ADD_UNREAD_COUNT", "ADD_UNREAD_OBSERVED"):
        assert normalized(fixed_sql(name)) in normalized(LEGACY)


@pytest.mark.parametrize("partial", [False, True])
def test_old_partial_metadata_preserves_rows_and_null_defaults(partial):
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_READ").replace("unread_count INTEGER, unread_observed_at REAL,", ""))
    db.execute("INSERT INTO telegram_read_state VALUES ('fixture-a','local-a','peer-a',5,4)")
    if partial:
        db.execute(fixed_sql("ADD_UNREAD_COUNT"))
        db.execute("UPDATE telegram_read_state SET unread_count=3")
    db.commit()
    db.execute("BEGIN")
    if not partial:
        db.execute(fixed_sql("ADD_UNREAD_COUNT"))
    db.execute(fixed_sql("ADD_UNREAD_OBSERVED"))
    db.execute(fixed_sql("CREATE_HISTORY"))
    db.commit()
    assert db.execute("SELECT * FROM telegram_read_state").fetchall() == [
        ("fixture-a", "local-a", "peer-a", 5, 4, 3 if partial else None, None)
    ]
    assert db.execute("SELECT count(*) FROM telegram_history_state").fetchone() == (0,)
    assert [r[5] for r in db.execute("PRAGMA table_info(telegram_read_state)")] == [1,2,3,0,0,0,0]
    v = db.execute("PRAGMA schema_version").fetchone()
    db.execute(fixed_sql("CREATE_READ"))
    db.execute(fixed_sql("CREATE_HISTORY"))
    assert db.execute("PRAGMA schema_version").fetchone() == v


def test_sqlite_rollback_late_failure_preserves_old_table():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_READ").replace("unread_count INTEGER, unread_observed_at REAL,", ""))
    db.execute("INSERT INTO telegram_read_state VALUES ('fixture-a','local-a','peer-a',5,4)")
    db.commit()
    db.execute("BEGIN")
    db.execute(fixed_sql("ADD_UNREAD_COUNT"))
    db.execute(fixed_sql("ADD_UNREAD_OBSERVED"))
    with pytest.raises(sqlite3.OperationalError):
        db.execute("CREATE TABLE telegram_read_state(bad TEXT)")
    db.rollback()
    assert db.execute("SELECT * FROM telegram_read_state").fetchall() == [("fixture-a","local-a","peer-a",5,4)]
