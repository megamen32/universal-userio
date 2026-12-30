"""Existing low-level inbound entry, fake bound request only."""
from types import SimpleNamespace
import json
from unittest.mock import patch
import pytest
from universal_userio.channels.sms_gateway import AndroidSmsGatewayClient
from universal_userio.rust_core_binding import CoreBindingError

ROWS=[
    {"id":"fixture-1","from":"fixture-sender","body":" сообщение ","receivedAt":"2026-01-01T00:00:00Z","device_id":"fixture device"},
    {"id":"fixture-2","from":"fixture-sender","body":"foreign","receivedAt":"2026-01-01T00:00:00+00:00","device_id":"other"},
    {"id":"fixture-3","from":"fixture-sender","body":"\x1c","receivedAt":"2026-01-01T00:00:00Z","device_id":"fixture device"},
    {"id":"fixture-4","from":"fixture-sender","body":"body","receivedAt":"invalid-time","device_id":"fixture device"},
    None,
    {"id":"fixture-5","from":"fixture-sender","body":"body","receivedAt":"2026-01-01T00:00:00","device_id":"fixture device"},
]

def evaluator(calls, wrong=None):
    def run(raw):
        req=json.loads(raw); calls.append(req)
        assert req["operation"]=="adapter.sms.decode_inbound"
        indices=[i for i,row in enumerate(req["input"]["messages"])
                 if all(isinstance(row[k],str) and row[k].strip() for k in ("id","from","body","receivedAt"))]
        return json.dumps(dict(version=1,request_id=req["request_id"],ok=True,
                               result={"indices":indices if wrong is None else wrong})).encode()
    return run

def invoke(evaluate, *, device="fixture device", response=None):
    # No actual endpoint or credential is used: fixed method is replaced before invocation.
    client=AndroidSmsGatewayClient("https://fixture.invalid","fixture",projection_evaluator=evaluate)
    with patch.object(client,"_request",return_value={"messages":ROWS} if response is None else response) as fetch:
        values=client.inbound(device_id=device)
        fetch.assert_called_once_with("GET","/v1/inbound?device_id=fixture%20device" if device else "/v1/inbound")
    return values

def test_actual_inbound_selected_matches_legacy_and_fixed_request():
    calls=[]
    actual=invoke(evaluator(calls))
    legacy=invoke(None)
    assert actual==legacy and [r.message_id for r in actual]==["fixture-1","fixture-5"]
    assert len(calls)==1
    assert all(set(row)=={"id","from","body","receivedAt"} for row in calls[0]["input"]["messages"])
    assert invoke(evaluator([]),device="")==invoke(None,device="")

@pytest.mark.parametrize("wrong",[[1,0],[0,0],[100],[True],[4]])
def test_bad_native_row_plan_refuses_without_fallback(wrong):
    with pytest.raises(CoreBindingError):
        invoke(evaluator([],wrong))

def test_provider_failure_preserved_and_no_native_callback():
    calls=[]
    client=AndroidSmsGatewayClient("https://fixture.invalid","fixture",projection_evaluator=evaluator(calls))
    with patch.object(client,"_request",side_effect=RuntimeError("fixture error")) as fetch:
        with pytest.raises(RuntimeError,match="fixture error"):
            client.inbound()
        fetch.assert_called_once_with("GET","/v1/inbound")
    assert not calls

def test_missing_messages_retains_runtime_error():
    with pytest.raises(RuntimeError, match="invalid inbound messages"):
        invoke(evaluator([]),response={})

def test_default_configured_selector_once_after_existing_read():
    calls=[]
    client=AndroidSmsGatewayClient("https://fixture.invalid","fixture")
    with patch.object(client,"_request",return_value={"messages":ROWS}) as fetch, patch(
            "universal_userio.rust_core_binding.configured_read_evaluator",
            return_value=evaluator(calls)) as select:
        first=client.inbound(device_id="fixture device")
        second=client.inbound(device_id="fixture device")
        assert first==second
        assert fetch.call_count==2
        select.assert_called_once_with()
    assert len(calls)==2

def test_installed_native_row_selection_matches_rollback():
    native=pytest.importorskip("_userio_core")
    assert invoke(native.evaluate)==invoke(None)
