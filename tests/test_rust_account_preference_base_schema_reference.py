"""Fixed DDL parity, exclusively fictional empty in-memory SQLite."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/account_preference_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";', RUST).group(1).replace("main.", "")


def normalized(sql):
    return " ".join(sql.split())


def test_exact_two_fixed_definitions():
    for name in ("CREATE_ACCOUNTS", "CREATE_PREFERENCES"):
        assert normalized(fixed_sql(name)) in normalized(LEGACY)


def test_composite_keys_and_exact_declarations():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_ACCOUNTS"))
    db.execute(fixed_sql("CREATE_PREFERENCES"))
    accounts = db.execute("PRAGMA table_info(provider_accounts)").fetchall()
    prefs = db.execute("PRAGMA table_info(user_preferences)").fetchall()
    assert len(accounts) == 8
    assert len(prefs) == 4
    assert accounts[-1][1:] == ("enabled","INTEGER",1,"1",0)
    assert all(r[3] == 1 for r in accounts + prefs)
    assert [r[5] for r in accounts] == [1,2,0,0,0,0,0,0]
    assert [r[5] for r in prefs] == [1,2,0,0]


def test_existing_compatible_table_unchanged_and_repeat():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_ACCOUNTS"))
    before = db.execute("PRAGMA table_info(provider_accounts)").fetchall()
    db.execute(fixed_sql("CREATE_ACCOUNTS"))
    db.execute(fixed_sql("CREATE_PREFERENCES"))
    assert db.execute("PRAGMA table_info(provider_accounts)").fetchall() == before
    v = db.execute("PRAGMA schema_version").fetchone()
    db.execute(fixed_sql("CREATE_ACCOUNTS"))
    db.execute(fixed_sql("CREATE_PREFERENCES"))
    assert db.execute("PRAGMA schema_version").fetchone() == v


def test_savepoint_rollback_retains_outer_transaction():
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE user_preferences(user_id TEXT,key TEXT)")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql("CREATE_ACCOUNTS"))
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(provider_accounts)").fetchall()
    assert db.execute("PRAGMA table_info(user_preferences)").fetchall()
