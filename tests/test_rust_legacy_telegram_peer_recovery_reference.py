"""Execute only the exact legacy peer recovery SQL on fictional metadata."""
from pathlib import Path
import re
import sqlite3
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def test_owner_observation_and_uncommittable_proposal_source():
    text=(RUST/"legacy_telegram_peer_recovery.rs").read_text()
    assert "mod legacy_telegram_peer_recovery;" in (RUST/"lib.rs").read_text()
    for fragment in ("&ExistingBootstrapObservation", "owner.configured_facts().user_id()",
        'message.owner_id == conversation.owner_id',
        'message.conversation_id == conversation.conversation_id',
        'message.source == "telegram"', "message.received_at.is_finite()",
        "message.message_id.contains(':')", "earliest.message_id.split_once(':')",
        "AmbiguousEarliest", "MissingVerifiedWriterOwner", 'expected_peer_id: ""'):
        assert fragment in text
    assert "rusqlite" not in text and "execute(" not in text and "UPDATE " not in text
    assert "MissingPostBasePhase::WorkspacePolicyRowsAndMarker" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def legacy_query():
    source=STORE.read_text().split("def _workspace_policy_migration(self)",1)[1]
    sql=re.search(r'"""(UPDATE conversations SET\s+peer_id=substr.*?)"""',source,re.S).group(1)
    assert "ORDER BY m.received_at LIMIT 1" in sql and "m.message_id GLOB '*:*'" in sql
    return sql

def msg(id,time,owner="fixture-owner",chat="fixture-chat",source="telegram"):
    return (owner,chat,source,id,time)

@pytest.mark.parametrize("source,current,messages,expected",[
    ("telegram","",[msg("peer-first:event",1),msg("peer-later:event",2)],"peer-first"),
    ("telegram","",[msg("no-colon",1),msg("peer-later:event",2)],""),
    ("telegram","",[msg("no-colon",1)],""),
    ("telegram","",[msg("foreign:event",0,owner="foreign-owner"),msg("own:event",1)],"own"),
    ("telegram","",[msg("other-chat:event",0,chat="different-chat"),msg("own:event",1)],"own"),
    ("telegram","",[msg("other-source:event",0,source="other"),msg("own:event",1)],"own"),
    ("telegram","",[msg(":event",1)],""),
    ("telegram","",[msg("условный-пир:event",1)],"условный-пир"),
    ("telegram","already",[msg("peer:event",1)],"already"),
    ("other","",[msg("peer:event",1)],""),
    ("telegram","",[msg("foreign:event",0,owner="foreign-owner")],""),
])
def test_actual_legacy_peer_prefix_same_owner_and_earliest_row(source,current,messages,expected):
    with sqlite3.connect(":memory:") as db:
        db.executescript("""
          CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
          CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,received_at REAL);
        """)
        db.execute("INSERT INTO conversations VALUES(?,?,?,?)",("fixture-owner","fixture-chat",source,current))
        db.execute("INSERT INTO conversations VALUES(?,?,?,?)",("foreign-owner","fixture-chat","telegram","foreign-bound"))
        db.executemany("INSERT INTO messages VALUES(?,?,?,?,?)",messages)
        db.execute(legacy_query())
        assert db.execute("SELECT peer_id FROM conversations WHERE user_id='fixture-owner'").fetchone()==(expected,)
        assert db.execute("SELECT peer_id FROM conversations WHERE user_id='foreign-owner'").fetchone()==("foreign-bound",)
