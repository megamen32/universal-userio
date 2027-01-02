"""Configured SMS original readback selects one fixed Rust HTTP effect."""
import hashlib
import pytest
import universal_userio.rust_core_binding as binding
from universal_userio.runtime import build_service

SCOPE={"to":"+15550000001","body":" fiction only ","idempotency_key":"fixture-draft",
       "device_id":"fixture/device"}
RECIPIENT=hashlib.sha256(SCOPE["to"].encode()).hexdigest()
BODY=hashlib.sha256(SCOPE["body"].strip().encode()).hexdigest()
ROW={"id":"fixture-receipt","status":"sent","device_id":SCOPE["device_id"],
     "evidence":"android_sms_sent_callback"}


def configured(tmp_path, monkeypatch, reader):
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator",lambda **_:object())
    monkeypatch.setattr(binding,"native_sms_original_status_reader_for",
                        lambda selected: reader,raising=False)
    return build_service({"USERIO_DB_PATH":str(tmp_path/"fixture.sqlite3"),
        "USERIO_OWNER_SEED_FILE":str(tmp_path/"missing"),
        "USERIO_AI_ENDPOINT":"http://fixture.invalid","USERIO_AI_TOKEN":"synthetic",
        "USERIO_AI_MODEL":"fixture","USERIO_SMS_GATEWAY_URL":"http://fixture.invalid/gateway",
        "USERIO_SMS_GATEWAY_TOKEN":"synthetic-token"})


def test_configured_existing_original_get_passes_only_exact_hashes_and_scope(tmp_path,monkeypatch):
    native=[]
    def read(base,token,recipient_hash,body_hash,key,device_id):
        native.append((base,token,recipient_hash,body_hash,key,device_id))
        return ROW
    service=configured(tmp_path,monkeypatch,read)
    monkeypatch.setattr(service.sms_gateway,"_request",lambda *a,**k:pytest.fail("Python transport called"))
    assert service.sms_gateway.original_send_status(**SCOPE)==ROW
    assert native==[("http://fixture.invalid/gateway","synthetic-token",RECIPIENT,BODY,
                     SCOPE["idempotency_key"],SCOPE["device_id"])]
    assert SCOPE["to"] not in native[0] and SCOPE["body"] not in native[0]
    assert service.sms_gateway.original_send_status(**{**SCOPE,"device_id":""})==ROW
    assert native[-1][-1]==""


def test_native_absence_foreign_error_never_reissues_get_or_send(tmp_path,monkeypatch):
    answers=[None,{**ROW,"device_id":"foreign"},{**ROW,"status":"made-up"},RuntimeError("opaque")]
    calls=[]
    def read(*scope):
        calls.append(scope)
        answer=answers.pop(0)
        if isinstance(answer,Exception): raise answer
        return answer
    service=configured(tmp_path,monkeypatch,read)
    monkeypatch.setattr(service.sms_gateway,"_request",lambda *a,**k:pytest.fail("Python fallback"))
    assert service.sms_gateway.original_send_status(**SCOPE) is None
    with pytest.raises(RuntimeError,match="foreign device"):
        service.sms_gateway.original_send_status(**SCOPE)
    with pytest.raises(RuntimeError,match="unrecognized"):
        service.sms_gateway.original_send_status(**SCOPE)
    with pytest.raises(RuntimeError,match="native SMS original journal unavailable"):
        service.sms_gateway.original_send_status(**SCOPE)
    with pytest.raises(ValueError):
        service.sms_gateway.original_send_status(**{**SCOPE,"idempotency_key":""})
    assert len(calls)==4


def test_explicit_rollback_preserves_legacy_route_and_key(tmp_path,monkeypatch):
    service=configured(tmp_path,monkeypatch,None)
    calls=[]
    def request(method,path,**kwargs):
        calls.append((method,path,kwargs))
        return ROW
    monkeypatch.setattr(service.sms_gateway,"_request",request)
    assert service.sms_gateway.original_send_status(**SCOPE)==ROW
    assert calls==[("GET","/v1/original-send?recipient_sha256="+RECIPIENT+
                   "&body_sha256="+BODY+"&device_id=fixture%2Fdevice",
                   {"idempotency_key":SCOPE["idempotency_key"]})]
