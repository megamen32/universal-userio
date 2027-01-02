"""Execute the fixed Rust SQL templates only against caller-owned toy SQLite."""
from pathlib import Path
import re
import sqlite3
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def sql_template(name):
    text=(RUST/"legacy_fixed_conversion_sql.rs").read_text()
    return re.search(r"const "+name+r': &str = r#"(.*?)"#;',text,re.S).group(1)

def ordinary_const(name):
    text=(RUST/"legacy_ordinary_conversion_plan.rs").read_text()
    return re.search(r"const "+name+r': &str =\s*"([^"]+)";',text).group(1)

def render(name,table,target_columns="",select_columns=""):
    return sql_template(name).replace("{target}",table).replace("{source}","legacy_"+table).replace("{target_columns}",target_columns).replace("{select_columns}",select_columns)

def test_builder_has_no_executor_or_owner_value_and_refuses_provider():
    parent=(RUST/"legacy_ordinary_conversion_plan.rs").read_text()
    assert "mod legacy_fixed_conversion_sql;" in parent
    text=(RUST/"legacy_fixed_conversion_sql.rs").read_text()
    assert "plan_legacy_ordinary_conversion(catalogue, false)" in text
    assert "CredentialBearingProviderTablePresent" in text
    assert "VerifiedWritableOwnerMissing" in text
    assert "conditional_drop" in text
    assert "rusqlite" not in text and "execute(" not in text and "COMMIT" not in text
    assert "credential_ref" not in text
    assert "?1" in sql_template("COPY_TEMPLATE") and "?1" in sql_template("LOSSLESS_TEMPLATE")

@pytest.mark.parametrize("table,shape,select",[
    ("conversations","CONVERSATIONS_INITIAL","id,conversation_key,route_id,source,sender,NULL,'approve',updated_at"),
    ("conversations","CONVERSATIONS_FRESH",None),
    ("messages","MESSAGES_INITIAL","source,message_id,conversation_id,sender,body,received_at,NULL"),
    ("messages","MESSAGES_FRESH",None),
    ("drafts","DRAFTS_SHAPE",None),("identities","IDENTITIES_SHAPE",None),("reply_rules","REPLY_RULES_SHAPE",None),
])
def test_actual_fixed_templates_lossless_fictional_savepoint_and_rollback(table,shape,select):
    with sqlite3.connect(":memory:") as db:
        target=ordinary_const(table.upper()+"_TARGET")
        select=select or target
        db.execute(f"CREATE TABLE {table} "+ordinary_const(shape))
        info=db.execute(f"PRAGMA table_info({table})").fetchall()
        values=[1.0 if col[2]=="REAL" else "fictional-"+col[1] for col in info]
        db.execute(f"INSERT INTO {table} VALUES("+",".join("?" for _ in values)+")",values)
        db.commit()
        original=db.execute(f"SELECT * FROM {table}").fetchall()
        db.execute("BEGIN")
        db.execute(sql_template("SAVEPOINT_TEMPLATE"))
        db.execute(render("RENAME_TEMPLATE",table))
        ddl=re.search(r"CREATE TABLE IF NOT EXISTS "+table+r" \(.*?\);",STORE.read_text(),re.S).group()
        db.execute(ddl)
        assert db.execute(render("TARGET_EMPTY_TEMPLATE",table)).fetchone()==(1,)
        db.execute(render("COPY_TEMPLATE",table,target,select),("fictional-owner",))
        assert db.execute(render("LOSSLESS_TEMPLATE",table,target,select),("fictional-owner",)).fetchone()==(1,)
        db.execute(render("DROP_TEMPLATE",table))
        db.execute(sql_template("ROLLBACK_TEMPLATE"))
        db.execute(sql_template("RELEASE_TEMPLATE"))
        assert db.execute(f"SELECT * FROM {table}").fetchall()==original
        db.rollback()

def test_conflicting_target_refuses_empty_preflight_and_lossless_proof():
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE legacy_messages "+ordinary_const("MESSAGES_FRESH"))
        db.execute("INSERT INTO legacy_messages VALUES('fixture','same','legacy','sender','old',1,NULL)")
        db.execute(re.search(r"CREATE TABLE IF NOT EXISTS messages \(.*?\);",STORE.read_text(),re.S).group())
        db.execute("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES('fictional-owner','fixture','same','current','sender','different',2)")
        assert db.execute(render("TARGET_EMPTY_TEMPLATE","messages")).fetchone()==(0,)
        fields=ordinary_const("MESSAGES_TARGET")
        db.execute(render("COPY_TEMPLATE","messages",fields,fields),("fictional-owner",))
        assert db.execute(render("LOSSLESS_TEMPLATE","messages",fields,fields),("fictional-owner",)).fetchone()==(0,)
        assert db.execute("SELECT COUNT(*) FROM legacy_messages").fetchone()==(1,)
