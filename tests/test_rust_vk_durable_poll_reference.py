"""Actual legacy VK personal per-peer history and dialog rotation."""
from pathlib import Path
import pytest
from universal_userio import account_connections as conn
from universal_userio.channels import vk_personal
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_vk_text_history_and_dialog_cursor(monkeypatch,tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db");svc=UserIOService(store,None,None)
    user=store.default_user_id
    store.register_account(account_id="vk:42",provider="vk",display_name="fixture",can_read=True,can_reply=True,credential_ref="connector:"+"a"*32,user_id=user)
    calls=[]
    class Reader:
        def __init__(self,token): assert token=="synthetic-token"
        def conversations(self,**kw):
            return {"count":1,"profiles":[{"id":111,"first_name":"Fictional","last_name":"Peer"}],"items":[{"conversation":{"peer":{"id":111,"type":"user"},"in_read":11},"last_message":{"id":12}}]}
        def history(self,peer_id,**kw):
            calls.append((peer_id,kw))
            return [{"id":12,"date":1002,"from_id":42,"out":1,"text":"answer"},{"id":11,"date":1001,"from_id":111,"out":0,"text":"  fictional  "}]
    monkeypatch.setattr(vk_personal,"VKPersonalReader",Reader)
    secret={"account_id":"vk:42","user_id":user,"access_token":"synthetic-token"}
    poller=conn.UserAccountPoller(svc,vault=object())
    try:
        poller.poll_vk_personal(secret)
        assert [tuple(r) for r in store._connection.execute("SELECT message_id,sender,direction,body,provider_read FROM messages ORDER BY message_id")]==[("vk:42|111:11","111","incoming","  fictional  ",1),("vk:42|111:12","42","outgoing","answer",None)]
        assert store.user_preference("vk-personal:message-cursor:vk:42:111",user_id=user)=="12"
        assert store.user_preference("vk-personal:dialog-page:vk:42",user_id=user)=="0"
        poller.poll_vk_personal(secret)
        assert len(calls)==1
        class Gap(Reader):
            def conversations(self,**kw):
                return {"count":1,"items":[{"conversation":{"peer":{"id":111,"type":"user"}},"last_message":{"id":500}}]}
            def history(self,peer_id,**kw):
                return [{"id":i,"date":1000+i,"from_id":111,"out":0,"text":"fictional"} for i in range(500-kw.get("offset",0),460-kw.get("offset",0),-1)]
        monkeypatch.setattr(vk_personal,"VKPersonalReader",Gap)
        with pytest.raises(RuntimeError,match="catch-up"):
            poller.poll_vk_personal(secret)
        assert store.user_preference("vk-personal:message-cursor:vk:42:111",user_id=user)=="12"
        source=(ROOT/"rust/userio-read-store/src/configured_vk_personal_source.rs").read_text()
        assert "run_selected_vk_slot" in source and "rotate_dialog_cursor" in source and "assemble_history" in source
    finally:
        store.close()
