"""Original Matrix receipt uses the existing vault-bound native timeline GET."""
import hashlib
from types import SimpleNamespace
import pytest
import universal_userio.rust_core_binding as binding
import universal_userio.account_connections as connections
import universal_userio.channels.matrix as matrix
from universal_userio.provider_readback import original_provider_receipt

USER, ACCOUNT, ROOM = "fixture-user","matrix:fixture-account","!fixture:host"
DRAFT=SimpleNamespace(id="fixture-draft",body="fictional draft body")
TXN="userio-"+hashlib.sha256(DRAFT.id.encode()).hexdigest()[:32]
EVENT={"type":"m.room.message","sender":"@fixture:host","room_id":ROOM,
       "content":{"msgtype":"m.text","body":DRAFT.body},"unsigned":{"transaction_id":TXN},
       "event_id":"$fixture-event"}
OBS={"sender":"@fixture:host","room_id":ROOM,"transaction_id":TXN,"events":[EVENT]}

def run(monkeypatch,reader,*,foreign=False):
    scopes=[]
    def account(**scope):
        scopes.append(scope)
        return {"provider":"matrix","credential_ref":"connector:fixture"}
    class Secrets:
        def load(self,ref,**scope):
            scopes.append((ref,scope))
            return {"account_id":ACCOUNT if not foreign else "other","user_id":USER,
                "homeserver":"https://fixture.invalid/matrix","access_token":"synthetic"}
    monkeypatch.setattr(connections,"ConnectorSecrets",Secrets)
    monkeypatch.setattr(binding,"native_matrix_original_timeline_reader_for",
                        lambda selected:reader,raising=False)
    monkeypatch.setattr(matrix,"_matrix_open",lambda *a,**k:pytest.fail("Python HTTP effect called"))
    service=SimpleNamespace(contact_starter=SimpleNamespace(account=account),
        _store=SimpleNamespace(_core_read_evaluator=None))
    result=original_provider_receipt(service,DRAFT,
        {"source":ACCOUNT,"account_ref":ACCOUNT,"peer_id":ROOM},user_id=USER)
    return result,scopes

def test_actual_vault_bound_receipt_native_timeline_once_without_raw_draft(monkeypatch):
    calls=[]
    def read(base,token,room,txn,pages):
        calls.append((base,token,room,txn,pages))
        return OBS
    value,scopes=run(monkeypatch,read)
    assert value=="matrix:$fixture-event"
    assert calls==[("https://fixture.invalid/matrix","synthetic",ROOM,TXN,3)]
    assert DRAFT.body not in calls[0]
    assert scopes==[{"user_id":USER,"account_ref":ACCOUNT},
                    ("connector:fixture",{"user_id":USER,"provider":"matrix"})]

@pytest.mark.parametrize("observation",[
    {**OBS,"events":[]},{**OBS,"room_id":"foreign"},{**OBS,"transaction_id":"foreign"},
    {**OBS,"sender":"@foreign:host"},{**OBS,"events":[{**EVENT,"sender":"@foreign:host"}]},
    {**OBS,"events":[{**EVENT,"content":{"msgtype":"m.text","body":"other"}}]},
    {**OBS,"events":[{**EVENT,"content":{**EVENT["content"],"m.relates_to":None}}]},
    {**OBS,"events":[EVENT,{**EVENT,"event_id":"$second"}]},
    None,{**OBS,"events":{}},
])
def test_native_malformed_foreign_ambiguous_never_confirms_or_falls_back(monkeypatch,observation):
    calls=[]
    def read(*scope):
        calls.append(scope)
        return observation
    assert run(monkeypatch,read)[0] is None
    assert len(calls)==1

def test_wrong_vault_binding_refuses_before_native_effect(monkeypatch):
    value,scopes=run(monkeypatch,lambda *a:pytest.fail("foreign vault read"),foreign=True)
    assert value is None and len(scopes)==2

def test_failed_native_transport_does_not_retry_python(monkeypatch):
    def read(*scope):raise RuntimeError("opaque")
    with pytest.raises(RuntimeError,match="native Matrix original timeline unavailable"):
        run(monkeypatch,read)
