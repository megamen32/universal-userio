"""Execute only the four exact legacy classification statements on toy rows."""
from pathlib import Path
import re
import sqlite3
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def test_proposal_remains_owner_scoped_and_uncommittable():
    text=(RUST/"legacy_conversation_kind_proposal.rs").read_text()
    assert "mod legacy_conversation_kind_proposal;" in (RUST/"lib.rs").read_text()
    for fragment in ("&ExistingBootstrapObservation","owner.configured_facts().user_id()",
        'facts.conversation_kind != "unknown"', "is_ascii_digit()", "eq_ignore_ascii_case",
        '"telegram"', '"mail"', '"email"', '"gmail"', '"sms"', '"phone"', '"chatgpt"', '"max"',
        '"gmail:"', '"chatgpt:"', '"whatsapp"', '"@g.us"', '"@s.whatsapp.net"', '"@lid"',
        "MissingVerifiedWriterOwner", "MissingPolicyEligibilityProof"):
        assert fragment in text
    assert "rusqlite" not in text and "execute(" not in text and "UPDATE " not in text
    assert "MissingPostBasePhase::WorkspacePolicyRowsAndMarker" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def legacy_sql():
    source=STORE.read_text().split("def _workspace_policy_migration(self)",1)[1].split("legacy_rows =",1)[0]
    statements=re.findall(r'"""(UPDATE conversations SET conversation_kind=.*?)"""',source,re.S)
    assert len(statements)==4
    return statements

@pytest.mark.parametrize("source,peer,sender,kind,expected",[
    ("telegram","1fictional","fixture","unknown","direct"),
    ("telegram","-fictional","fixture","unknown","unknown"),
    ("telegram","１fictional","fixture","unknown","unknown"),
    ("telegram","","fixture","unknown","unknown"),
    ("Telegram","1fixture","fixture","unknown","unknown"),
    ("mail","","fixture","unknown","direct"),
    ("email","","fixture","unknown","direct"),
    ("gmail","","fixture","unknown","direct"),
    ("sms","","fixture","unknown","direct"),
    ("phone","","fixture","unknown","direct"),
    ("chatgpt","","fixture","unknown","direct"),
    ("max","","fixture","unknown","direct"),
    ("GMAIL:fixture","","fixture","unknown","direct"),
    ("CHATGPT:fixture","","fixture","unknown","direct"),
    ("GMAIL","","fixture","unknown","unknown"),
    ("whatsapp","","fixture@G.US","unknown","group"),
    ("whatsapp","","fixture@S.WHATSAPP.NET","unknown","direct"),
    ("whatsapp","","fixture@LID","unknown","direct"),
    ("Whatsapp","","fixture@g.us","unknown","unknown"),
    ("whatsapp","","fixture@g.us.suffix","unknown","unknown"),
    ("telegram","1fixture","fixture","group","group"),
    ("mail","","fixture","channel","channel"),
    ("other","","fixture","unknown","unknown"),
])
def test_exact_legacy_classification_preserves_other_metadata(source,peer,sender,kind,expected):
    with sqlite3.connect(":memory:") as db:
        db.execute("""CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,peer_id TEXT,sender TEXT,
         conversation_kind TEXT,account_ref TEXT,conversation_key TEXT,eligible INTEGER)""")
        db.execute("INSERT INTO conversations VALUES(?,?,?,?,?,?,?,?,?)",("fixture-owner","fixture-id",source,peer,sender,kind,"fixture-account","fixture-key",0))
        for statement in legacy_sql():
            db.execute(statement)
        assert db.execute("SELECT conversation_kind,peer_id,account_ref,conversation_key,eligible FROM conversations").fetchone()==(expected,peer,"fixture-account","fixture-key",0)
