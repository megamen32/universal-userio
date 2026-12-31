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
