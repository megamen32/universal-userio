"""Fixed empty webhook settings schema metadata; no URLs or secret values."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/webhook_settings_base_schema.rs").read_text()


def fixed_sql():
    return re.search(r'const CREATE_WEBHOOK_SETTINGS:\s*&str =\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return " ".join(sql.split())


def test_exact_legacy_definition_between_preferences_and_summaries():
    legacy=normalized(LEGACY)
    pos=legacy.index(normalized(fixed_sql()))
    assert legacy.index("CREATE TABLE IF NOT EXISTS user_preferences") < pos
    assert pos < legacy.index("CREATE TABLE IF NOT EXISTS conversation_summaries")


def test_exact_primary_key_defaults_and_repeat():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql())
    fields=db.execute("PRAGMA table_xinfo(user_webhook_settings)").fetchall()
    assert len(fields)==12
    assert fields[0][1:] == ("user_id","TEXT",0,None,1,0)
    assert [r[4] for r in fields]==[None,"0",None,None,"0","0","0","0",None,None,"''",None]
    assert [r[3] for r in fields]==[0,1,1,1,1,1,1,1,0,0,1,1]
    v=db.execute("PRAGMA schema_version").fetchone()
    db.execute(fixed_sql())
    assert db.execute("PRAGMA schema_version").fetchone()==v


def test_nested_savepoint_rollback_caller_transaction():
    db=sqlite3.connect(":memory:")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql())
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(user_webhook_settings)").fetchall()
