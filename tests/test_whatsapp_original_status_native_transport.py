"""Existing configured WhatsApp receipt GET swaps only the native transport."""
import pytest
import universal_userio.rust_core_binding as binding
from universal_userio.channels.whatsapp import WhatsAppBridgeClient
from universal_userio.runtime import build_service

SCOPE={"chat_id":"fixture+/chat","user_id":"fixture owner","account_ref":"whatsapp:fixture:account-1",
       "attempt_id":"draft:2"}
ROW={"chat_id":SCOPE["chat_id"],"account_ref":SCOPE["account_ref"],
     "attempt_id":SCOPE["attempt_id"],"state":"sent","message_id":"fixture-message"}

def configured(tmp_path, monkeypatch, reader):
    monkeypatch.setenv("USERIO_API_TOKEN","synthetic-token")
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator",lambda **_:object())
    monkeypatch.setattr(binding,"native_whatsapp_original_status_reader_for",
                        lambda selected: reader,raising=False)
    return build_service({"USERIO_DB_PATH":str(tmp_path/"fixture.sqlite3"),
        "USERIO_OWNER_SEED_FILE":str(tmp_path/"missing"),
        "USERIO_AI_ENDPOINT":"http://fixture.invalid","USERIO_AI_TOKEN":"synthetic",
        "USERIO_AI_MODEL":"fixture","USERIO_WHATSAPP_BRIDGE_URL":"http://fixture.invalid/bridge"})

def test_configured_existing_journal_get_uses_native_transport_once(tmp_path,monkeypatch):
    native=[]
    def read(base,token,timeout,chat_id,user_id,account_ref,attempt_id):
        native.append((base,token,timeout,chat_id,user_id,account_ref,attempt_id))
        return ROW
    service=configured(tmp_path,monkeypatch,read)
    monkeypatch.setattr(service.whatsapp_outbox,"_request",lambda *a,**k: pytest.fail("Python transport called"))
    assert service.whatsapp_outbox.original_send_status(**SCOPE)==ROW
    assert native==[("http://fixture.invalid/bridge","synthetic-token",30.0,
                      SCOPE["chat_id"],SCOPE["user_id"],SCOPE["account_ref"],SCOPE["attempt_id"])]

def test_native_absence_foreign_error_never_retries_python(tmp_path,monkeypatch):
    answers=[None,{**ROW,"chat_id":"foreign"},RuntimeError("opaque")]
    calls=[]
    def read(*scope):
        calls.append(scope)
        answer=answers.pop(0)
        if isinstance(answer,Exception): raise answer
        return answer
    service=configured(tmp_path,monkeypatch,read)
    monkeypatch.setattr(service.whatsapp_outbox,"_request",lambda *a,**k: pytest.fail("Python replay"))
    assert service.whatsapp_outbox.original_send_status(**SCOPE) is None
    with pytest.raises(RuntimeError,match="identity conflict"):
        service.whatsapp_outbox.original_send_status(**SCOPE)
    with pytest.raises(RuntimeError,match="native WhatsApp original journal unavailable"):
        service.whatsapp_outbox.original_send_status(**SCOPE)
    with pytest.raises(ValueError):
        service.whatsapp_outbox.original_send_status(**{**SCOPE,"account_ref":""})
    assert len(calls)==3

def test_explicit_rollback_uses_existing_fixed_get(tmp_path,monkeypatch):
    service=configured(tmp_path,monkeypatch,None)
    calls=[]
    def request(method,path):
        calls.append((method,path))
        return ROW
    monkeypatch.setattr(service.whatsapp_outbox,"_request",request)
    assert service.whatsapp_outbox.original_send_status(**SCOPE)==ROW
    assert calls==[("GET","/send-attempt?chat_id=fixture%2B%2Fchat&user_id=fixture+owner&account_ref=whatsapp%3Afixture%3Aaccount-1&attempt_id=draft%3A2")]
