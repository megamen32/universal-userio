"""Execute only the actual legacy recovery block with fictional SQL rows."""
import sqlite3
import textwrap
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / "rust/userio-read-store/src"
STORE = ROOT / "src/universal_userio/store.py"

def test_candidate_proposal_is_not_a_writer_or_authority():
    parent=(RUST/"conversation_schema_migration.rs").read_text()
    assert "mod legacy_account_ref_recovery;" in parent
    text=(RUST/"legacy_account_ref_recovery.rs").read_text()
    for required in ('account.owner_id == conversation.owner_id',
                     'conversation.source.starts_with("chatgpt:")',
                     'account.provider == "chatgpt"',
                     'account.id == conversation.source',
                     'account.enabled == 1',
                     'account.provider == "sms"',
                     'account.id == "sms"',
                     'MissingVerifiedWriterOwner',
                     'expected_account_ref: ""'):
        assert required in text
    assert "rusqlite" not in text and "execute(" not in text
    assert "AdmittedOwner" not in text
    scope=(RUST/"ordinary_base_order_observation.rs").read_text()
    assert "stage_isolated_legacy_account_ref_backfill(tx)" in scope
    assert "MissingOrdinaryAdditivePhase::LaterPolicyAndDerivedPhases" in scope

CASES=[
    ("chatgpt:fixture", "", [("owner","chatgpt:fixture","chatgpt",0)], "chatgpt:fixture"),
    ("chatgpt:fixture", "", [("owner","other","chatgpt",1)], ""),
    ("chatgpt:fixture", "", [("owner","chatgpt:fixture","sms",1)], ""),
    ("chatgpt", "", [("owner","chosen","chatgpt",1),("owner","disabled","chatgpt",0)], "chosen"),
    ("chatgpt", "", [("owner","one","chatgpt",1),("owner","two","chatgpt",1)], ""),
    ("chatgpt", "", [("owner","not-one","chatgpt",2)], ""),
    ("sms", "", [("owner","sms","sms",1),("owner","other","sms",1)], "sms"),
    ("sms", "", [("owner","sms","sms",0),("owner","other","sms",1)], "other"),
    ("sms", "", [("owner","one","sms",1),("owner","two","sms",1)], ""),
    ("sms", "", [("foreign","sms","sms",1),("owner","other","sms",1)], "other"),
    ("chatgpt", "", [("foreign","chosen","chatgpt",1)], ""),
    ("telegram", "", [("owner","one","telegram",1)], ""),
    ("chatgpt", "already", [("owner","chosen","chatgpt",1)], "already"),
    ("ChatGPT", "", [("owner","chosen","chatgpt",1)], ""),
    ("chatgpt:", "", [("owner","chatgpt:","chatgpt",0)], "chatgpt:"),
]
@pytest.mark.parametrize("source,current,accounts,expected",CASES)
def test_actual_legacy_selection_with_fictional_owner_scoped_rows(source,current,accounts,expected):
    text=STORE.read_text()
    start=text.index('        legacy = self._connection.execute(',text.index('# Recover deterministic account ownership'))
    end=text.index('        for column in ("conversation_kind',start)
    recovery=textwrap.dedent(text[start:end])
    with sqlite3.connect(":memory:") as db:
        db.row_factory=sqlite3.Row
        db.executescript("""
          CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
          CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,PRIMARY KEY(user_id,id));
        """)
        db.execute("INSERT INTO conversations VALUES(?,?,?,?)",("owner","same-id",source,current))
        db.execute("INSERT INTO conversations VALUES(?,?,?,?)",("foreign","same-id","unsupported","foreign-unchanged"))
        db.executemany("INSERT INTO provider_accounts VALUES(?,?,?,?)",accounts)
        exec(compile(recovery, str(STORE), "exec"), {"self":SimpleNamespace(_connection=db)})
        assert db.execute("SELECT account_ref FROM conversations WHERE user_id='owner'").fetchone()[0]==expected
        assert db.execute("SELECT account_ref FROM conversations WHERE user_id='foreign'").fetchone()[0]=="foreign-unchanged"
