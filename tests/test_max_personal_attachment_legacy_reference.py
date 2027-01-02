"""Actual MAX legacy envelope and inbox normalization contract, synthetic only."""
import json
from pathlib import Path
from universal_userio.max_ingress import message_envelope
from universal_userio.adapters import inbox_message_from_envelope

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-max-adapter/tests/fixtures/max_personal_attachment_legacy.json"

def test_legacy_max_attachment_display_id_precedence_and_no_tokens():
    case=json.loads(FIXTURE.read_text())
    for raw, expected in zip(case["raw_rows"],case["expected"]):
        env=message_envelope(raw,chat_id=str(case["peer"]),own_id="77",kind="group")
        message=inbox_message_from_envelope(env,received_at=5.0)
        assert len(message.attachments)==len(expected)
        for i,(att,want) in enumerate(zip(message.attachments,expected)):
            assert att["idx"]==i
            assert att["provider_ref"]=={"chat_id":"-9","message_id":str(raw["id"])}
            assert {"kind":att["kind"],"filename":att.get("filename") or None,
                    "content_type":att.get("content_type") or None,"size":att.get("size"),
                    "attachment_id":str(att["attachment_id"]) if att.get("attachment_id") else None,
                    "src":att.get("src")}==want
            assert "token" not in att and "fictional-token" not in str(att)
        assert message.body==raw["text"]


def test_legacy_actual_personal_poll_persists_attachment_only_page(tmp_path, monkeypatch):
    from universal_userio import max_accounts as ac
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    case=json.loads(FIXTURE.read_text())
    store=SQLiteUserIOStore(tmp_path/"fictional-max-attachment.db")
    try:
        user=store.default_user_id
        store.register_account(account_id="max:77",provider="max",display_name="fixture",can_read=True,can_reply=True,credential_ref="connector:aaaaaaaabbbbbbbbcccccccc",user_id=user)
        store.set_user_preference("max-personal:max:77:-9",case["prior"],user_id=user)
        service=UserIOService(store,object(),object())
        class Client:
            def connect(self): return {"profile":{"contact":{"id":77}}}
            def chats(self,*,count): return [case["chat"]]
            def history(self,peer,*,backward,before=None): return case["raw_rows"]
            def close(self): pass
        monkeypatch.setattr(ac,"native_client",lambda *_:Client())
        ac.poll_personal_max(service,{"user_id":user,"account_id":"max:77","max_user_id":"77","token":"fictional-token","device_id":"fictional-device"})
        rows=store._connection.execute("SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref FROM message_attachments WHERE user_id=? AND source='max' AND message_id='max:77|-9:22' ORDER BY idx",(user,)).fetchall()
        expected=[(idx,att["kind"],att["content_type"] or "application/octet-stream",att["filename"] or f"attachment-{idx}",att["size"],att["src"],att["attachment_id"],"{'chat_id': '-9', 'message_id': '22'}") for idx,att in enumerate(case["expected"][0])]
        assert [tuple(row) for row in rows]==expected
        assert store._connection.execute("SELECT body FROM messages WHERE message_id='max:77|-9:22'").fetchone()[0]==""
        assert store._connection.execute("SELECT COUNT(*) FROM message_attachments WHERE message_id='max:77|-9:23'").fetchone()[0]==0
        assert store.user_preference("max-personal:max:77:-9",user_id=user)=="3000"
    finally:
        store.close()
