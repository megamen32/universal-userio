"""Existing registered Matrix reply uses one selected native text-send effect."""
import hashlib
from types import SimpleNamespace
import pytest
import universal_userio.rust_core_binding as binding
import universal_userio.account_connections as connections
import universal_userio.channels.matrix as matrix
from universal_userio.matrix_connector import MatrixStoredConnector

OWNER, ACCOUNT, ROOM = "fixture-user","matrix:fixture-account","!fixture:host"
DRAFT = "fixture-draft"
TXN = "userio-"+hashlib.sha256(DRAFT.encode()).hexdigest()[:32]
BASE = "https://fixture.invalid/matrix"
BODY = "fictional draft"
REQUEST = {"version":1,"request_id":DRAFT+":2","account_ref":ACCOUNT,
           "operation":"reply","input":{"kind":"draft","conversation_id":"fixture-chat",
               "peer_ref":ROOM,"text":BODY,"reply_to":None,"attachments":[]}}
OBS = {"room_id":ROOM,"transaction_id":TXN,"status":"sent","event_id":"$fixture-event"}

def execute(monkeypatch,reader,*,foreign=False,allow=True,request=REQUEST):
    trace=[]
    class Secrets:
        def load(self,ref,**scope):
            trace.append((ref,scope))
            return {"account_id":ACCOUNT if not foreign else "other","user_id":OWNER,
                "homeserver":BASE,"access_token":"synthetic"}
    monkeypatch.setattr(connections,"ConnectorSecrets",Secrets)
    monkeypatch.setattr(binding,"native_matrix_text_sender_for",lambda selected:reader,raising=False)
    monkeypatch.setattr(matrix,"_matrix_open",lambda *a,**k:pytest.fail("Python Matrix HTTP send effect called"))
    store=SimpleNamespace(
        _core_read_evaluator=None,
        conversation=lambda *a,**k:{"account_ref":ACCOUNT,"peer_id":ROOM,"source":ACCOUNT},
        accounts=lambda **k:[{"id":ACCOUNT,"provider":"matrix","enabled":True,
                              "capabilities":["reply"] if allow else [],
                              "credential_ref":"connector:fixture"}])
    connector=MatrixStoredConnector(store,None,OWNER,ACCOUNT,"matrix",None)
    return connector.execute(request),trace

def test_actual_registered_reply_native_transaction_and_receipt(monkeypatch):
    calls=[]
    def send(*scope):
        calls.append(scope)
        return OBS
    result,trace=execute(monkeypatch,send)
    assert result=={"version":1,"request_id":DRAFT+":2","ok":True,
                    "result":{"status":"sent","peer_ref":ROOM,"message_ref":"matrix:$fixture-event"}}
    assert calls==[(BASE,"synthetic",ROOM,TXN,BODY)]
    assert trace==[("connector:fixture",{"user_id":OWNER,"provider":"matrix"})]

@pytest.mark.parametrize("observation,definite",[
    ({**OBS,"status":"not_submitted","event_id":None},True),
    ({**OBS,"status":"unknown","event_id":None},False),
    ({**OBS,"room_id":"foreign"},False),
    ({**OBS,"transaction_id":"foreign"},False),
    ({**OBS,"event_id":"invalid"},False),
    ({**OBS,"status":"not_submitted"},False),
    (None,False),
    (RuntimeError("opaque"),False),
])
def test_native_send_refusal_and_unknown_never_fall_back_or_repeat(monkeypatch,observation,definite):
    calls=[]
    def send(*scope):
        calls.append(scope)
        if isinstance(observation,Exception):raise observation
        return observation
    result,trace=execute(monkeypatch,send)
    assert not result["ok"] and len(calls)==1 and len(trace)==1
    assert result["error"]==({"code":"forbidden","effect":"none"} if definite else {"code":"unknown"})

def test_foreign_vault_or_disabled_reply_refuses_before_native_effect(monkeypatch):
    send=lambda *a:pytest.fail("unauthorized native send")
    for args in ({"foreign":True},{"allow":False}):
        result,trace=execute(monkeypatch,send,**args)
        assert not result["ok"]
        assert result["error"]["effect"]=="none"
        if not args.get("allow",True):assert not trace
