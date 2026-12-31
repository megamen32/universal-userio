"""Actual ordinary passive Telegram photo/document metadata, not media retrieval."""
from pathlib import Path
from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
ROOT=Path(__file__).resolve().parents[1]
def test_actual_passive_attachment_ordinal_defaults_and_replay(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id; account="telegram:fixture"
        store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
        service=UserIOService(store,None,None); entry={"user_id":user,"account_ref":account}
        mid=account+"|88:31"
        payload={"route_id":"telegram","account_id":account,"message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":mid,"sender":"88","peer_id":"88","body":"","direction":"incoming","attachments":[{"kind":"photo","content_type":"image/jpeg","provider_media_id":"photo:123"},None,{"kind":"doc","filename":"fixture.txt","size":"42","provider_media_id":"document:-456"}]}}
        first=ingest(service,entry,payload,1730000000.0)
        assert first["accepted"] is True and first["draft"] is None
        def rows():
            return [tuple(r) for r in store._connection.execute("SELECT idx,kind,content_type,filename,size,provider_media_id FROM message_attachments ORDER BY idx")]
        assert rows()==[(0,"photo","image/jpeg","attachment-0",None,"photo:123"),(2,"doc","application/octet-stream","fixture.txt",42,"document:-456")]
        assert ingest(service,entry,payload,1730000001.0)["accepted"] is False
        payload["message"]["attachments"]=[{"kind":"photo","content_type":"image/jpeg","filename":"updated.jpg","provider_media_id":"photo:123"}]
        assert ingest(service,entry,payload,1730000002.0)["accepted"] is False
        assert rows()==[(0,"photo","image/jpeg","updated.jpg",None,"photo:123"),(2,"doc","application/octet-stream","fixture.txt",42,"document:-456")]
        assert store._connection.execute("SELECT COUNT(*) FROM workspace_events").fetchone()[0]==0
        import pytest
        with pytest.raises(PermissionError):
            ingest(service,entry,{**payload,"account_id":"telegram:foreign"},1730000003.0)
        assert len(rows())==2
        core=(ROOT/"rust/userio-core/src/telegram_passive_projection.rs").read_text()
        storage=(ROOT/"rust/userio-read-store/src/configured_telegram_passive_ingress.rs").read_text()
        assert "PassiveTelegramAttachment" in core and "stage_passive_attachments" in storage
    finally:
        store.close()
