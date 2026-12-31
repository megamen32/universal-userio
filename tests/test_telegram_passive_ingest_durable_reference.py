"""Actual registered Telegram passive incoming ingest and replay, synthetic store."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
def test_actual_telegram_passive_new_message_cursor_and_legacy_replay(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional-telegram-passive.db")
    try:
        user=store.default_user_id; account="telegram:fixture"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref",user_id=user)
        service=UserIOService(store,object(),object())
        entry={"user_id":user,"account_ref":account}
        payload={"route_id":"telegram","account_id":account,"event":{"event_type":"new_message","cursor":"00123","message":{"id":17,"peer_id":88,"message":"  original  ","date":"2024-01-02T03:04:05+00:00","outgoing":False,"sender_id":88,"reply_to_msg_id":5}}}
        first=ingest(service,entry,payload,1730000000.0)
        assert first["accepted"] is True and first["cursor"]=="00123"
        assert first["message_id"]==account+"|88:17" and first["draft"] is None
        row=store._connection.execute("SELECT sender,body,direction,provider_reply_to,received_at FROM messages").fetchone()
        assert tuple(row)[:4]==("88","  original  ","incoming","5")
        received=row[4]
        assert store._connection.execute("SELECT COUNT(*) FROM workspace_events").fetchone()[0]==0
        assert ingest(service,entry,payload,1730000001.0)["accepted"] is False
        # A same-room legacy suffix stays the persisted identity; a newer
        # version of this original exact native event is never rolled back.
        store._connection.execute("UPDATE messages SET message_id='88:17',body='newer edit',edited_at=?",(received+10,))
        store._connection.commit()
        payload["event"]["cursor"]="00124"
        result=ingest(service,entry,payload,1730000002.0)
        assert result["accepted"] is False and result["cursor"]=="00124" and result["message_id"]==account+"|88:17"
        assert [tuple(r) for r in store._connection.execute("SELECT message_id,body,edited_at FROM messages")]==[("88:17","newer edit",received+10)]
        assert store._connection.execute("SELECT COUNT(*) FROM workspace_events").fetchone()[0]==0
        source=ROOT/"rust/userio-read-store/src/configured_telegram_passive_ingress.rs"
        assert source.is_file()
        assert "commit_passive_telegram" in source.read_text()
    finally:
        store.close()
