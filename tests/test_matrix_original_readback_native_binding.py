"""Original Matrix timeline receipt through existing account-bound caller."""
import hashlib
import io
import json
from types import SimpleNamespace
import pytest
import universal_userio.account_connections as connections
import universal_userio.channels.matrix as matrix
from universal_userio.provider_readback import original_provider_receipt

USER, ACCOUNT, ROOM = "fixture-user", "matrix:fixture-account", "!fixture:host"
DRAFT = SimpleNamespace(id="fixture-draft", body="fictional draft body")
TXN = "userio-" + hashlib.sha256(DRAFT.id.encode()).hexdigest()[:32]
EVENT = {"type":"m.room.message","sender":"@fixture:host","room_id":ROOM,
         "content":{"msgtype":"m.text","body":DRAFT.body},
         "unsigned":{"transaction_id":TXN},"event_id":"$fixture-event"}

def invoke(monkeypatch, rows, *, result=None, selected=True, foreign=False):
    reads, native, scoped = [], [], []
    def account(**scope):
        scoped.append(scope)
        return {"provider":"matrix","credential_ref":"connector:fixture"}
    class Secrets:
        def load(self, reference, **scope):
            scoped.append((reference,scope))
            return {"account_id":ACCOUNT if not foreign else "other",
                    "user_id":USER,"homeserver":"https://fixture",
                    "access_token":"synthetic-bearer"}
    def run(req, timeout):
        reads.append((req.get_method(), req.full_url))
        if req.full_url.endswith("account/whoami"): value={"user_id":"@fixture:host"}
        elif "/sync?" in req.full_url: value={"next_batch":"fixture-cursor"}
        else: value={"chunk":rows}
        return io.BytesIO(json.dumps(value).encode())
    def evaluate(raw):
        request=json.loads(raw)
        op,data=request["operation"],request["input"]
        native.append((op,data))
        assert op=="matrix.validate_original_readback"
        valid=(data["event_type"]=="m.room.message" and data["msgtype"]=="m.text"
            and data["sender_matches"] is True and data["room_matches"] is True
            and data["body_sha256"]==data["expected_body_sha256"]
            and data["transaction_sha256"]==data["expected_transaction_sha256"]
            and data["relation_absent"] is True and isinstance(data["event_id"],str)
            and data["event_id"].startswith("$"))
        answer={"event_id":data["event_id"] if valid else None} if result is None else result
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,"result":answer}).encode()
    monkeypatch.setattr(connections,"ConnectorSecrets",Secrets)
    monkeypatch.setattr(matrix,"_matrix_open",run)
    service=SimpleNamespace(contact_starter=SimpleNamespace(account=account),
        _store=SimpleNamespace(_core_read_evaluator=evaluate if selected else None))
    value=original_provider_receipt(service,DRAFT,{"source":ACCOUNT,"account_ref":ACCOUNT,
                                    "peer_id":ROOM},user_id=USER)
    return value, reads, native, scoped

def test_selected_existing_account_get_receipt(monkeypatch):
    value,reads,native,scope=invoke(monkeypatch,[EVENT])
    assert value=="matrix:$fixture-event" and len(reads)==3
    assert {method for method,url in reads}=={"GET"}
    assert scope==[{"user_id":USER,"account_ref":ACCOUNT},
                    ("connector:fixture",{"user_id":USER,"provider":"matrix"})]
    assert len(native)==1
    assert set(native[0][1])=={"event_type","msgtype","sender_matches","room_matches",
        "body_sha256","expected_body_sha256","transaction_sha256","expected_transaction_sha256",
        "relation_absent","event_id"}
    wire=json.dumps(native)
    assert all(value not in wire for value in [DRAFT.body,TXN,"synthetic-bearer",ROOM,"@fixture:host"])
    assert invoke(monkeypatch,[EVENT],selected=False)[0]==value

@pytest.mark.parametrize("event",[
    {**EVENT,"sender":"@foreign:host"}, {**EVENT,"room_id":"!other:host"},
    {**EVENT,"unsigned":{"transaction_id":"other"}},
    {**EVENT,"content":{"msgtype":"m.text","body":"other"}},
    {**EVENT,"content":{**EVENT["content"],"m.relates_to":{"event_id":"$other"}}},
    {**EVENT,"type":"m.room.encrypted"}, {**EVENT,"event_id":"invalid"},
])
def test_foreign_or_nonoriginal_event_remains_unknown(monkeypatch,event):
    value,reads,native,_=invoke(monkeypatch,[event])
    assert value is None and len(reads)==3 and len(native)==1
    assert invoke(monkeypatch,[event],selected=False)[0] is None

def test_ambiguous_or_malformed_native_result_never_proves_original(monkeypatch):
    assert invoke(monkeypatch,[EVENT,{**EVENT,"event_id":"$second"}])[0] is None
    for result in [{"event_id":None},{"event_id":"$invented"},{"event_id":"$fixture-event","extra":True},{}]:
        assert invoke(monkeypatch,[EVENT],result=result)[0] is None
    assert invoke(monkeypatch,[{**EVENT,"sender":"@foreign:host"}],result={"event_id":"$fixture-event"})[0] is None

def test_wrong_vault_binding_refuses_before_read(monkeypatch):
    value,reads,native,scope=invoke(monkeypatch,[EVENT],foreign=True)
    assert value is None and reads==native==[] and len(scope)==2
