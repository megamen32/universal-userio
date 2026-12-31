"""Actual passive Telegram profile/contact effects using fictional direct envelope."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_passive_profile_whitelist_and_explicit_contact_precedence(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:fixture"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        service=UserIOService(store,None,None); entry={"user_id":user,"account_ref":account}
        payload={"route_id":"telegram","account_id":account,"message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":account+"|88:31","sender":"88","sender_name":"  Observed fixture  ","peer_id":"88","body":"synthetic profile","direction":"incoming","peer_profile":{"username":"fixture_handle","first_name":"Fictional","last_name":"Example","unknown":"discarded"}}}
        first=ingest(service,entry,payload,1730000000.0)
        assert first["accepted"] is True
        def profile():
            return tuple(store._connection.execute("SELECT username,first_name,last_name,phone FROM search_profiles WHERE user_id=? AND conversation_id=?",(user,first["conversation_id"])).fetchone())
        def contact():
            return tuple(store._connection.execute("SELECT name,is_explicit,updated_at FROM contact_names WHERE user_id=? AND source='telegram' AND sender='88'",(user,)).fetchone())
        assert profile()==("fixture_handle","Fictional","Example","")
        assert contact()[:2]==("Observed fixture",0)
        initial=contact()
        assert ingest(service,entry,payload,1730000001.0)["accepted"] is False
        assert contact()==initial
        payload["message"]["peer_profile"]={"first_name":"Updated fiction"}
        payload["message"]["sender_name"]="Updated observed fixture"
        assert ingest(service,entry,payload,1730000002.0)["accepted"] is False
        assert profile()==("","Updated fiction","","")
        assert contact()[:2]==("Updated observed fixture",0)
        store._connection.execute("UPDATE contact_names SET name='Pinned by owner',is_explicit=1 WHERE user_id=? AND source='telegram' AND sender='88'",(user,));store._connection.commit()
        pinned=contact()
        payload["message"]["sender_name"]="Another remote name"
        payload["message"]["peer_profile"]={}
        assert ingest(service,entry,payload,1730000003.0)["accepted"] is False
        assert contact()==pinned and profile()==("","Updated fiction","","")
        assert store._connection.execute("SELECT COUNT(*) FROM workspace_events").fetchone()[0]==0
        core=(ROOT/"rust/userio-core/src/telegram_passive_projection.rs").read_text()
        storage=(ROOT/"rust/userio-read-store/src/configured_telegram_passive_ingress.rs").read_text()
        assert "PassiveTelegramProfile" in core and "stage_passive_profile" in storage
    finally:
        store.close()
