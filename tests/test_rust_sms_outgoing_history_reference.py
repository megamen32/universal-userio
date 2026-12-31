"""Actual SMS history original receipt candidate, not an outbound operation."""
from pathlib import Path
import json
from universal_userio.channels.sms_gateway import SmsInboundMessage
from universal_userio.contracts import InboxMessage,ReplyDraft
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.sms_ingress import poll_once
ROOT=Path(__file__).resolve().parents[1]
def test_actual_sms_outgoing_history_original_receipt_and_approval_gate(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db");svc=UserIOService(store,None,None)
    user=store.default_user_id
    store.register_account(account_id="sms",provider="sms",display_name="fixture",can_read=True,can_reply=True,credential_ref="sms-native:default")
    cid,_=svc.receive(InboxMessage("sms","sms-native:1","900","seed",1),route_id="sms",account_ref="sms")
    store.add_draft(ReplyDraft("fictional-draft",cid,"  answer  ","proposed"))
    store.claim_draft_send("fictional-draft",user_id=user)
    class Sink:
        def accounts(self):return [{"id":"sms","provider":"sms","enabled":True,"transport":"native","capabilities":["read"]}]
        def cursor(self,key):return store.user_preference("source_cursor:"+key,user_id=user)
        def set_cursor(self,key,value):store.set_user_preference("source_cursor:"+key,value,user_id=user)
        def send_message(self,**kw):
            svc.receive(InboxMessage(kw["source"],kw["message_id"],kw["sender"],kw["body"],kw["received_at"],direction=kw["direction"],reconciliation=kw["reconciliation"],provider_read=kw["provider_read"],outbox_receipt=kw["outbox_receipt"]),route_id="sms",account_ref="sms",user_id=user)
    class Gateway:
        def history(self,**kw):
            return {"messages":[SmsInboundMessage("sms-native:21","900","  answer  ",100.0,direction="outgoing",outbox_receipt="fictional-native-receipt"),SmsInboundMessage("sms-native:22","901","unattributed",101.0,direction="outgoing")],"next_after_id":22,"snapshot_id":22,"has_more":False,"pending_ids":[]}
    try:
        assert poll_once(Sink(),Gateway())==2
        raw=store._connection.execute("SELECT direction,body,outbox_receipt FROM messages WHERE message_id='sms-native:21'").fetchone()
        assert tuple(raw)==("outgoing","  answer  ","fictional-native-receipt")
        assert not store.conversation(cid)["messages"][-1].get("outbox_receipt")
        store.approve("fictional-draft","fictional-native-receipt")
        assert store.conversation(cid)["messages"][-1]["outbox_receipt"]=="fictional-native-receipt"
        assert store._connection.execute("SELECT count(*) FROM drafts").fetchone()[0]==1
        assert json.loads(Sink().cursor("sms-native-history:sms"))["after_id"]==22
        core=(ROOT/"rust/userio-core/src/sms_native_history.rs").read_text()
        storage=(ROOT/"rust/userio-read-store/src/configured_inbound_page.rs").read_text()
        assert "ordinary_selection" in core and "stage_sms_history_receipt" in storage
    finally:
        store.close()
