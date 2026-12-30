"""Typed direct contact consumer; synthetic, no connector effects."""
import json
import os
import sys
from types import ModuleType

import pytest

from universal_userio import rust_core_binding as binding
from universal_userio.contact_projection import (
    project_registered_telegram_contact,
    project_registered_telegram_contact_direct,
)

ACCOUNT = "telegram:123"
USERNAME = "fixture"
RESULT = {"peer_id": "456", "username": USERNAME, "name": "  Synthetic 🚀  "}
PROJECTION = {"valid": True, "peer_id": "456", "username": USERNAME, "display_name": "Synthetic 🚀"}


def response(request_id, result=PROJECTION):
    return {"version": 1, "request_id": request_id, "ok": True, "result": result}


def test_selected_contact_direct_once_without_generic_batch(monkeypatch):
    module = ModuleType("_userio_core")
    calls = []

    def refused(*args):
        raise AssertionError("generic ABI must not be used by selected contact")

    def direct(request_id, account, username, result):
        calls.append((request_id, account, username, result))
        return response(request_id)

    module.evaluate = module.evaluate_batch = refused
    module.evaluate_contact = direct
    monkeypatch.setitem(sys.modules, "_userio_core", module)
    assert project_registered_telegram_contact(module.evaluate, ACCOUNT, USERNAME, RESULT) == PROJECTION
    assert len(calls) == 1 and calls[0][1:] == (ACCOUNT, USERNAME, RESULT)


@pytest.mark.parametrize("damage", ["wrong_id", "wrong_peer", "wrong_type", "exception"])
def test_direct_response_fails_closed(damage):
    def direct(request_id, account, username, result):
        if damage == "exception":
            raise RuntimeError("PRIVATE")
        row = response(request_id)
        if damage == "wrong_id":
            row["request_id"] = "unrelated"
        elif damage == "wrong_peer":
            row["result"] = {**PROJECTION, "peer_id": "999"}
        else:
            row["version"] = True
        return row

    with pytest.raises(binding.CoreBindingError, match="^unknown$"):
        project_registered_telegram_contact_direct(direct, ACCOUNT, USERNAME, RESULT)


def test_native_companion_identity_recheck_refuses_replaced_module(monkeypatch):
    module = ModuleType("_userio_core")

    class FixtureBuiltin:
        def __init__(self, owner, name):
            self.__self__ = owner
            self.__name__ = name
            self.__module__ = "_userio_core"
        def __call__(self, *args):
            raise AssertionError("not a real extension")

    monkeypatch.setattr(binding, "BuiltinFunctionType", FixtureBuiltin)
    monkeypatch.setattr(binding, "_native_contact_binding", None)
    module.evaluate = FixtureBuiltin(module, "evaluate")
    module.evaluate_contact = FixtureBuiltin(module, "evaluate_contact")
    monkeypatch.setitem(sys.modules, "_userio_core", module)
    selected, direct = module.evaluate, module.evaluate_contact
    assert binding.native_contact_evaluator_for(selected) is direct
    assert binding.native_contact_evaluator_for(selected) is direct
    module.evaluate_contact = FixtureBuiltin(module, "evaluate_contact")
    with pytest.raises(binding.CoreBindingError, match="^unknown$"):
        binding.native_contact_evaluator_for(selected)


def test_injected_byte_fixture_unchanged(monkeypatch):
    monkeypatch.delitem(sys.modules, "_userio_core", raising=False)
    seen = []
    def injected(raw):
        request = json.loads(raw)
        seen.append(request)
        return json.dumps(response(request["request_id"])).encode()
    assert project_registered_telegram_contact(injected, ACCOUNT, USERNAME, RESULT) == PROJECTION
    assert len(seen) == 1


@pytest.mark.skipif(os.environ.get("USERIO_TEST_NATIVE_CORE") != "1", reason="requires installed native wheel")
def test_installed_direct_core_validates_ignored_metadata_and_matches_existing_projection():
    import _userio_core

    selected = project_registered_telegram_contact(_userio_core.evaluate, ACCOUNT, USERNAME, RESULT)
    assert selected == project_registered_telegram_contact(None, ACCOUNT, USERNAME, RESULT) == PROJECTION
    for extra in (object(), float("nan"), {"nested": object()}, chr(0xD800)):
        raw = {**RESULT, "ignored_metadata": extra}
        with pytest.raises(binding.CoreBindingError, match="^unknown$"):
            project_registered_telegram_contact(_userio_core.evaluate, ACCOUNT, USERNAME, raw)


def test_contact_local_correlation_has_no_per_call_entropy_and_refuses_prior_id(monkeypatch):
    from concurrent.futures import ThreadPoolExecutor

    def unexpected_entropy():
        raise AssertionError("contact correlation must not request fresh UUID for each pure call")

    monkeypatch.setattr(binding.uuid, "uuid4", unexpected_entropy)
    def direct(request_id, account, username, result):
        return response(request_id)
    def capture(_):
        ids = []
        def observed(request_id, *args):
            ids.append(request_id)
            return direct(request_id, *args)
        assert project_registered_telegram_contact_direct(observed, ACCOUNT, USERNAME, RESULT) == PROJECTION
        return ids[0]
    with ThreadPoolExecutor(max_workers=4) as pool:
        ids = list(pool.map(capture, range(64)))
    assert len(set(ids)) == len(ids)
    with pytest.raises(binding.CoreBindingError, match="^unknown$"):
        project_registered_telegram_contact_direct(lambda *_: response(ids[0]), ACCOUNT, USERNAME, RESULT)


@pytest.mark.skipif(not hasattr(os, "fork"), reason="requires POSIX fork")
def test_contact_local_correlation_distinct_after_fork_and_spawn():
    import subprocess
    # Fork only an isolated interpreter, never the pytest process with plugins.
    code = """
import os
from universal_userio.rust_core_binding import evaluate_direct_contact

def current():
    return evaluate_direct_contact(lambda rid,*args: {"version":1,"request_id":rid,"ok":True,"result":rid},"fixture","fixture",{})
r,w=os.pipe()
before=current()
pid=os.fork()
if pid == 0:
    os.close(r)
    os.write(w,current().encode())
    os.close(w)
    os._exit(0)
os.close(w)
child=os.read(r,1024).decode()
os.close(r)
_, status=os.waitpid(pid,0)
assert status == 0
after=current()
assert len({before,child,after}) == 3
print(before)
"""
    # Distinct spawned processes, each with a child fork and parent continuation.
    receipts = [subprocess.check_output([sys.executable,"-c",code], text=True, timeout=10).strip() for _ in range(2)]
    assert receipts[0] != receipts[1]


def test_contact_failed_reseed_leaves_only_local_contact_path_unavailable(monkeypatch):
    prior_prefix = binding._contact_request_prefix
    monkeypatch.setattr(binding, "_contact_request_prefix", prior_prefix)
    monkeypatch.setattr(binding, "_contact_request_sequence", binding._contact_request_sequence)
    def failed_entropy():
        raise OSError("synthetic entropy failure")
    monkeypatch.setattr(binding.uuid, "uuid4", failed_entropy)
    binding._reset_contact_request_ids()
    assert binding._contact_request_prefix is None
    called = []
    def direct(*args):
        called.append(args)
        return response("old")
    with pytest.raises(binding.CoreBindingError, match="^unknown$"):
        project_registered_telegram_contact_direct(direct, ACCOUNT, USERNAME, RESULT)
    assert called == []
    assert project_registered_telegram_contact(None, ACCOUNT, USERNAME, RESULT) == PROJECTION
