"""Exact existing native grammers producer metadata and local HTTP wire ABI."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_native_producer_document_voice_video_metadata(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:123"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        service=UserIOService(store,None,None); entry={"user_id":user,"account_ref":account}
        attachments=[
            {"kind":"document","content_type":"text/plain","filename":"fixture.txt","size":42,"provider_media_id":"document:123"},
            {"kind":"voice","content_type":"audio/ogg","filename":"telegram-file","size":43,"provider_media_id":"document:124"},
            {"kind":"video","content_type":"video/mp4","filename":"fixture.mp4","size":44,"provider_media_id":"document:125"},
            {"kind":"telegram_media"},
        ]
        for n,attachment in enumerate(attachments,31):
            payload={"route_id":"telegram","account_id":account,"message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":f"{account}|88:{n}","sender":"88","peer_id":"88","body":"","direction":"incoming","received_at":1730000000.0,"attachments":[attachment]}}
            first=ingest(service,entry,payload,1730000000.0)
            assert first["accepted"] is True and first["draft"] is None
            assert ingest(service,entry,payload,1730000001.0)["accepted"] is False
        rows=[tuple(r) for r in store._connection.execute("SELECT kind,content_type,filename,size,provider_media_id FROM message_attachments ORDER BY message_id")]
        assert rows==[("document","text/plain","fixture.txt",42,"document:123"),("voice","audio/ogg","telegram-file",43,"document:124"),("video","video/mp4","fixture.mp4",44,"document:125"),("telegram_media","application/octet-stream","attachment-0",None,None)]
        producer=(ROOT/"connectors/telegram-grammers/src/incoming.rs").read_text()
        assert 'if value.voice {"voice"} else if value.video {"video"} else {"document"}' in producer
        raw=(ROOT/"rust/userio-read-store/src/raw_http_head.rs").read_text()
        wire=(ROOT/"rust/userio-read-store/src/raw_http_head_wire.rs").read_text()
        assert "host != Some(expected_host)" in wire and "Ok(local.to_string())" in raw
        assert "Host: {target}" in producer and "Host: localhost" not in producer
        receiver=(ROOT/"rust/userio-core/src/telegram_passive_projection.rs").read_text()
        assert all('"'+kind+'"' in receiver for kind in ("document","voice","video","telegram_media"))
    finally:
        store.close()
