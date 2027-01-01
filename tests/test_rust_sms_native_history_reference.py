"""Actual legacy SMS history and poll source, fictional effects only."""
import ast
import json
import urllib.parse
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from typing import Any

ROOT=Path(__file__).resolve().parents[1]
def legacy_functions():
    gateway=ast.parse((ROOT/"src/universal_userio/channels/sms_gateway.py").read_text())
    method=next(n for n in ast.walk(gateway) if isinstance(n,ast.FunctionDef) and n.name=="history")
    poll=next(n for n in ast.walk(ast.parse((ROOT/"src/universal_userio/sms_ingress.py").read_text())) if isinstance(n,ast.FunctionDef) and n.name=="poll_once")
    ns={"Any":Any,"urllib":SimpleNamespace(parse=urllib.parse),"datetime":datetime,"json":json,"UserIOIngressClient":object,"AndroidSmsGatewayClient":object,
        "sms_address":lambda x:x.strip(),"SmsInboundMessage":lambda mid,sender,body,received,**kwargs:SimpleNamespace(message_id=mid,sender=sender,body=body,received_at=received,**kwargs)}
    exec(compile(ast.Module(body=[method,poll],type_ignores=[]),"<legacy>","exec"),ns)
    return ns["history"],ns["poll_once"]

def test_exact_history_request_and_draft_skip_source():
    history,_=legacy_functions()
    calls=[]
    class Gateway:
        _configured_inbound_transport = False
        def _request(self, method, path, timeout):
            calls.append((method,path,timeout))
            return {"messages":[{"id":"sms-native:21","direction":"failed"},{"id":"sms-native:22","direction":"incoming","contact_number":"fixture","body":"","receivedAt":"1970-01-01T00:00:01Z"}],"pending_ids":[21],"next_after_id":22,"snapshot_id":22,"has_more":False}
    result=history(Gateway(),after_id=20,snapshot_id=22,pending_ids=[21,22])
    assert calls==[("GET","/v1/history?after_id=20&snapshot_id=22&limit=100&pending_ids=21%2C22",65)]
    assert [row.message_id for row in result["messages"]]==["sms-native:22"]

def test_legacy_partial_receipt_keeps_exact_cursor_and_pending_recheck():
    _,poll=legacy_functions()
    class Sink:
        value=json.dumps({"after_id":20,"snapshot_id":0,"initialized":True,"pending_ids":[21]})
        fail=True
        def accounts(self):return [{"provider":"sms","enabled":True,"transport":"native","id":"fixture","capabilities":["read"]}]
        def cursor(self,key):return self.value
        def send_message(self,**kw):
            if self.fail and kw["message_id"]=="sms-native:22":raise OSError("fictional failure")
        def set_cursor(self,key,value):self.value=value
    class Gateway:
        def history(self,**kw):
            assert kw["pending_ids"]==[21]
            rows=[SimpleNamespace(message_id="sms-native:"+str(i),sender="fixture",body="",received_at=1,direction="outgoing",provider_read=None,outbox_receipt="") for i in [21,22]]
            return {"messages":rows,"next_after_id":22,"snapshot_id":22,"has_more":False,"pending_ids":[]}
    sink=Sink(); old=sink.value
    try:poll(sink,Gateway())
    except OSError:pass
    else:raise AssertionError("partial failure expected")
    assert sink.value==old
    sink.fail=False
    assert poll(sink,Gateway())==2
    assert json.loads(sink.value)=={"after_id":22,"snapshot_id":0,"initialized":True,"pending_ids":[]}

def test_private_candidate_source_uses_existing_timestamp_and_never_commits():
    source=(ROOT/"rust/userio-core/src/sms_native_history.rs").read_text()
    assert "decode_timestamp(timestamp, timezone)" in source
    assert "page_position(previous.after_id, response)?" in source and "next_after_id < after_id" in source and "previous.initialized || !has_more" in source
    assert "ObservedDeliveryOutcome::Confirmed" in source and "current != &self.previous" in source
    assert "observations.len() != self.messages.len()" in source
    assert "read_to_end(" not in source and "set_cursor(" not in source and ".send_message(" not in source

def test_existing_bound_client_has_fixed_scoped_history_method_and_response_limit():
    source=(ROOT/"rust/userio-provider-http/src/sms_inbound.rs").read_text()
    method=source.split("pub fn read_native_history(",1)[1].split("/// The bound native effect",1)[0]
    assert method.index("self.scope != ExistingInboundScope::GatewayAccount") < method.index("self.runner.get")
    assert "fixed.relative_path()" in method and "fixed.timeout_seconds()" in method
    assert "Some(MAX_NATIVE_HISTORY_BYTES)" in method and "observe_page(cursor, &decoded, timezone)" in method
    assert "HistoryTooLarge" in method and ".redirects(0)" in source
    assert "read_native_history" not in (ROOT/"rust/userio-native-server/src/main.rs").read_text()

def test_native_history_captured_item_uses_existing_universal_decoder_and_fixed_labels():
    source=(ROOT/"rust/userio-core/src/sms_native_history.rs").read_text()
    capture=(ROOT/"rust/userio-core/src/sms_native_history_inbox.rs").read_text()
    assert "captured_inbox::captured_item(" in source
    assert "inbox_envelope::decode(&payload, 0.0)" in capture
    assert '"schema":"universal.inbox.message.v1"' in capture.replace(" ","")
    assert 'account_label: "sms"' in capture and 'route_label: "sms"' in capture
    assert "observed.cursor" in (ROOT/"rust/userio-read-store/src/configured_sms_history_read.rs").read_text()
    assert "ObservedBoundSmsHistoryPage" in (ROOT/"rust/userio-read-store/src/configured_sms_history_read.rs").read_text()

def test_actual_legacy_sms_normalization_and_ingress_payload_fictional_capture():
    import urllib.request
    gateway_tree=ast.parse((ROOT/"src/universal_userio/channels/sms_gateway.py").read_text())
    address=next(n for n in ast.walk(gateway_tree) if isinstance(n,ast.FunctionDef) and n.name=="sms_address")
    ingress_tree=ast.parse((ROOT/"src/universal_userio/gmail_ingress.py").read_text())
    send=next(n for n in ast.walk(ingress_tree) if isinstance(n,ast.FunctionDef) and n.name=="send_message")
    ns={"urllib":urllib,"json":json}
    exec(compile(ast.Module(body=[address,send],type_ignores=[]),"<legacy>","exec"),ns)
    assert ns["sms_address"](" 8 (900) 000-00-00 ")=="+79000000000"
    assert ns["sms_address"](" fixture ")=="fixture" and ns["sms_address"]("1234")=="1234"
    class Sink:
        base_url="http://fixture.invalid"
        token="fictional"
        def _json(self,request):self.captured=json.loads(request.data)
    sink=Sink()
    ns["send_message"](sink,source="sms",account_id="sms",route_id="sms",message_id="sms-native:21",
        sender=ns["sms_address"](" 8 (900) 000-00-00 "),body="  fictional  ",received_at=1.0,
        direction="outgoing",reconciliation=True,provider_read=False,outbox_receipt="fixture")
    assert sink.captured=={"route_id":"sms","account_id":"sms","message":{
        "schema":"universal.inbox.message.v1","source":"sms","message_id":"sms-native:21",
        "sender":"+79000000000","body":"  fictional  ","received_at":1.0,"direction":"outgoing",
        "reconciliation":True,"provider_read":False,"outbox_receipt":"fixture"}}
