"""Fixed empty contact-address alias schema; no alias/address values."""
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/contact_address_alias_base_schema.rs").read_text()


def fixed_sql():
    return re.search(r'const CREATE_ALIAS:\s*&str =\s*"([^"]+)";',RUST).group(1).replace("main.","")


def normalized(sql):
    return " ".join(sql.split())


def test_exact_legacy_definition_between_phone_aliases_and_messages():
    legacy=normalized(LEGACY)
    pos=legacy.index(normalized(fixed_sql()))
    assert legacy.index("CREATE TABLE IF NOT EXISTS phone_conversation_aliases") < pos
    assert pos < legacy.index("CREATE TABLE IF NOT EXISTS messages")


def test_exact_composite_key_metadata_and_repeat():
    db=sqlite3.connect(":memory:")
    db.execute(fixed_sql())
    fields=db.execute("PRAGMA table_xinfo(contact_address_aliases)").fetchall()
    assert [r[1:] for r in fields]==[
        ("user_id","TEXT",1,None,1,0),
        ("address","TEXT",1,None,2,0),
        ("conversation_id","TEXT",1,None,0,0)]
    index=db.execute("PRAGMA index_list(contact_address_aliases)").fetchone()[1]
    keys=[(r[2],r[3],r[4]) for r in db.execute(f"PRAGMA index_xinfo({index})") if r[5]]
    assert keys==[("user_id",0,"BINARY"),("address",0,"BINARY")]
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
    assert not db.execute("PRAGMA table_info(contact_address_aliases)").fetchall()
