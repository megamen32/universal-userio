import json
from pathlib import Path
from universal_userio.channels.max_client import MaxClient
from universal_userio.channels.max_wire import encode
from universal_userio.contracts import ProviderAuthenticationRequiredError

class FakeTransport:
    def __init__(self, fail_mode=""):
        self.sockets=[]; self.sent=[]; self.acks=[]; self.fail_mode=fail_mode
    def connect(self, timeout):
        assert timeout==20
        ws=type("Socket",(),{"connected":True})();self.sockets.append(ws);return ws
    def close(self, ws): ws.connected=False
    def send(self, ws, text):
        frame=json.loads(text); op=frame["opcode"];self.sent.append(encode(frame).hex())
        if op==64 and self.fail_mode=="send": raise OSError("synthetic lost write")
        if op==6: payload={"ready":True}
        elif op==19:
            if self.fail_mode=="auth":
                self.acks.append({"cmd":3,"seq":frame["seq"],"opcode":op,"payload":{"error":"login.token"}});return
            payload={"profile":{"contact":{"id":77}}}
        elif op==49:
            self.acks.extend([
                {"cmd":1,"seq":999,"opcode":op,"payload":{"messages":[{"id":999}]}},
                {"cmd":0,"seq":0,"opcode":128,"payload":{"event":"fixture"}},
                {"cmd":0,"seq":0,"opcode":136,"payload":{"fileId":42}},
            ])
            payload={"messages":[{"id":5,"text":"fixture"}]}
        elif op==64: payload={"chatId":0,"message":{"id":124}}
        elif op==71: payload={"messages":[{"id":124,"sender":77,"text":"fictional"}]}
        else: raise AssertionError(op)
        self.acks.append({"cmd":1,"seq":frame["seq"],"opcode":op,"payload":payload})
    def recv(self, ws, timeout):
        return self.acks.pop(0)
def client(transport):
    c=MaxClient("synthetic-fixture-token","fixture-device",transport=transport)
    c.expected_user_id="77"
    return c
def test_native_session_fixture_matches_existing_python_session():
    success=FakeTransport(); c=client(success)
    assert c.connect()["profile"]["contact"]["id"]==77
    assert c.history(0,backward=200,before=1000)==[{"id":5,"text":"fixture"}]
    assert c.dispatch()=={"event":"fixture"}
    assert list(c._ready_files)==["42"]
    assert c.send(chat_id=0,text="fictional",cid=123456)["message_id"]=="124"
    assert c.get_message(chat_id=0,message_id=124)["sender"]==77
    assert len(success.sockets)==2
    lost=FakeTransport("send"); c=client(lost)
    try: c.send(chat_id=0,text="fictional",cid=123456)
    except OSError: pass
    else: raise AssertionError("lost write")
    assert len(lost.sockets)==1 and len(lost.sent)==3
    auth=FakeTransport("auth"); c=client(auth)
    try: c.connect()
    except ProviderAuthenticationRequiredError: pass
    else: raise AssertionError("auth refusal")
    assert c.authentication_required is True and not c.connected()
    assert len(auth.sent)==2
    values={"success":success.sent,"lost":lost.sent,"auth":auth.sent}
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-max-adapter/tests/fixtures/max_session_legacy_wire.json"
    assert json.loads(fixture.read_text()) == values
