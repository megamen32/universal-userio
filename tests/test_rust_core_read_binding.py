"""Registry entry-point checks; fake binder by default, native gate explicit."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/read_contract_v1.json"
CASES = json.loads(FIXTURE.read_text())["cases"]
ENV = "USERIO_CORE_READ_VALIDATION"
MODULE = "_userio_core"

class Connector:
    def __init__(self, case):
        self.case = case
        self.calls = []

    def capabilities(self):
        return [self.case["operation"]]

    def execute(self, request):
        self.calls.append(request)
        return {"version":1,"request_id":request["request_id"],"ok":True,"result":self.case["result"]}

def registry(monkeypatch, case, evaluate, mode="rust"):
    connector = Connector(case)
    monkeypatch.setenv(ENV, mode)
    monkeypatch.setenv("USERIO_CONNECTORS_V1", json.dumps(
        [{"user_id":"owner","account_ref":case["account_ref"],"adapter":"fixture"}]))
    monkeypatch.setitem(sys.modules, MODULE, SimpleNamespace(evaluate=evaluate))
    return ConnectorRegistry.from_environment({"fixture":lambda *_:connector}), connector

def call(registry, case, user="owner"):
    method = registry.read if case["operation"] == "channels.read" else registry.history
    return method(user, case["account_ref"], case["target"])

def envelope(request, valid):
    return {"version":1,"request_id":request["request_id"],"ok":True,"result":{"valid":valid}}

@pytest.mark.parametrize("case", CASES, ids=lambda c:c["name"])
def test_selected_binder_through_registry(monkeypatch, case):
    seen = []
    def evaluate(raw):
        assert type(raw) is bytes
        req = json.loads(raw)
        expected = {"target":case["target"],"result":case["result"]}
        if case["operation"] == "channels.read":
            op = "read.validate_one"
        else:
            op = "history.validate_stored"
            expected["account_ref"] = case["account_ref"]
        assert req == {"version":1,"request_id":req["request_id"],"operation":op,"input":expected}
        seen.append(req)
        return json.dumps(envelope(req, case["valid"])).encode()
    reg, connector = registry(monkeypatch, case, evaluate)
    if case["valid"]:
        assert call(reg,case) is case["result"]
    else:
        with pytest.raises(ConnectorError,match="^unknown$"):
            call(reg,case)
    # execute() rejects non-object result earlier, before either validator.
    assert len(seen) == int(isinstance(case["result"],dict))
    assert len(connector.calls) == 1

VALID = next(c for c in CASES if c["valid"] and c["operation"]=="channels.read")
HISTORY = next(c for c in CASES if c["valid"] and c["operation"]=="history")

@pytest.mark.parametrize("failure", ["reject","exception","malformed","wrong_id","wrong_version","extra","nonbool","error","list"])
def test_native_reject_or_failure_never_falls_back(monkeypatch, failure):
    def evaluate(raw):
        req = json.loads(raw)
        if failure == "exception": raise RuntimeError("PRIVATE")
        if failure == "malformed": return b"not-json"
        if failure == "list": return b"[]"
        data = envelope(req, failure != "reject")
        if failure == "wrong_id": data["request_id"] += "x"
        if failure == "wrong_version": data["version"] = True
        if failure == "extra": data["extra"] = True
        if failure == "nonbool": data["result"]["valid"] = 1
        if failure == "error": data = {"version":1,"request_id":req["request_id"],"ok":False,"error":{"code":"PRIVATE"}}
        return json.dumps(data).encode()
    reg, connector = registry(monkeypatch, VALID, evaluate)
    with pytest.raises(ConnectorError,match="^unknown$"):
        call(reg,VALID)
    assert len(connector.calls) == 1

def test_default_python_and_explicit_python_never_import_binding(monkeypatch):
    def fail(_): raise AssertionError("native not selected")
    for mode in ("python",None):
        reg,connector = registry(monkeypatch, VALID, fail, mode or "python")
        if mode is None:
            monkeypatch.delenv(ENV)
            reg = ConnectorRegistry.from_environment({"fixture":lambda *_:connector})
        assert call(reg,VALID) is VALID["result"]
    assert len(connector.calls) == 1

def test_missing_or_invalid_explicit_binding_fails_before_connector(monkeypatch):
    monkeypatch.setenv("USERIO_CONNECTORS_V1","[]")
    monkeypatch.setenv(ENV,"rust")
    monkeypatch.setitem(sys.modules,MODULE,None)
    with pytest.raises(RuntimeError,match="rust_core_binding_unavailable"):
        ConnectorRegistry.from_environment()
    monkeypatch.setenv(ENV,"typo")
    with pytest.raises(ValueError,match="invalid_core_read_validation"):
        ConnectorRegistry.from_environment()

def test_owner_scope_and_history_unsupported_stay_outside_binding(monkeypatch):
    def fail(_): raise AssertionError("not a validation request")
    reg,connector=registry(monkeypatch,VALID,fail)
    with pytest.raises(ConnectorError,match="unavailable"):
        call(reg,VALID,user="foreign")
    assert connector.calls==[]
    assert call(reg,{**HISTORY,"account_ref":VALID["account_ref"]}) is None
    assert connector.calls==[]

def test_actual_native_extension_when_explicitly_requested(monkeypatch):
    # CI runs this with a built extension and USERIO_TEST_NATIVE_CORE=1.
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    for case in CASES:
        reg,_ = registry(monkeypatch,case,_userio_core.evaluate)
        if case["valid"]:
            assert call(reg,case) is case["result"]
        else:
            with pytest.raises(ConnectorError,match="^unknown$"):
                call(reg,case)

def test_public_mcp_scope_before_native_validation(monkeypatch,tmp_path):
    from universal_userio.contracts import InboxMessage,UserPrincipal
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(tmp_path/"store.sqlite3")
    service = UserIOService(store,None,None)
    owner = store.owner().user_id
    account = "synthetic-account"
    store.register_account(account_id=account,provider="unseen",display_name="Synthetic",
                           can_read=True,can_reply=False,credential_ref="synthetic")
    chat,_=service.receive(InboxMessage("unseen","message-1","Synthetic","offline",1),route_id="unseen")
    store.set_conversation_account(chat,account)
    case={**VALID,"target":{"chat_id":chat},"result":{"chat":{"id":chat}},"account_ref":account}
    connector=Connector(case)
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        seen.append(req)
        return json.dumps(envelope(req,True)).encode()
    monkeypatch.setenv(ENV,"rust")
    monkeypatch.setenv("USERIO_CONNECTORS_V1",json.dumps([
        {"user_id":owner,"account_ref":account,"adapter":"fixture"}]))
    monkeypatch.setitem(sys.modules,MODULE,SimpleNamespace(evaluate=evaluate))
    service.connector_registry=ConnectorRegistry.from_environment({"fixture":lambda *_:connector})
    denied=UserPrincipal(owner,"qa","user",messenger_accounts=("another",),
        messenger_grants=({"account_ref":"another","access":"read_only","chats":None},))
    result=UserIOMcpSurface(store,service,denied).dispatch("userio.channels.read",
        {"channel":"unseen","chat_id":chat})
    assert not result["ok"] and not seen and not connector.calls
    allowed=UserPrincipal(owner,"qa","user",messenger_accounts=(account,),
        messenger_grants=({"account_ref":account,"access":"read_only","chats":None},))
    result=UserIOMcpSurface(store,service,allowed).dispatch("userio.channels.read",
        {"channel":"unseen","chat_id":chat})
    assert result["chat"]["id"]==chat
    assert len(seen)==len(connector.calls)==1

def test_selection_frozen_and_non_json_rejected(monkeypatch):
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        seen.append(req)
        return json.dumps(envelope(req,False)).encode()
    reg,connector=registry(monkeypatch,VALID,evaluate)
    monkeypatch.setenv(ENV,"python")
    with pytest.raises(ConnectorError,match="^unknown$"):
        call(reg,VALID)
    assert len(seen)==1
    # Malformed values never leak into native parsing or the legacy validator.
    connector.case={**VALID,"result":{"chat":{"private":float("nan")}}}
    with pytest.raises(ConnectorError,match="^unknown$"):
        call(reg,VALID)
    assert len(seen)==1 and len(connector.calls)==2

def test_actual_native_shared_command_fixtures_when_explicitly_requested():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_rust_delivery_state_reference import shared_wire_cases
    rows=shared_wire_cases()
    assert len(rows)==145
    for request,expected in rows:
        result=json.loads(_userio_core.evaluate(json.dumps(request,ensure_ascii=False).encode()))
        assert result==expected, request["request_id"]
