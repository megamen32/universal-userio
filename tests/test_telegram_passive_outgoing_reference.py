"""Actual legacy outgoing observation, no provider send or draft effect."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_passive_outgoing_event_provenance_upgrade_and_direct_refusal(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:fixture"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        service=UserIOService(store,None,None); entry={"user_id":user,"account_ref":account}
        def event(origin,cursor,at):
            return ingest(service,entry,{"route_id":"telegram","account_id":account,"event":{"event_type":"new_message","cursor":cursor,"origin":origin,"message":{"id":17,"peer_id":88,"message":"synthetic sent observation","date":"2024-01-02T03:04:05+00:00","outgoing":True,"sender_id":123,"reply_to_msg_id":5}}},at)
        first=event("unattributed","001",1730000000.0)
        assert first["accepted"] is True and first["draft"] is None
        assert first["cursor"]=="001"
        row=store._connection.execute("SELECT sender,direction,body,provider_reply_to FROM messages").fetchone()
        assert tuple(row)==("88","outgoing","synthetic sent observation","5")
        replay=event("connector","002",1730000001.0)
        assert replay["accepted"] is False and replay["cursor"]=="002"
        assert event("unattributed","003",1730000002.0)["accepted"] is False
        events=store._connection.execute("SELECT event_key,kind,origin,received_at FROM telegram_passive_events").fetchall()
        assert [tuple(r) for r in events]==[(account+"|88:17","new_message","connector",1730000000.0)]
        assert store._connection.execute("SELECT count(*) FROM workspace_events").fetchone()[0]==0
        import pytest
        with pytest.raises(PermissionError):
            ingest(service,entry,{"route_id":"telegram","account_id":account,"message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":account+"|88:18","sender":"88","peer_id":"88","body":"direct outgoing","direction":"outgoing"}},1730000003.0)
        assert store._connection.execute("SELECT count(*) FROM messages").fetchone()[0]==1
        core=(ROOT/"rust/userio-core/src/telegram_passive_projection.rs").read_text()
        store_source=(ROOT/"rust/userio-read-store/src/configured_telegram_passive_ingress.rs").read_text()
        assert "outgoing_origin" in core and "stage_outgoing_provenance" in store_source
    finally:
        store.close()
