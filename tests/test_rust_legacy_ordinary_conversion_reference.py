"""Source plan parity and fictional SQLite legacy copy/rollback, no native effect."""
import ast
import re
import sqlite3
from pathlib import Path
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def legacy_fields():
    tree=ast.parse(STORE.read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="_migrate_legacy")
    fields=next(n for n in fn.body if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="fields")
    return ast.literal_eval(fields.value)

def test_fixed_plan_field_order_matches_legacy_and_is_not_executable():
    text=(RUST/"legacy_ordinary_conversion_plan.rs").read_text()
    assert "mod legacy_ordinary_conversion_plan;" in (RUST/"lib.rs").read_text()
    actual=re.findall(r'const (\w+)_TARGET: &str =\s*"([^"]+)";',text)
    expected=list(legacy_fields().items())[:5]
    assert [(name.lower(),target) for name,target in actual]==[(name,fields[0]) for name,fields in expected]
    assert "CredentialBearingProviderAccountsExcluded" in text
    assert "VerifiedWritableOwnerMissing" in text
    assert "LosslessCopyAndDropProofMissing" in text
    assert "StageCurrentDataBase" in text and "DropOnlyAfterLosslessProof" in text
    assert "rusqlite" not in text and "execute(" not in text
    assert "credential_ref" not in text and "api_tokens" not in text
    assert "MissingBasePhase::AuthOwnerBootstrapAndLegacyProof" in (RUST/"ordinary_base_order_observation.rs").read_text()

@pytest.mark.parametrize("old_columns,expected",[
    ("id TEXT PRIMARY KEY,conversation_key TEXT UNIQUE NOT NULL,route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,updated_at REAL NOT NULL",("fixture-id",None,"approve")),
    ("id TEXT PRIMARY KEY,conversation_key TEXT UNIQUE NOT NULL,route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',updated_at REAL NOT NULL",("fixture-id","fixture-person","approve")),
])
def test_actual_legacy_conversation_projection_and_rollback(old_columns,expected):
    with sqlite3.connect(":memory:") as db:
        db.execute(f"CREATE TABLE conversations({old_columns})")
        cols=[row[1] for row in db.execute("PRAGMA table_info(conversations)")]
        before={"id":"fixture-id","conversation_key":"fixture:key","route_id":"fixture-route","source":"fixture","sender":"fixture-sender","identity_id":"fixture-person","response_mode":"approve","updated_at":1}
        db.execute("INSERT INTO conversations("+",".join(cols)+") VALUES("+",".join("?" for _ in cols)+")",[before[c] for c in cols])
        db.commit()
        db.execute("BEGIN")
        db.execute("ALTER TABLE conversations RENAME TO legacy_conversations")
        src=STORE.read_text()
        ddl=re.search(r"CREATE TABLE IF NOT EXISTS conversations \(.*?\);",src,re.S).group()
        db.execute(ddl)
        target,candidates=legacy_fields()["conversations"]
        expr=[c if c in cols else {"response_mode":"'approve'"}.get(c,"NULL") for c in candidates]
        db.execute(f"INSERT OR IGNORE INTO conversations(user_id,{target}) SELECT ?,{','.join(expr)} FROM legacy_conversations",("fictional-owner",))
        assert db.execute("SELECT id,identity_id,response_mode FROM conversations").fetchone()==expected
        assert db.execute("SELECT count(*) FROM conversations").fetchone()==(1,)
        db.execute("DROP TABLE legacy_conversations")
        db.rollback()
        assert [row[1] for row in db.execute("PRAGMA table_info(conversations)")]==cols
        assert db.execute("SELECT count(*) FROM conversations").fetchone()==(1,)

@pytest.mark.parametrize("table,shape_name",[
    ("conversations","CONVERSATIONS_BOTH_ADDITIVE"),("messages","MESSAGES_INITIAL"),
    ("messages","MESSAGES_FRESH"),("drafts","DRAFTS_SHAPE"),
    ("identities","IDENTITIES_SHAPE"),("reply_rules","REPLY_RULES_SHAPE"),
])
def test_known_ordinary_shape_copy_no_row_loss_and_whole_rollback(table,shape_name):
    text=(RUST/"legacy_ordinary_conversion_plan.rs").read_text()
    shape=re.search(r"const "+shape_name+r': &str =\s*"([^"]+)";',text).group(1)
    target_sql=re.search(r"const "+table.upper()+r'_TARGET: &str =\s*"([^"]+)";',text).group(1)
    target,candidates=legacy_fields()[table]
    assert target_sql==target
    with sqlite3.connect(":memory:") as db:
        db.execute(f"CREATE TABLE {table} "+shape)
        info=db.execute(f"PRAGMA table_info({table})").fetchall()
        cols=[col[1] for col in info]
        values=[1.0 if col[2]=="REAL" else "fictional-"+col[1] for col in info]
        db.execute(f"INSERT INTO {table} VALUES("+",".join("?" for _ in cols)+")",values)
        db.commit()
        before=db.execute(f"SELECT * FROM {table}").fetchall()
        db.execute("BEGIN")
        db.execute(f"ALTER TABLE {table} RENAME TO legacy_{table}")
        ddl=re.search(r"CREATE TABLE IF NOT EXISTS "+table+r" \(.*?\);",STORE.read_text(),re.S).group()
        db.execute(ddl)
        expr=[c if c in cols else {"response_mode":"'approve'"}.get(c,"NULL") for c in candidates]
        expected_values=[values[cols.index(c)] if c in cols else ("approve" if c=="response_mode" else None) for c in candidates]
        db.execute(f"INSERT OR IGNORE INTO {table}(user_id,{target}) SELECT ?,{','.join(expr)} FROM legacy_{table}",("fictional-owner",))
        assert db.execute(f"SELECT user_id,{target} FROM {table}").fetchall()==[("fictional-owner",*expected_values)]
        assert db.execute(f"SELECT count(*) FROM {table}").fetchone()==(len(before),)
        db.execute(f"DROP TABLE legacy_{table}")
        db.rollback()
        assert db.execute(f"SELECT * FROM {table}").fetchall()==before


def test_legacy_insert_ignore_collision_is_not_lossless_and_requires_rollback():
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE legacy_messages(source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,received_at REAL,seen_at REAL,PRIMARY KEY(source,message_id))")
        db.execute("INSERT INTO legacy_messages VALUES('fixture','same-id','legacy-chat','legacy-sender','legacy-body',1,NULL)")
        ddl=re.search(r"CREATE TABLE IF NOT EXISTS messages \(.*?\);",STORE.read_text(),re.S).group()
        db.execute(ddl)
        db.execute("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES('fictional-owner','fixture','same-id','current-chat','current-sender','current-body',2)")
        db.commit()
        target,candidates=legacy_fields()["messages"]
        db.execute("BEGIN")
        before=db.total_changes
        db.execute(f"INSERT OR IGNORE INTO messages(user_id,{target}) SELECT ?,{','.join(candidates)} FROM legacy_messages",("fictional-owner",))
        assert db.total_changes==before # legacy skipped the conflicting row
        assert db.execute("SELECT COUNT(*) FROM legacy_messages").fetchone()==(1,)
        # No DROP is safe without the explicitly missing lossless proof.
        db.rollback()
        assert db.execute("SELECT body FROM legacy_messages").fetchone()==("legacy-body",)
        assert db.execute("SELECT body FROM messages").fetchone()==("current-body",)
