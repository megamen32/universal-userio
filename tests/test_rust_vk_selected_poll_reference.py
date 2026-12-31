"""Actual legacy VK personal registered read form, synthetic response only."""
from pathlib import Path
from urllib.parse import parse_qs
from universal_userio.channels.vk_personal import VKPersonalReader
ROOT=Path(__file__).resolve().parents[1]
def test_actual_vk_personal_dialog_and_history_wire(monkeypatch):
    import json
    from universal_userio.channels import vk_personal
    observed=[]
    class Response:
        def __enter__(self):return self
        def __exit__(self,*args):pass
        def read(self,*args):return json.dumps({"response":{"count":1,"items":[{"conversation":{"peer":{"id":42,"type":"user"}},"last_message":{"id":31}}]}}).encode()
    def opener(request,timeout):
        observed.append((request.full_url,parse_qs(request.data.decode()),timeout))
        return Response()
    monkeypatch.setattr(vk_personal.time,"sleep",lambda _duration:None)
    r=VKPersonalReader("synthetic +/token",opener=opener)
    assert r.conversations(offset=40,count=40)["count"]==1
    assert len(r.history(42,count=40,offset=0))==1
    assert observed[0]==("https://api.vk.ru/method/messages.getConversations",{"access_token":["synthetic +/token"],"v":["5.199"],"offset":["40"],"count":["40"],"extended":["1"]},12)
    assert observed[1]==("https://api.vk.ru/method/messages.getHistory",{"access_token":["synthetic +/token"],"v":["5.199"],"peer_id":["42"],"count":["40"],"offset":["0"]},12)
    transport=(ROOT/"rust/userio-provider-http/src/vk_history.rs").read_text()
    scope=(ROOT/"rust/userio-read-store/src/configured_connected_poll_source.rs").read_text()
    assert "read_conversations" in transport and "SelectedVkSlot" in scope
    binding=ROOT/"rust/userio-read-store/src/configured_vk_personal_source.rs"
    assert binding.is_file() and "ProtectedVault" in binding.read_text()

# This is the interactive Messenger.history cursor, not the durable poll cursor.
def test_actual_vk_messenger_legacy_personal_history_cursor(monkeypatch):
    import base64
    import json
    import pytest
    from universal_userio.messenger_vk import VKMessengerProvider
    fixtures = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/vk_personal_history_cursor.json").read_text())
    for case in fixtures["cases"]:
        scope = case["scope"]
        called = []
        class Reader:
            def identity(self):
                return 42
            def history(self, peer, *, count, offset):
                called.append((peer, count, offset))
                return [{"id":1000-i, "conversation_message_id":1000-i, "peer_id":peer,
                         "from_id":42, "out":1, "date":1760000000, "text":"fixture"}
                        for i in range(case["row_count"])]
        provider = VKMessengerProvider(None, scope["account_ref"], "fixture-owner")
        monkeypatch.setattr(provider, "_client", lambda peer, **kw: (Reader(), 42))
        if not case["valid"]:
            with pytest.raises(ValueError, match="invalid VK cursor"):
                provider.history(peer_id=scope["peer_id"], conversation_id=scope["conversation_id"],
                                 limit=case["limit"], cursor=case["cursor"])
            assert not called
            continue
        result = provider.history(peer_id=scope["peer_id"], conversation_id=scope["conversation_id"],
                                  limit=case["limit"], cursor=case["cursor"])
        assert called == [(int(scope["peer_id"]), case["provider_count"], case["offset"])]
        assert result["next_cursor"] == case["next_cursor"]
        take = min(case["limit"], 99, case["row_count"])
        assert [m["source"]["provider_message_id"] for m in result["messages"]] == [
            str(1000-i) for i in reversed(range(take))]
        assert (result["partial"], result["more_stored"], result["page_limit"]) == (True, False, min(case["limit"],99))
        if result["next_cursor"]:
            assert json.loads(base64.urlsafe_b64decode(result["next_cursor"])) == dict(
                scope, offset=case["offset"]+result["page_limit"])

def test_actual_vk_messenger_legacy_personal_history_projection(monkeypatch):
    import json
    import pytest
    from universal_userio.messenger_vk import VKMessengerProvider
    fixture = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/vk_personal_history_projection.json").read_text())
    for case in fixture["cases"]:
        scope = case["scope"]
        class Reader:
            def identity(self):
                return 42
            def history(self, peer, *, count, offset):
                assert (peer, count, offset) == (int(scope["peer_id"]), min(case["limit"],99)+1, 0)
                return case["rows"]
        provider = VKMessengerProvider(None, scope["account_ref"], "fixture-owner")
        monkeypatch.setattr(provider, "_client", lambda peer, **kw: (Reader(),42))
        call = lambda: provider.history(peer_id=scope["peer_id"], conversation_id=scope["conversation_id"], limit=case["limit"])
        if case["valid"]:
            assert call() == case["expected"], case["name"]
        else:
            with pytest.raises(ValueError):
                call()

def test_actual_vk_document_metadata_mime_reference():
    import json
    from universal_userio.channels.vk_personal import vk_native_attachments
    fixture = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/vk_personal_document_mime.json").read_text())
    for case in fixture["cases"]:
        row = {"attachments":[{"type":"doc","doc":{"owner_id":111,"id":5,"title":case["title"],
          "url":"https://fixture.vk.com/file","size":12}}]}
        observed = vk_native_attachments(row)[0]
        if case["accepted"]:
            assert (observed["content_type"],observed["filename"]) == (case["legacy_mime"],case["legacy_filename"]), case["name"]
        else:
            assert observed["filename"] == case["legacy_filename"], case["name"]
            # The legacy registry can vary; explicitly unadmitted variants never determine a native MIME.
