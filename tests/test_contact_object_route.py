"""Production contact delegation selects the same native object's companion."""
import json
import sys
from types import ModuleType, SimpleNamespace

import pytest

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry
from universal_userio.rust_core_binding import configured_read_evaluator

ACCOUNT = "telegram:123"
USERNAME = "fixture"
RESULT = {"peer_id":"456", "username":USERNAME, "name":"Synthetic"}
PROJECTION = {"valid":True, "peer_id":"456", "username":USERNAME, "display_name":"Synthetic"}


def selected_registry(monkeypatch, module, mode="rust"):
    monkeypatch.setitem(sys.modules, "_userio_core", module)
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", mode)
    return ConnectorRegistry({}, read_evaluator=configured_read_evaluator())


def response(request):
    return {"version":1,"request_id":request["request_id"],"ok":True,"result":PROJECTION}


def test_selected_contact_uses_native_companion_once_and_preserves_projection(monkeypatch):
    module = ModuleType("_userio_core")
    byte_calls, object_calls = [], []
    def old(raw):
        byte_calls.append(raw)
        raise AssertionError("selected contact must use native object binding")
    def direct(request_id, account_ref, requested_username, result):
        object_calls.append(request_id)
        assert (account_ref, requested_username, result) == (ACCOUNT, USERNAME, RESULT)
        return response({"request_id": request_id})
    module.evaluate = module.evaluate_batch = old
    module.evaluate_contact = direct
    registry = selected_registry(monkeypatch, module)
    assert registry.project_telegram_contact(ACCOUNT, USERNAME, RESULT) == PROJECTION
    assert len(object_calls) == 1
    assert byte_calls == []


@pytest.mark.parametrize("failure", ["missing", "malformed", "exception", "wrong_peer"])
def test_selected_contact_fails_closed_never_calls_byte_fallback(monkeypatch, failure):
    module = ModuleType("_userio_core")
    byte_calls, object_calls = [], []
    def old(raw):
        byte_calls.append(raw)
        return json.dumps(response(json.loads(raw))).encode()
    def direct(request_id, account_ref, requested_username, result):
        object_calls.append(request_id)
        if failure == "exception":
            raise RuntimeError("PRIVATE")
        row = response({"request_id": request_id})
        if failure == "wrong_peer":
            row["result"] = {**PROJECTION, "peer_id":"999"}
        else:
            row["request_id"] = "unrelated"
        return row
    module.evaluate = module.evaluate_batch = old
    if failure != "missing":
        module.evaluate_contact = direct
    registry = selected_registry(monkeypatch, module)
    with pytest.raises(ConnectorError, match="^unknown$"):
        registry.project_telegram_contact(ACCOUNT, USERNAME, RESULT)
    assert len(object_calls) == int(failure != "missing")
    assert byte_calls == []


def test_explicit_python_mode_never_uses_object_or_bytes(monkeypatch):
    module = ModuleType("_userio_core")
    def refused(_):
        raise AssertionError("Python rollback must be independent of native")
    module.evaluate = module.evaluate_batch = module.evaluate_contact = refused
    registry = selected_registry(monkeypatch, module, "python")
    assert registry.project_telegram_contact(ACCOUNT, USERNAME, RESULT) == PROJECTION


def test_injected_byte_fixture_preserves_existing_contract(monkeypatch):
    byte_calls = []
    def injected(raw):
        request = json.loads(raw)
        byte_calls.append(request)
        return json.dumps(response(request)).encode()
    # Existing read fixtures supply this explicit Python callable, not a loaded
    # native module. Preserve their byte path without creating another mode.
    registry = selected_registry(monkeypatch, SimpleNamespace(evaluate=injected))
    assert registry.project_telegram_contact(ACCOUNT, USERNAME, RESULT) == PROJECTION
    assert len(byte_calls) == 1


def test_injected_evaluator_is_not_replaced_by_another_modules_batch(monkeypatch):
    module = ModuleType("_userio_core")
    def refused(_):
        raise AssertionError("must not switch evaluator identity")
    module.evaluate = module.evaluate_batch = module.evaluate_contact = refused
    monkeypatch.setitem(sys.modules, "_userio_core", module)
    seen = []
    def injected(raw):
        request = json.loads(raw)
        seen.append(request)
        return json.dumps(response(request)).encode()
    registry = ConnectorRegistry({}, read_evaluator=injected)
    assert registry.project_telegram_contact(ACCOUNT, USERNAME, RESULT) == PROJECTION
    assert len(seen) == 1



@pytest.mark.parametrize("damage", ["python", "foreign", "wrong_name", "wrong_module"])
def test_genuine_selected_builtin_refuses_wrong_companion_identity(monkeypatch, damage):
    # Model the built-in metadata checked by the facade. The installed wheel
    # gate separately proves the actual PyO3 module/function identity.
    from universal_userio import rust_core_binding as binding

    invoked = []
    module = ModuleType("_userio_core")

    class FixtureBuiltin:
        def __init__(self, owner, name, module_name="_userio_core"):
            self.__self__ = owner
            self.__name__ = name
            self.__module__ = module_name

        def __call__(self, *args):
            invoked.append(args)
            raise AssertionError("unverified function must not be called")

    monkeypatch.setattr(binding, "BuiltinFunctionType", FixtureBuiltin)
    module.evaluate = FixtureBuiltin(module, "evaluate")
    if damage == "python":
        module.evaluate_contact = lambda *args: invoked.append(args)
    elif damage == "foreign":
        module.evaluate_contact = FixtureBuiltin(ModuleType("_userio_core"), "evaluate_contact")
    elif damage == "wrong_name":
        module.evaluate_contact = FixtureBuiltin(module, "evaluate")
    else:
        module.evaluate_contact = FixtureBuiltin(module, "evaluate_contact", "different")
    registry = selected_registry(monkeypatch, module)
    with pytest.raises(ConnectorError, match="^unknown$"):
        registry.project_telegram_contact(ACCOUNT, USERNAME, RESULT)
    assert invoked == []
