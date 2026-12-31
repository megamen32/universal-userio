"""Actual legacy outgoing watermark and exact native global PTS observation."""
from pathlib import Path
from universal_userio.contracts import InboxMessage
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_global_read_outbox_receipt_and_scope(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:123"
        service=UserIOService(store,None,None)
        for a in (account,"telegram:other"):
            store.register_account(account_id=a,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        for a,peer,id,direction in [(account,"88",10,"outgoing"),(account,"88",20,"outgoing"),(account,"88",4,"incoming"),(account,"99",9,"outgoing"),("telegram:other","88",2,"outgoing")]:
            service.receive(InboxMessage("telegram",f"{a}|{peer}:{id}",peer,"synthetic",100.+id,peer_id=peer,direction=direction),route_id="telegram",user_id=user,account_ref=a,passive=True)
        def observed(pts,maximum):
            return ingest(service,{"user_id":user,"account_ref":account},{"route_id":"telegram","account_id":account,"event":{"event_type":"message_read","cursor":str(pts),"inbox":False,"peer_id":88,"max_id":maximum}},1730000000.0)
        assert observed(12,10)=={"account_id":account,"cursor":"12"}
        assert observed(13,7)=={"account_id":account,"cursor":"13"}
        assert {r[0] for r in store._connection.execute("SELECT message_id,provider_read FROM messages") if r[1]}=={account+"|88:10"}
        qr=(ROOT/"deploy/telegram-qr-connector/server.mjs").read_text()
        assert 'name === "UpdateReadHistoryOutbox"' in qr and 'read_outbox_max_id"]:Number(update.maxId)' in qr
        producer=(ROOT/"connectors/telegram-grammers/src/incoming.rs").read_text()
        assert "map_account_outbox_read" in producer and "ObservedOutboxRead" in producer
    finally:
        store.close()
