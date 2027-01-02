"""Fixed empty AI/search settings schema metadata; no values or credentials."""
import re
import sqlite3
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/ai_search_settings_base_schema.rs").read_text()


def fixed_sql(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return "".join(sql.split()).lower()


def test_exact_adjacent_legacy_definitions():
    legacy=normalized(LEGACY)
    assert legacy.index(normalized(fixed_sql("CREATE_AI")))<legacy.index(normalized(fixed_sql("CREATE_SEARCH")))


def test_fresh_metadata_defaults_primary_keys():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_AI"))
    db.execute(fixed_sql("CREATE_SEARCH"))
    ai=db.execute("PRAGMA table_xinfo(user_ai_settings)").fetchall()
    search=db.execute("PRAGMA table_xinfo(user_search_settings)").fetchall()
    assert ai[0][1:] == search[0][1:] == ("user_id","TEXT",0,None,1,0)
    assert len(ai)==5 and len(search)==12
    defaults={r[1]:r[4] for r in search}
    assert defaults["enabled"]=="0"
    assert defaults["dimensions"]=="2048"
    assert defaults["limits_json"]=="''"


@pytest.mark.parametrize("upgraded",[False,True])
def test_known_legacy_old_or_additive_shape_preserved(upgraded):
    db=sqlite3.connect(":memory:")
    fresh=fixed_sql("CREATE_SEARCH")
    db.execute(fixed_sql("CREATE_AI"))
    old=fresh.replace("    limits_json TEXT NOT NULL DEFAULT '',\n","")
    db.execute(old)
    if upgraded:
        db.execute("ALTER TABLE user_search_settings ADD COLUMN limits_json TEXT NOT NULL DEFAULT ''")
    before=db.execute("PRAGMA table_xinfo(user_search_settings)").fetchall()
    canonical=normalized(old.replace("IF NOT EXISTS ",""))
    expected=canonical[:-1]+",limits_jsontextnotnulldefault'')" if upgraded else canonical
    assert normalized(db.execute("SELECT sql FROM sqlite_schema WHERE name='user_search_settings'").fetchone()[0])==expected
    v=db.execute("PRAGMA schema_version").fetchone()
    db.execute(fixed_sql("CREATE_AI"))
    db.execute(fresh)
    assert db.execute("PRAGMA table_xinfo(user_search_settings)").fetchall()==before
    assert db.execute("PRAGMA schema_version").fetchone()==v


def test_nested_savepoint_rollback_no_outer_commit():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE user_search_settings(user_id TEXT)")
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(fixed_sql("CREATE_AI"))
    db.execute(fixed_sql("CREATE_SEARCH"))
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("PRAGMA table_info(user_ai_settings)").fetchall()


def test_separate_exact_legacy_limits_additive_metadata_and_rollback():
    sql=fixed_sql("ADD_LIMITS_JSON")
    assert normalized(sql) in normalized(LEGACY)
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql("CREATE_SEARCH").replace("    limits_json TEXT NOT NULL DEFAULT '',\n",""))
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    db.execute(sql)
    fields=db.execute("PRAGMA table_xinfo(user_search_settings)").fetchall()
    assert fields[-1][1:]==("limits_json","TEXT",1,"''",0,0)
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v+1
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not any(r[1]=="limits_json" for r in db.execute("PRAGMA table_xinfo(user_search_settings)"))
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v
