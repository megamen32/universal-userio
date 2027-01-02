"""Actual direct selected Telegram peer profile envelope and durable legacy sink."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_same_peer_profile_producer_contract(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:123"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        service=UserIOService(store,None,None); entry={"user_id":user,"account_ref":account}
        payload={"route_id":"telegram","account_id":account,"message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":account+"|88:31","sender":"Fictional Writer","peer_id":"88","sender_name":"Fictional Writer","peer_profile":{"username":"fixture_handle","first_name":"Fictional","last_name":"Writer","phone":""},"body":"synthetic","direction":"incoming"}}
        result=ingest(service,entry,payload,1730000000.0)
        assert result["accepted"] is True
        assert tuple(store._connection.execute("SELECT username,first_name,last_name,phone FROM search_profiles WHERE conversation_id=?",(result["conversation_id"],)).fetchone())==("fixture_handle","Fictional","Writer","")
        assert tuple(store._connection.execute("SELECT sender,name FROM contact_names WHERE user_id=? AND source='telegram'",(user,)).fetchone())==("Fictional Writer","Fictional Writer")
        assert ingest(service,entry,payload,1730000001.0)["accepted"] is False
        producer=(ROOT/"connectors/telegram-grammers/src/incoming.rs").read_text()
        assert "observe_batch_profiles" in producer and "self.profiles=observe_batch_profiles(&users)" in producer
        assert 'payload["message"]["peer_profile"]' in producer and "user.min" in producer and "user.deleted" in producer
    finally:
        store.close()
