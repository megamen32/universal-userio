import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio.channels.max_client import MaxClient
from universal_userio.channels.max_wire import encode
from universal_userio import max_accounts

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-max-adapter/tests/fixtures/max_personal_poll_legacy.json"
def reference(monkeypatch, mode):
    sent=[]; acks=[]; imported=[]; proposed=[]; keys=[]
    class Transport:
        def connect(self,timeout): return SimpleNamespace(connected=True)
        def close(self,ws): ws.connected=False
        def send(self,ws,body):
            frame=json.loads(body); op=frame["opcode"]; p=frame["payload"]
            sent.append(encode(frame).hex())
            if op==6: payload={"ready":True}
            elif op==19: payload={"profile":{"contact":{"id":78 if mode=="foreign" else 77}}}
            elif op==53: payload={"chats":[{"id":9,"type":"DIALOG","title":"fictional"}]}
            elif op==49:
                assert p["chatId"]==9 and p["backward"]==100 and p["forward"]==0
                t=p["from"]
                times={1000:[300,200],199:[100,150]}.get(t,[])
                if mode=="initial": assert t==1000
                if mode=="incomplete" and t!=1000: times=[t]
                payload={"messages":[{"id":v,"sender":88,"text":"fixture","time":v} for v in times]}
            else: raise AssertionError(op)
            acks.append({"cmd":1,"seq":frame["seq"],"opcode":op,"payload":payload})
        def recv(self,ws,timeout): return acks.pop(0)
    class Store:
        def user_preference(self,key,*,user_id):
            keys.append([user_id,key]); assert user_id=="fixture-owner"
            return None if mode=="initial" else "100"
        def message(self,key,*,source,user_id):
            assert source=="max" and user_id=="fixture-owner"
            return None
        def set_user_preference(self,key,value,*,user_id):
            proposed.append([user_id,key,value])
    def receive(message,*,route_id,user_id,account_ref):
        assert (route_id,user_id,account_ref)==("max","fixture-owner","max:77")
        imported.append(message.message_id)
    monkeypatch.setattr(max_accounts,"native_client",lambda *_:MaxClient("synthetic-fixture-token","fixture-device",transport=Transport()))
    monkeypatch.setattr(max_accounts.time,"time",lambda:1.0)
    monkeypatch.setattr(max_accounts.time,"monotonic",lambda:0.0)
    error=None
    try:
        max_accounts.poll_personal_max(SimpleNamespace(_store=Store(),receive=receive),{"user_id":"fixture-owner","account_id":"max:77","max_user_id":"77","token":"synthetic-fixture-token","device_id":"fixture-device"})
    except ValueError as exc:
        error=str(exc)
    return {"frames":sent,"ordered":[int(v.rsplit(":",1)[1]) for v in imported],"candidate":int(proposed[0][2]) if proposed else None,"keys":keys,"error":error}

def test_legacy_actual_personal_poll_wire(monkeypatch):
    cases={mode:reference(monkeypatch,mode) for mode in ("initial","catchup","incomplete","foreign")}
    assert cases==json.loads(FIXTURE.read_text())
