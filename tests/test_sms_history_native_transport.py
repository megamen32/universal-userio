"""Actual registered native SMS history poll uses one fixed read and retains cursor custody."""
import json
import pytest
import universal_userio.rust_core_binding as binding
from universal_userio.channels.sms_gateway import AndroidSmsGatewayClient
from universal_userio.sms_ingress import poll_once

ACCOUNT="sms:fixture-native"
ROW={"id":ACCOUNT,"provider":"sms","enabled":True,"transport":"native","capabilities":["read"]}
CURSOR={"after_id":20,"snapshot_id":30,"initialized":True,"pending_ids":[19,18]}
PAGE={"next_after_id":22,"snapshot_id":30,"has_more":True,"pending_ids":[19],
      "messages":[{"id":"sms-native:21","contact_number":"+15550000001","body":"fictional",
                   "direction":"incoming","receivedAt":"2026-01-01T12:00:00Z","provider_read":False},
                  {"id":"sms-native:22","contact_number":"+15550000001","body":"fictional",
                   "direction":"outgoing","receivedAt":"2026-01-01T12:00:01Z","receipt_id":"fixture-receipt"},
                  {"id":"sms-native:23","direction":"draft"}]}

class Sink:
    def __init__(self,accounts=None,fail=False):
        self.rows=[ROW] if accounts is None else accounts
        self.fail=fail
        self.sent=[]
        self.cursors=[]
        self.reads=[]
    def accounts(self):return self.rows
    def cursor(self,key):
        self.reads.append(key)
        return json.dumps(CURSOR)
    def send_message(self,**message):
        if self.fail:raise RuntimeError("sink unavailable")
        self.sent.append(message)
    def set_cursor(self,key,value):
        self.cursors.append((key,json.loads(value)))

def gateway(monkeypatch,reader):
    evaluator=lambda *a:pytest.fail("unrelated pure command")
    monkeypatch.setattr(binding,"configured_read_evaluator",lambda:evaluator)
    monkeypatch.setattr(binding,"native_sms_history_reader_for",
                        lambda selected:reader if selected is evaluator else None,raising=False)
    return AndroidSmsGatewayClient("http://fixture.invalid/gateway","synthetic-token")

def test_actual_native_history_poll_uses_fixed_position_and_existing_delivery_order(monkeypatch):
    reads=[]
    def read(base,token,after,snapshot,pending):
        reads.append((base,token,after,snapshot,pending))
        return {**PAGE,"messages":[dict(row) for row in PAGE["messages"]]}
    client=gateway(monkeypatch,read)
    monkeypatch.setattr(client,"_request",lambda *a,**k:pytest.fail("legacy HTTP effect called"))
    sink=Sink()
    assert poll_once(sink,client)==2
    assert reads==[("http://fixture.invalid/gateway","synthetic-token",20,30,[19,18])]
    assert sink.reads==["sms-native-history:"+ACCOUNT]
    assert [(row["message_id"],row["direction"],row["account_id"]) for row in sink.sent]==[
        ("sms-native:21","incoming",ACCOUNT),("sms-native:22","outgoing",ACCOUNT)]
    assert sink.sent[1]["outbox_receipt"]=="fixture-receipt"
    assert sink.cursors==[("sms-native-history:"+ACCOUNT,{"after_id":22,"snapshot_id":30,
                       "initialized":True,"pending_ids":[19]})]

def test_native_error_malformed_page_and_failed_sink_never_advance_cursor(monkeypatch):
    for answer,fail in [(RuntimeError("opaque"),False),(None,False),
                        ({**PAGE,"pending_ids":[False]},False),
                        ({**PAGE,"next_after_id":19},False),(PAGE,True)]:
        def read(*scope):
            if isinstance(answer,Exception):raise answer
            return {**answer,"messages":[dict(row) for row in answer["messages"]]} if isinstance(answer,dict) else answer
        client=gateway(monkeypatch,read)
        monkeypatch.setattr(client,"_request",lambda *a,**k:pytest.fail("fallback HTTP effect"))
        sink=Sink(fail=fail)
        with pytest.raises(RuntimeError):poll_once(sink,client)
        assert not sink.cursors and not sink.sent

def test_registered_native_without_read_or_ambiguous_never_reads_gateway(monkeypatch):
    for accounts in ([{**ROW,"capabilities":[]}],[ROW,{**ROW,"id":"sms:second"}]):
        client=gateway(monkeypatch,lambda *a:pytest.fail("unadmitted native read"))
        monkeypatch.setattr(client,"_request",lambda *a,**k:pytest.fail("unadmitted gateway read"))
        sink=Sink(accounts=accounts)
        assert poll_once(sink,client)==0
        assert not sink.reads and not sink.sent and not sink.cursors

def test_explicit_rollback_keeps_existing_fixed_history_get(monkeypatch):
    client=AndroidSmsGatewayClient("http://fixture.invalid/gateway","synthetic-token",projection_evaluator=None)
    calls=[]
    def request(method,path,**options):
        calls.append((method,path,options))
        return {**PAGE,"messages":[dict(row) for row in PAGE["messages"]]}
    monkeypatch.setattr(client,"_request",request)
    assert poll_once(Sink(),client)==2
    assert calls==[("GET","/v1/history?after_id=20&snapshot_id=30&limit=100&pending_ids=19%2C18",{"timeout":65})]
