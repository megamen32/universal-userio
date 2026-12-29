"""Actual dispatch parity; fake clock, account snapshots and provider only."""
import json
import os
from types import SimpleNamespace

import pytest

from universal_userio import scheduled
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.rust_core_binding import CoreBindingError

NOW = 1_700_000_000
UPPER = NOW + 366 * 86400
MISSING = object()
BASE = dict(confirm=True, draft_id="fixture-draft", conversation_id="fixture-chat",
            message_id=42, expected_version="v1")
CASES = []


def add(label, op, patch, error=None, effect=None, flags=None):
    args = dict(BASE)
    for key, value in patch.items():
        if value is MISSING:
            args.pop(key, None)
        else:
            args[key] = value
    CASES.append(pytest.param(op, args, error, effect, flags or {}, id=label))


add("send-off-before-confirm-date", "schedule", {"confirm": False, "schedule_date": None},
    "outbound_delivery_disabled", flags={"send": False})
add("read-only-before-confirm-date", "schedule", {"confirm": False, "schedule_date": None},
    "outbound_delivery_disabled", flags={"read_only": True})
add("strict-confirm-bool", "schedule", {"confirm": 1, "schedule_date": NOW+60}, "exact_confirmation_required")
add("missing-confirm", "schedule", {"confirm": MISSING, "schedule_date": NOW+60}, "exact_confirmation_required")
add("confirm-before-date", "schedule", {"confirm": False, "schedule_date": None}, "exact_confirmation_required")
for label, date in [
    ("missing", MISSING), ("null", None), ("bool", True), ("float", float(NOW+60)),
    ("string", str(NOW+60)), ("early", NOW+59), ("upper", UPPER), ("huge", 10**70),
]:
    add("date-"+label, "schedule", {"schedule_date": date}, "invalid_schedule_date")
for label, date in [("lower", NOW+60), ("upper-minus-one", UPPER-1)]:
    add("date-"+label, "schedule", {"schedule_date": date}, effect=("approve", date))
add("list-no-confirm", "scheduled_list", {"confirm": MISSING}, effect=("execute", "scheduled_list"))
add("list-optional-malformed-date", "scheduled_list", {"confirm": MISSING, "schedule_date": None},
    "invalid_schedule_date")
add("date-before-route", "scheduled_edit", {"schedule_date": None}, "invalid_schedule_date", flags={"route": False})
add("route-before-shape", "scheduled_edit", {"message_id": False}, "route_disabled", flags={"route": False})
add("account-before-shape", "scheduled_edit", {"message_id": False}, "account_unavailable", flags={"caps": ["read"]})
add("global-read-before-shape", "scheduled_edit", {"message_id": False}, "account_unavailable", flags={"read_cap": False})
add("strict-id-int", "scheduled_edit", {"message_id": True, "text": "fixture"}, "scheduled_version_required")
add("missing-version", "scheduled_cancel", {"expected_version": MISSING}, "scheduled_version_required")
add("empty-version", "scheduled_cancel", {"expected_version": ""}, "scheduled_version_required")
add("edit-requires-change", "scheduled_edit", {}, "scheduled_change_required")
add("edit-empty-text", "scheduled_edit", {"text": ""}, effect=("execute", "scheduled_edit"))
add("edit-date-only", "scheduled_edit", {"schedule_date": NOW+60}, effect=("execute", "scheduled_edit"))
add("cancel", "scheduled_cancel", {}, effect=("execute", "scheduled_cancel"))
add("existing-zero-id", "scheduled_cancel", {"message_id": 0}, effect=("execute", "scheduled_cancel"))
add("unknown-op", "scheduled_future", {}, "unknown_tool")
add("unknown-date-first", "scheduled_future", {"schedule_date": None}, "invalid_schedule_date")


class Store:
    def __init__(self, flags, evaluator):
        self.flags = flags
        self._core_read_evaluator = evaluator

    def send_enabled(self, **_):
        return self.flags.get("send", True)

    def capability_enabled(self, cap, **_):
        return self.flags.get(cap+"_cap", True)

    def conversation(self, *_, **__):
        return dict(id="fixture-chat", source="telegram", route_id="fixture-route",
                    account_ref="fixture-account", peer_id="fixture-peer")

    def route_allowed(self, **_):
        return self.flags.get("route", True)

    def accounts(self, **_):
        return [dict(id="fixture-account", enabled=self.flags.get("enabled", True),
                     capabilities=self.flags.get("caps", ["read", "reply"]))]


class Service:
    def __init__(self):
        self.effects = []
        self.connector_registry = SimpleNamespace(execute=self.execute)

    def approve(self, *_, **kwargs):
        self.effects.append(("approve", kwargs["schedule_date"]))
        return SimpleNamespace(id="fixture-draft", receipt="scheduled:42", replayed=False)

    def execute(self, *args):
        self.effects.append(("execute", args[2]))
        return {"fixture": True}


@pytest.fixture
def clock_and_snapshot(monkeypatch):
    monkeypatch.setattr(scheduled, "time", SimpleNamespace(time=lambda:NOW+0.999))
    monkeypatch.setattr(UserIOMcpSurface, "_snapshot", staticmethod(lambda _:({"fixture":True},"")))


@pytest.fixture(params=["python", "rust"])
def evaluator(request):
    if request.param == "python":
        return None
    if os.environ.get("USERIO_TEST_NATIVE_CORE") == "1":
        import _userio_core
        return _userio_core.evaluate
    return pytest.importorskip("_userio_core").evaluate


@pytest.mark.parametrize("op,args,error,effect,flags", CASES)
def test_dispatch_parity(clock_and_snapshot, evaluator, op, args, error, effect, flags):
    service = Service()
    principal = SimpleNamespace(user_id="fixture-user",read_only=flags.get("read_only", False))
    store = Store(flags, evaluator)
    if error:
        with pytest.raises((PermissionError, ValueError)) as rejected:
            scheduled.dispatch(store, service, principal, "userio.messages."+op, args)
        assert str(rejected.value) == error
    else:
        assert scheduled.dispatch(store, service, principal, "userio.messages."+op, args)["ok"] is True
    assert service.effects == ([effect] if effect else [])


@pytest.mark.parametrize("phase", ["before_lookup", "after_account"])
@pytest.mark.parametrize("corrupt", ["wrong-id", "extra-result-key", "bad-code", "exception"])
def test_selected_binder_failure_never_falls_back(clock_and_snapshot, phase, corrupt):
    service = Service()
    seen = []
    def evaluate(raw):
        req = json.loads(raw)
        assert req["operation"] == "scheduling.preflight"
        current = req["input"]["phase"]
        seen.append(current)
        if current == phase and corrupt == "exception":
            raise RuntimeError("private fixture data")
        response = dict(version=1, request_id=req["request_id"], ok=True, result={"error": None})
        if current == phase and corrupt == "wrong-id":
            response["request_id"] += "-wrong"
        if current == phase and corrupt == "extra-result-key":
            response["result"]["extra"] = True
        if current == phase and corrupt == "bad-code":
            response["result"]["error"] = "private fixture data"
        return json.dumps(response).encode()
    principal = SimpleNamespace(user_id="fixture-user", read_only=False)
    with pytest.raises(CoreBindingError, match="^unknown$"):
        scheduled.dispatch(Store({}, evaluate), service, principal, "userio.messages.scheduled_edit", {**BASE,"text":"fixture"})
    assert service.effects == []
    assert seen == (["before_lookup"] if phase == "before_lookup" else ["before_lookup","after_account"])
