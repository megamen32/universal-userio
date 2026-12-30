"""A historical accepted event cannot become current receipt or approval.

One owned fictional actual legacy SQLite snapshot. No expiry effect or send.
"""
import json
from types import SimpleNamespace
import pytest
from universal_userio.draft_status import read_draft_status
from universal_userio.service import UserIOService, DeliveryUnavailableError
from universal_userio.store import SQLiteUserIOStore

OWNER="fictional-owner"


def test_old_accepted_evidence_never_authorizes_current_unknown_or_replay():
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    try:
        db.execute("""INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
                   VALUES (?,'chat','chat','route','telegram','sender',100,'account','peer')""",(OWNER,))
        db.execute("""INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt,delivery_state,delivery_attempt_generation,delivery_evidence_json)
                   VALUES (?,'draft','chat','fictional body','delivery_unknown',100,NULL,'unknown',2,?)""",
                   (OWNER,json.dumps({"history":{"status":"unknown"}})))
        db.execute("""INSERT INTO draft_delivery_reconciliation_events(user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json)
                   VALUES (?,'draft',90,0,'sending','claimed','approved','delivered','accepted','historical fixture',?)""",
                   (OWNER,json.dumps({"receipt":"fictional-old-receipt","operation_id":"fictional-old-operation","generation":1})))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        # Existing Store.conversation would invoke expiry; fixtures only
        # observe the already-completed expiry prerequisite, no mutation.
        def claim(*args,**kwargs):raise AssertionError("unknown delivery must not enter claim or retry")
        adapter=SimpleNamespace(_lock=store._lock,_connection=db,_user=store._user,
            conversation=store.conversation_identity,draft=store.draft,draft_media_ids=store.draft_media_ids,
            _table_exists=store._table_exists,capability_enabled=lambda name,**kw:name=="send",
            send_enabled=lambda **kw:True,claim_draft_send=claim)
        principal=SimpleNamespace(user_id=OWNER,read_only=False,meeting_recorder=False,messenger_accounts=None,messenger_grants=None)
        history=store.draft_delivery_reconciliation_events("draft",user_id=OWNER)
        assert history[0]["resolution"]=="accepted"
        assert history[0]["evidence"]["receipt"]=="fictional-old-receipt"
        actual=read_draft_status(adapter,principal,dict(conversation_id="chat",draft_id="draft"))
        assert actual=={"ok":True,"draft":{"state":"present","id":"draft","conversation_id":"chat","body":"fictional body",
            "status":"delivery_unknown","receipt":None,"attachment_upload_ids":[]}}
        state=store.draft_delivery_state("draft",user_id=OWNER)
        assert state["generation"]==2 and state["receipt"]=="" and state["status"]=="delivery_unknown"
        assert "operation_id" not in actual["draft"] and "retry_allowed" not in actual["draft"]
        with pytest.raises(DeliveryUnavailableError) as err:
            UserIOService.approve(SimpleNamespace(_store=adapter),"draft",user_id=OWNER)
        assert err.value.code=="delivery_outcome_unknown"
        db.commit()
    finally:
        store.close()
