"""Exact existing conversation draft record with historical evidence.

All rows fictional. Existing owner-expiry prerequisite is an explicit
no-effect observation; actual conversation read is query-only.
"""
import json
from pathlib import Path
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
FIXTURES=ROOT/"rust/userio-read-store/tests/fixtures"
OWNER="fictional-owner"


def reference(*,augment=None):
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    expiry_calls=[]
    try:
        db.execute("""INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
                   VALUES (?,'chat','chat','route','telegram','sender',100,'account','peer')""",(OWNER,))
        db.execute("INSERT INTO phone_conversation_aliases VALUES (?,'alias','chat')",(OWNER,))
        db.execute("""INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt,delivery_state,
                    delivery_attempt_generation,delivery_attempts,delivery_reason,delivery_evidence_json)
                    VALUES (?,'draft','chat','fictional body','delivery_unknown',100,NULL,'unknown',2,2,'fixture',?)""",
                    (OWNER,'{"history":{"status":"unknown"}}'))
        events=(FIXTURES/"draft_delivery_history.sql").read_text().split("WITH RECURSIVE",1)[1]
        db.executescript("WITH RECURSIVE"+events)
        if augment is not None:
            augment(store,db)
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        # No expiry mutation: same verified owner prerequisite explicitly
        # observed in this synthetic fixture. All actual detail projections run.
        store.expire_proposed_drafts=lambda *,user_id: expiry_calls.append(user_id)
        record=store.conversation("alias",user_id=OWNER)
        assert expiry_calls==[OWNER]
        assert record["id"]=="chat" and len(record["drafts"])==1
        db.commit()
        return record["drafts"][0]
    finally:
        store.close()


def test_actual_legacy_draft_detail_same_snapshot_preserves_fields():
    result=reference()
    assert result==json.loads((FIXTURES/"draft_detail_history.json").read_text())
    assert result["sent"] is False and result["outbox_receipt"]==""
    assert result["context_status"]=="unknown" and result["reply_to"] is None
    assert len(result["delivery_history"])==20
