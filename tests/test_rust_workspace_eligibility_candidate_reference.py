"""Exact legacy policy migration eligibility statements on fictional SQLite."""
from pathlib import Path
import re
import sqlite3
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def test_candidate_only_scope_and_complete_snapshot_blocker():
    text=(RUST/"workspace_eligibility_candidate.rs").read_text()
    assert "mod workspace_eligibility_candidate;" in (RUST/"lib.rs").read_text()
    for fragment in ("&ExistingBootstrapObservation","owner.configured_facts().user_id()",
        "event.owner_id != conversation.owner_id","event.conversation_id != conversation.conversation_id",
        'conversation.kind != "direct"',"phase.eligible_added","phase.marker_present",
        "conversation.exclusion.is_none()",'action == Some("allow")',
        'action.unwrap_or("inherit") == "inherit"', "default.enabled == 1",
        "MissingVerifiedWriterOwner","MissingCompleteWriterSnapshot","MissingPolicyEligibilityProof"):
        assert fragment in text
    assert "rusqlite" not in text and "execute(" not in text and "UPDATE " not in text
    assert "MissingPostBasePhase::WorkspacePolicyRowsAndMarker" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def legacy_sql():
    body=STORE.read_text().split("def _workspace_policy_migration(self)",1)[1]
    negative=re.search(r'"""(UPDATE workspace_events SET eligible=0.*?)"""',body,re.S).group(1)
    positive=re.search(r'"""(UPDATE workspace_events AS e SET eligible=1.*?)"""',body,re.S).group(1)
    assert 'if eligible_added:' in body and 'workspace_conversation_kind_backfilled_v1' in body
    return negative,positive

@pytest.mark.parametrize("kind,initial,added,marker,action,excluded,default,expected",[
    ("direct",0,True,False,None,False,None,1),
    ("direct",0,True,False,"ignore",False,None,0),
    ("direct",0,True,False,"allow",True,None,0),
    ("direct",0,True,False,None,False,0,0),
    ("direct",0,True,False,None,False,2,0),
    ("direct",0,True,False,"allow",False,0,1),
    ("direct",0,True,False,"unsupported",False,1,0),
    ("direct",0,True,False,"inherit",False,1,1),
    ("group",0,True,False,"allow",False,0,1),
    ("group",0,True,False,None,False,1,1),
    ("group",0,True,False,None,False,None,0),
    ("unknown",0,True,False,"allow",True,1,0),
    ("group",1,False,False,"allow",False,1,0),
    ("direct",1,False,False,"ignore",True,0,1),
    ("direct",2,False,False,None,False,None,2),
    ("group",1,False,True,None,False,None,1),
    (None,1,False,False,None,False,None,1),
])
def test_actual_legacy_negative_then_conditional_positive_predicates(kind,initial,added,marker,action,excluded,default,expected):
    with sqlite3.connect(":memory:") as db:
        db.executescript("""
          CREATE TABLE workspace_events(user_id TEXT,conversation_id TEXT,eligible INTEGER);
          CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_kind TEXT);
          CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT);
          CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT);
          CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER);
        """)
        db.execute("INSERT INTO workspace_events VALUES('fixture-owner','same-chat',?)",(initial,))
        if kind is not None:
            db.execute("INSERT INTO conversations VALUES('fixture-owner','same-chat',?)",(kind,))
        db.execute("INSERT INTO conversations VALUES('foreign-owner','same-chat','direct')")
        db.execute("INSERT INTO workspace_chat_rules VALUES('foreign-owner','same-chat','allow')")
        db.execute("INSERT INTO workspace_exclusions VALUES('foreign-owner','same-chat')")
        db.execute("INSERT INTO workspace_policy_defaults VALUES('foreign-owner','direct',1)")
        if action is not None:
            db.execute("INSERT INTO workspace_chat_rules VALUES('fixture-owner','same-chat',?)",(action,))
        if excluded:
            db.execute("INSERT INTO workspace_exclusions VALUES('fixture-owner','same-chat')")
        if default is not None:
            db.execute("INSERT INTO workspace_policy_defaults VALUES('fixture-owner',?,?)",(kind,default))
        negative,positive=legacy_sql()
        if not marker:
            db.execute(negative)
            if added:
                db.execute(positive)
        assert db.execute("SELECT eligible FROM workspace_events").fetchone()==(expected,)
