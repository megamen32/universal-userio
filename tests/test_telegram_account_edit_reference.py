"""Actual direct passive edit receipt and existing account-wide batch handoff."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_passive_edit_replay_and_original_date(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:123"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        service=UserIOService(store,None,None); entry={"user_id":user,"account_ref":account}
        payload={"route_id":"telegram","account_id":account,"message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":account+"|88:31","sender":"88","peer_id":"88","body":"original fictional","direction":"incoming","received_at":1730000000.0}}
        first=ingest(service,entry,payload,1730000001.0); assert first["accepted"] is True
        edit={**payload,"message":{**payload["message"],"body":"edited fictional","edited_at":1730000010.0}}
        assert ingest(service,entry,edit,1730000011.0)["accepted"] is False
        assert ingest(service,entry,edit,1730000012.0)["accepted"] is False
        assert ingest(service,entry,payload,1730000013.0)["accepted"] is False
        row=store._connection.execute("SELECT body,received_at,edited_at FROM messages").fetchone()
        assert tuple(row)==("edited fictional",1730000000.0,1730000010.0)
        assert store._connection.execute("SELECT count(*) FROM workspace_events").fetchone()[0]==0
        qr=(ROOT/"deploy/telegram-qr-connector/server.mjs").read_text()
        assert "message.editDate ? { edited_at: Number(message.editDate) }" in qr
        producer=(ROOT/"connectors/telegram-grammers/src/incoming.rs").read_text()
        assert "map_account_edit" in producer and "if !is_edit" in producer
    finally:
        store.close()
