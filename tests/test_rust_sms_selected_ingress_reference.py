"""Actual default SMS history incoming page legacy effects, synthetic gateway."""
from pathlib import Path
import json
from universal_userio.channels.sms_gateway import SmsInboundMessage
from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.sms_ingress import poll_once
ROOT=Path(__file__).resolve().parents[1]
def test_actual_native_sms_selected_incoming_history_cursor(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db");svc=UserIOService(store,None,None)
    user=store.default_user_id
    store.register_account(account_id="sms",provider="sms",display_name="fixture",can_read=True,can_reply=True,credential_ref="sms-native:default")
    class Sink:
        def accounts(self):return [{"id":"sms","provider":"sms","enabled":True,"transport":"native","capabilities":["read"]}]
        def cursor(self,key):return store.user_preference("source_cursor:"+key,user_id=user)
        def set_cursor(self,key,value):store.set_user_preference("source_cursor:"+key,value,user_id=user)
        def send_message(self,**kw):
            svc.receive(InboxMessage(kw["source"],kw["message_id"],kw["sender"],kw["body"],kw["received_at"],direction=kw["direction"],reconciliation=kw["reconciliation"],provider_read=kw["provider_read"]),route_id="sms",account_ref="sms",user_id=user)
    class Gateway:
        def history(self,**kw):
            assert kw["after_id"]==0 and kw["pending_ids"]==[]
            return {"messages":[SmsInboundMessage("sms-native:21","900","  fictional  ",100.0,provider_read=True)],"next_after_id":21,"snapshot_id":22,"has_more":False,"pending_ids":[22]}
    try:
        assert poll_once(Sink(),Gateway())==1
        room=store._connection.execute("SELECT source,account_ref,peer_id,conversation_key,conversation_kind FROM conversations").fetchone()
        assert tuple(room)==("sms","sms","","sms:900","direct")
        row=store._connection.execute("SELECT message_id,sender,body,direction,received_at,provider_read,seen_at FROM messages").fetchone()
        assert tuple(row)==("sms-native:21","900","  fictional  ","incoming",100.0,1,100.0)
        assert not any(e["eligible"] for e in store.workspace_events(after=0)["events"])
        assert json.loads(Sink().cursor("sms-native-history:sms"))=={"after_id":21,"snapshot_id":0,"initialized":True,"pending_ids":[22]}
        core=(ROOT/"rust/userio-core/src/sms_native_history.rs").read_text()
        runtime=(ROOT/"rust/userio-read-store/src/configured_sms_history_read.rs").read_text()
        assert "incoming_selection" in core and "run_selected_sms_history" in runtime
    finally:
        store.close()
