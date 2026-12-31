"""Existing approved SMS reply uses one configured native POST effect."""
from types import SimpleNamespace
import pytest
import universal_userio.rust_core_binding as binding
from universal_userio.runtime import build_service
from universal_userio.sms_reply_connector import SMSReplyConnector

BASE="http://fixture.invalid/gateway"
TOKEN="synthetic-token"
TO="+15550000001"
BODY=" fiction only "
DRAFT="fixture-draft"
DEVICE="fixture/device"
ACCOUNT="sms:fixture-device"
ROW={"id":"fixture-receipt","status":"queued_for_device","idempotency_key":DRAFT,"device_id":DEVICE}
REQ={"version":1,"request_id":DRAFT+":2","account_ref":ACCOUNT,
     "operation":"reply","input":{"kind":"draft","conversation_id":"fixture-chat","peer_ref":TO,
         "text":BODY,"reply_to":None,"attachments":[]}}

def configured(tmp_path,monkeypatch,sender):
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator",lambda **_:object())
    monkeypatch.setattr(binding,"native_sms_text_sender_for",lambda selected:sender,raising=False)
    return build_service({"USERIO_DB_PATH":str(tmp_path/"fixture.sqlite3"),
        "USERIO_OWNER_SEED_FILE":str(tmp_path/"missing"),
        "USERIO_AI_ENDPOINT":"http://fixture.invalid","USERIO_AI_TOKEN":"synthetic",
        "USERIO_AI_MODEL":"fixture","USERIO_SMS_GATEWAY_URL":BASE,"USERIO_SMS_GATEWAY_TOKEN":TOKEN})

def connector(service,*,generation=2,status="sending",allowed=True,foreign=False):
    owner=service.sms_user_id if not foreign else "not-owner"
    store=SimpleNamespace(
        conversation=lambda *a,**k:{"id":"fixture-chat","source":"sms","account_ref":ACCOUNT,"sender":TO,"peer_id":TO},
        accounts=lambda **k:[{"id":ACCOUNT,"provider":"sms","enabled":True,
                              "capabilities":["reply"] if allowed else [],"credential_ref":"sms-agent:"+DEVICE}],
        draft=lambda *a,**k:SimpleNamespace(id=DRAFT,conversation_id="fixture-chat",body=BODY,status=status),
        draft_delivery_state=lambda *a,**k:{"generation":generation})
    return SMSReplyConnector(store,service,owner,ACCOUNT)

def test_actual_configured_gateway_approved_draft_native_post_once(tmp_path,monkeypatch):
    calls=[]
    def send(*scope):
        calls.append(scope)
        return ROW
    service=configured(tmp_path,monkeypatch,send)
    monkeypatch.setattr(service.sms_gateway,"_request",lambda *a,**k:pytest.fail("Python gateway send called"))
    result=connector(service).execute(REQ)
    assert result=={"version":1,"request_id":DRAFT+":2","ok":True,
                    "result":{"status":"sent","peer_ref":TO,"message_ref":"fixture-receipt"}}
    assert calls==[(BASE,TOKEN,TO,BODY,DRAFT,DEVICE)]

@pytest.mark.parametrize("row",[None,{**ROW,"device_id":"foreign"},{**ROW,"idempotency_key":"other"},
    {**ROW,"status":"sending"},{**ROW,"id":""},{**ROW,"id":3},RuntimeError("opaque")])
def test_bad_native_result_never_claims_sent_or_repeats(tmp_path,monkeypatch,row):
    calls=[]
    def send(*scope):
        calls.append(scope)
        if isinstance(row,Exception):raise row
        return row
    service=configured(tmp_path,monkeypatch,send)
    monkeypatch.setattr(service.sms_gateway,"_request",lambda *a,**k:pytest.fail("Python retry"))
    result=connector(service).execute(REQ)
    assert result=={"version":1,"request_id":DRAFT+":2","ok":False,"error":{"code":"unknown"}}
    assert len(calls)==1

def test_disabled_foreign_stale_or_unsent_draft_never_calls_native(tmp_path,monkeypatch):
    service=configured(tmp_path,monkeypatch,lambda *a:pytest.fail("unadmitted native send"))
    monkeypatch.setattr(service.sms_gateway,"_request",lambda *a,**k:pytest.fail("unadmitted Python send"))
    for args in ({"generation":3},{"status":"prepared"},{"allowed":False},{"foreign":True}):
        result=connector(service,**args).execute(REQ)
        assert not result["ok"] and result["error"]["effect"]=="none"

def test_explicit_rollback_preserves_exact_payload_and_original_key(tmp_path,monkeypatch):
    service=configured(tmp_path,monkeypatch,None)
    calls=[]
    def send(method,path,payload,**kwargs):
        calls.append((method,path,payload,kwargs))
        return ROW
    monkeypatch.setattr(service.sms_gateway,"_request",send)
    assert connector(service).execute(REQ)["ok"]
    assert calls==[("POST","/v1/messages",{"to":TO,"body":BODY,"device_id":DEVICE},
                    {"idempotency_key":DRAFT})]
