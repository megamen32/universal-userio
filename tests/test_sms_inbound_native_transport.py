"""Actual SMS ingress uses native fixed GET for its registered read scope."""
import pytest
import universal_userio.rust_core_binding as binding
from universal_userio.channels.sms_gateway import AndroidSmsGatewayClient
from universal_userio.sms_ingress import poll_once

STAMP="2026-01-01T12:00:00Z"
def row(mid, device=""):
    return {"id":mid,"from":"+15550000001","body":"fictional message",
            "receivedAt":STAMP,"device_id":device}

class Sink:
    def __init__(self):
        self.sent=[]
    def accounts(self):
        return [
            {"id":"sms:fixture-device","provider":"sms","enabled":True,"transport":"apk","capabilities":["read"]},
            {"id":"sms:disabled","provider":"sms","enabled":False,"transport":"apk","capabilities":["read"]},
            {"id":"sms:no-read","provider":"sms","enabled":True,"transport":"apk","capabilities":[]},
        ]
    def send_message(self,**message):
        self.sent.append(message)

def gateway(monkeypatch,reader):
    evaluator=lambda *a:pytest.fail("projection duplicated after native transport")
    monkeypatch.setattr(binding,"configured_read_evaluator",lambda:evaluator)
    monkeypatch.setattr(binding,"native_sms_inbound_reader_for",
                        lambda selected:reader if selected is evaluator else None,raising=False)
    return AndroidSmsGatewayClient("http://fixture.invalid/gateway","synthetic-token")

def test_actual_ingress_uses_one_native_get_for_each_existing_read_scope(monkeypatch):
    reads=[]
    def read(base,token,device):
        reads.append((base,token,device))
        if not device:
            return [row("account"),{**row("bad"),"receivedAt":"not-date"}]
        return [row("device",device),row("foreign","other"),{**row("invalid",device),"body":""}]
    client=gateway(monkeypatch,read)
    monkeypatch.setattr(client,"_request",lambda *a,**k:pytest.fail("legacy HTTP effect called"))
    sink=Sink()
    assert poll_once(sink,client)==2
    assert reads==[("http://fixture.invalid/gateway","synthetic-token",""),
                   ("http://fixture.invalid/gateway","synthetic-token","fixture-device")]
    assert [(item["account_id"],item["message_id"]) for item in sink.sent]==[
        ("sms","account"),("sms:fixture-device","device")]
    assert all(item["received_at"]==1767268800 for item in sink.sent)

def test_failed_native_get_neither_delivers_nor_retries_python(monkeypatch):
    calls=[]
    def read(*scope):
        calls.append(scope)
        raise RuntimeError("opaque")
    client=gateway(monkeypatch,read)
    monkeypatch.setattr(client,"_request",lambda *a,**k:pytest.fail("fallback HTTP effect"))
    sink=Sink()
    with pytest.raises(RuntimeError,match="native SMS inbound unavailable"):
        poll_once(sink,client)
    assert len(calls)==1 and sink.sent==[]

def test_malformed_native_page_is_not_successful_empty_or_imported(monkeypatch):
    for result in (None,{"messages":[]},[{}]):
        client=gateway(monkeypatch,lambda *a:result)
        monkeypatch.setattr(client,"_request",lambda *a,**k:pytest.fail("fallback HTTP effect"))
        if result==[{}]:
            assert client.inbound()==[]
        else:
            with pytest.raises(RuntimeError,match="invalid inbound"):
                client.inbound()

def test_explicit_rollback_uses_existing_exact_get(monkeypatch):
    client=AndroidSmsGatewayClient("http://fixture.invalid/gateway","synthetic-token",projection_evaluator=None)
    calls=[]
    def request(method,path):
        calls.append((method,path))
        return {"messages":[row("device","fixture/device")]}
    monkeypatch.setattr(client,"_request",request)
    assert client.inbound(device_id="fixture/device")[0].message_id=="device"
    assert calls==[("GET","/v1/inbound?device_id=fixture%2Fdevice")]
