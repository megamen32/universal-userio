"""Exact legacy stored reconciliation events/current evidence, no effects."""
import json
from pathlib import Path
import pytest
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
FIXTURES=ROOT/"rust/userio-read-store/tests/fixtures"
OWNER="fictional-owner"


def reference(*,malformed=False):
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    try:
        db.execute("""INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
                   VALUES (?,'chat','chat','route','telegram','sender',1,'account','peer')""",(OWNER,))
        db.execute("INSERT INTO phone_conversation_aliases VALUES (?,'alias','chat')",(OWNER,))
        db.execute("""INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt,delivery_attempt_generation,delivery_evidence_json)
                    VALUES (?,'draft','chat','fictional body','delivery_unknown',1,NULL,2,?)""",(OWNER,'{"history":{"status":"unknown"}}'))
        # Exact same fictional event rows on actual initialized legacy schema.
        events=(FIXTURES/"draft_delivery_history.sql").read_text().split("WITH RECURSIVE",1)[1]
        db.executescript("WITH RECURSIVE"+events)
        if malformed:
            db.execute("UPDATE draft_delivery_reconciliation_events SET evidence_json='invalid' WHERE user_id=? AND reason='fixture-22'",(OWNER,))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        state=store.draft_delivery_state("draft",user_id=OWNER)
        assert state["status"]=="delivery_unknown" and state["generation"]==2 and state["receipt"]==""
        history=store.draft_delivery_reconciliation_events("draft",user_id=OWNER,limit=20)
        assert len(history)==20 and history[0]["reason"]=="fixture-22" and history[-1]["reason"]=="fixture-3"
        assert history[0]["checked_at"]<history[-1]["checked_at"] # order is event_id, not clock
        assert history[0]["evidence"]=={} and history[1]["evidence"] is None
        assert all(event["reason"] not in {"foreign","other"} for event in history)
        assert store.draft_delivery_reconciliation_events("draft",user_id=OWNER,limit=0)==history[:1]
        assert len(store.draft_delivery_reconciliation_events("draft",user_id=OWNER,limit=1000))==22
        db.commit()
        return dict(delivery_evidence=state["evidence"],delivery_history=history)
    finally:
        store.close()


def test_exact_legacy_history_metadata_without_new_delivery_inference():
    result=reference()
    assert result==json.loads((FIXTURES/"draft_delivery_history.json").read_text())
    assert "sent" not in result and "receipt" not in result


def test_malformed_evidence_is_not_returned_as_raw_history():
    with pytest.raises(json.JSONDecodeError):
        reference(malformed=True)
