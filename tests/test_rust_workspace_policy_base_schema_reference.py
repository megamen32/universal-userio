from pathlib import Path
import re
import sqlite3

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store/src/workspace_policy_base_schema.rs"
LEGACY = ROOT / "src/universal_userio/store.py"
NAMES = ("workspace_exclusions", "workspace_policy_defaults", "workspace_chat_rules",
         "workspace_exclusions_user_source_idx")


def ddls(path, qualifier):
    text = path.read_text()
    return [re.search(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS " + qualifier + name + r"\b.*?;",
                      text, re.S).group() for name in NAMES]


def test_exact_fixed_empty_legacy_ddl():
    native = ddls(NATIVE, r"main\.")
    assert [s.replace("main.", "") for s in native] == ddls(LEGACY, "")


def snapshot(db):
    return db.execute("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY name").fetchall()


def test_exact_empty_schema_idempotence_and_rollback():
    with sqlite3.connect(":memory:") as native, sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        for ddl in ddls(NATIVE, r"main\."):
            native.execute(ddl)
        first = snapshot(native)
        for ddl in ddls(NATIVE, r"main\."):
            native.execute(ddl)
        for ddl in ddls(LEGACY, ""):
            legacy.execute(ddl)
        assert snapshot(native) == first == snapshot(legacy)
        for table in NAMES[:3]:
            assert native.execute("SELECT count(*) FROM " + table).fetchone() == (0,)
        native.rollback()
        assert snapshot(native) == []



def test_native_empty_metadata_queries_match_legacy():
    source = NATIVE.read_text()
    keys = re.search(r'r#"(SELECT name,desc,coll,cid.*?)"#', source, re.S).group(1)
    columns = re.search(r'r#"(SELECT name,type,"notnull".*?)"#', source, re.S).group(1)
    with sqlite3.connect(":memory:") as db:
        for ddl in ddls(NATIVE, r"main\."):
            db.execute(ddl)
        assert [row[:3] for row in db.execute(keys, (NAMES[3],))] == [
            ("user_id", 0, "BINARY"), ("source", 0, "BINARY"), ("conversation_id", 0, "BINARY")]
        for table, last_key in zip(NAMES[:3], ("conversation_id", "conversation_kind", "conversation_id")):
            pk = [row for row in db.execute(columns, (table,)) if row[4] > 0]
            assert [(r[0],r[1],r[2],r[4]) for r in pk] == [
                ("user_id", "TEXT", 1, 1), (last_key, "TEXT", 1, 2)]
            assert all(row[5] == 0 for row in db.execute(columns, (table,)))
        defaults = {row[0]:row[3] for row in db.execute(columns, (NAMES[1],))}
        assert defaults["enabled"] is None
        for table in (NAMES[0], NAMES[2]):
            defaults = {row[0]:row[3] for row in db.execute(columns, (table,))}
            assert defaults["reason"] == "''"
        assert not re.search(r"\b(?:INSERT INTO|UPDATE\s+workspace_|DELETE FROM|REPLACE INTO)\b",source)


def test_partial_preexisting_schema_stays_unchanged_on_rollback():
    with sqlite3.connect(":memory:") as db:
        native = ddls(NATIVE, r"main\.")
        db.execute(native[0])
        before=snapshot(db)
        db.execute("BEGIN")
        for ddl in native:
            db.execute(ddl)
        db.rollback()
        assert snapshot(db) == before
