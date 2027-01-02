from pathlib import Path
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/identity_rule_route_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"
NAMES=("identities","reply_rules","legacy_default_account_enrollments","channel_routes")


def ddls(path,prefix):
    source=path.read_text()
    return [re.search(r"CREATE TABLE IF NOT EXISTS "+prefix+name+r"\b.*?;",source,re.S).group()
            for name in NAMES]


def snapshot(db):
    return db.execute("SELECT name,type,tbl_name,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_fixed_exact_legacy_empty_definitions_and_groups():
    assert [s.replace("main.","",1) for s in ddls(MODULE,r"main\.")]==ddls(STORE,"")
    source=MODULE.read_text()
    assert "stage_identity_reply_rules_bases(" in source
    assert "stage_enrollment_channel_routes_bases(" in source
    legacy=STORE.read_text()
    assert legacy.index("CREATE TABLE IF NOT EXISTS reply_rules") < legacy.index("CREATE TABLE IF NOT EXISTS provider_accounts")
    assert legacy.index("CREATE TABLE IF NOT EXISTS provider_accounts") < legacy.index("CREATE TABLE IF NOT EXISTS legacy_default_account_enrollments")
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO|ALTER TABLE)\b",source)


def test_empty_metadata_exact_order_idempotence_and_rollback():
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        for ddl in ddls(MODULE,r"main\."):
            native.execute(ddl)
        first=snapshot(native)
        for ddl in ddls(MODULE,r"main\."):
            native.execute(ddl)
        for ddl in ddls(STORE,""):
            legacy.execute(ddl)
        assert snapshot(native)==first==snapshot(legacy)
        for name,expected in zip(NAMES,[("user_id","source","external_id"),("user_id","identity_id","source"),
                                        ("user_id","provider"),("user_id","source","route_id")]):
            rows=native.execute("SELECT name,pk FROM pragma_table_xinfo(?) WHERE pk>0 ORDER BY pk",(name,)).fetchall()
            assert tuple(row[0] for row in rows)==expected
        sql=native.execute("SELECT sql FROM sqlite_schema WHERE name='legacy_default_account_enrollments'").fetchone()[0]
        assert "CHECK(provider IN ('sms','chatgpt'))" in sql
        native.rollback()
        assert snapshot(native)==[]
