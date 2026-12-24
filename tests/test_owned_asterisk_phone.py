from dataclasses import replace
from concurrent.futures import ThreadPoolExecutor
import uuid

import pytest

from universal_userio.phone_admission import PhoneBinding, PhoneIntent, validate_phone_intent
from universal_userio.voice.owned_asterisk_phone import OwnedAsteriskPhone, AsteriskEvidence

BINDING = PhoneBinding("fixture-owner", "phone-fixture", "+12025550101")
INTENT = PhoneIntent(BINDING.owner_user_id, BINDING.account_ref, BINDING.target,
                     "test fixture only", "owned-asterisk-fixture-0001", True)
ID, _ = validate_phone_intent(BINDING, INTENT)

class Fixture:
    def __init__(self):
        self.ready = True
        self.originate_count = self.stop_count = 0
        self.event = None
        self.on_originate = lambda *_: None
        self.on_stop = lambda *_: None
    def owns_phone(self):
        return self.ready
    def originate(self, call_id, binding, intent):
        self.originate_count += 1
        self.on_originate(call_id, binding, intent)
        return 0
    def observe(self, call_id):
        return self.event
    def hangup(self, call_id):
        self.stop_count += 1
        return self.on_stop(call_id)

def adapter(tmp_path, fixture):
    return OwnedAsteriskPhone(BINDING, tmp_path / "voice", fixture)

def test_persisted_stable_id_before_originate_and_cli_success_not_completion(tmp_path):
    f = Fixture()
    a = adapter(tmp_path, f)
    assert a.get(ID, BINDING)["status"] == "not_admitted"
    def check(call_id, binding, intent):
        assert call_id == ID
        assert adapter(tmp_path, f).get(ID, BINDING)["status"] == "unknown"
    f.on_originate = check
    first = a.start(ID, BINDING, INTENT)
    assert first["status"] == "unknown" and not first["ended"]
    assert first["provider_call_id"] == ID
    assert adapter(tmp_path, f).start(ID, BINDING, INTENT) == first
    assert f.originate_count == 1

def test_uncertain_originate_and_wrong_id_never_replay(tmp_path):
    f = Fixture()
    a = adapter(tmp_path, f)
    def timeout(*_):
        raise TimeoutError("fixture CLI may have dispatched")
    f.on_originate = timeout
    assert a.start(ID, BINDING, INTENT)["status"] == "unknown"
    assert adapter(tmp_path, f).start(ID, BINDING, INTENT)["status"] == "unknown"
    assert f.originate_count == 1
    with pytest.raises(PermissionError):
        a.start(str(uuid.uuid4()), BINDING, INTENT)

def test_lifecycle_requires_exact_id_and_terminal_persists(tmp_path):
    f = Fixture(); a = adapter(tmp_path, f)
    a.start(ID, BINDING, INTENT)
    f.event = AsteriskEvidence(str(uuid.uuid4()), "completed")
    assert a.get(ID, BINDING)["status"] == "unknown"
    f.event = AsteriskEvidence(ID, "ringing")
    assert a.get(ID, BINDING)["status"] == "ringing"
    f.event = AsteriskEvidence(ID, "active")
    assert a.get(ID, BINDING)["status"] == "active"
    f.event = AsteriskEvidence(ID, "completed")
    assert a.get(ID, BINDING)["ended"]
    f.event = AsteriskEvidence(ID, "active")
    reopened = adapter(tmp_path, f)
    assert reopened.get(ID, BINDING)["status"] == "completed"
    assert reopened.stop(ID, BINDING, ID)["status"] == "completed"
    assert f.stop_count == 0

def test_stop_failure_no_match_and_timeout_are_uncertain_and_not_replayed(tmp_path):
    f = Fixture(); a = adapter(tmp_path, f)
    a.start(ID, BINDING, INTENT)
    f.event = AsteriskEvidence(ID, "active")
    f.on_stop = lambda *_: False
    first = a.stop(ID, BINDING, ID)
    assert first["status"] == "unknown" and not first["ended"]
    reopened = adapter(tmp_path, f)
    assert reopened.stop(ID, BINDING, ID)["status"] == "unknown"
    assert f.stop_count == 1
    f.event = AsteriskEvidence(ID, "stopped")
    assert reopened.get(ID, BINDING)["status"] == "stopped"

def test_owner_gate_and_foreign_binding_fail_closed(tmp_path):
    f = Fixture(); a = adapter(tmp_path, f)
    f.ready = False
    assert a.get(ID, BINDING)["status"] == "unknown"
    assert a.start(ID, BINDING, INTENT)["status"] == "unknown"
    f.ready = True
    assert a.get(ID, BINDING)["status"] == "not_admitted"
    with pytest.raises(PermissionError):
        a.get(ID, replace(BINDING, target="+12025550102"))
    with pytest.raises(PermissionError):
        a.stop(ID, BINDING, str(uuid.uuid4()))
    assert f.originate_count == f.stop_count == 0

def test_concurrent_reservation_single_originate_and_stop(tmp_path):
    f = Fixture(); a = adapter(tmp_path, f)
    with ThreadPoolExecutor(max_workers=6) as pool:
        list(pool.map(lambda _: a.start(ID, BINDING, INTENT), range(12)))
    assert f.originate_count == 1
    f.event = AsteriskEvidence(ID, "active")
    with ThreadPoolExecutor(max_workers=6) as pool:
        list(pool.map(lambda _: a.stop(ID, BINDING, ID), range(12)))
    assert f.stop_count == 1



def test_orphaned_terminal_marker_never_proves_not_admitted_or_replays(tmp_path):
    f = Fixture(); a = adapter(tmp_path, f)
    a.start(ID, BINDING, INTENT)
    f.event = AsteriskEvidence(ID, "completed")
    assert a.get(ID, BINDING)["ended"]
    # Simulate a partial restore of a synthetic private ledger, never live data.
    (tmp_path / "voice" / (ID + ".voice.json")).unlink()
    reopened = adapter(tmp_path, f)
    assert reopened.get(ID, BINDING)["status"] == "unknown"
    assert reopened.start(ID, BINDING, INTENT)["status"] == "unknown"
    assert f.originate_count == 1

def test_full_private_facade_through_synthetic_process_and_socketpair(tmp_path):
    import json
    import socket
    import subprocess
    import sys
    from dataclasses import asdict
    from universal_userio.phone_admission import PhoneAdmissionLedger
    from universal_userio.phone_voice_contract import PhoneVoiceContract

    class ProcessFixture(Fixture):
        def originate(self, call_id, binding, intent):
            super().originate(call_id, binding, intent)
            process = subprocess.run([sys.executable, "-c",
                "import sys; print(sys.argv[1])", call_id],
                capture_output=True, text=True, check=True, timeout=5)
            assert process.stdout.strip() == ID
            return process.returncode
        def hangup(self, call_id):
            super().hangup(call_id)
            return subprocess.run([sys.executable, "-c", "raise SystemExit(1)"],
                                  capture_output=True, timeout=5).returncode

    f = ProcessFixture()
    facade = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(tmp_path / "backend"),
                               adapter(tmp_path, f))
    def exchange(action):
        left, right = socket.socketpair()
        with left, right:
            payload = json.dumps({"action": action, "intent": asdict(INTENT)}).encode() + b"\n"
            left.sendall(payload)
            with right.makefile("rb") as reader:
                evidence = facade.handle(json.loads(reader.readline()))
            right.sendall(json.dumps(asdict(evidence)).encode() + b"\n")
            with left.makefile("rb") as reader:
                return json.loads(reader.readline())
    first = exchange("start")
    assert first["status"] == "unknown" and first["provider_call_id"] == ID
    assert exchange("start") == first and f.originate_count == 1
    f.event = AsteriskEvidence(ID, "active")
    assert exchange("get")["status"] == "active"
    assert exchange("stop")["status"] == "unknown"
    assert exchange("stop")["status"] == "unknown" and f.stop_count == 1
    f.event = AsteriskEvidence(ID, "stopped")
    assert exchange("get")["status"] == "stopped"



def test_missing_voice_ledger_but_provider_has_lifecycle_cannot_redial(tmp_path):
    f = Fixture()
    f.event = AsteriskEvidence(ID, "active")
    a = adapter(tmp_path, f)
    assert a.get(ID, BINDING)["status"] == "unknown"
    assert a.start(ID, BINDING, INTENT)["status"] == "unknown"
    assert f.originate_count == 0

def test_unavailable_lifecycle_preflight_cannot_originate(tmp_path):
    class Unavailable(Fixture):
        def observe(self, _):
            raise ConnectionError("synthetic observation unavailable")
    f = Unavailable()
    a = adapter(tmp_path, f)
    assert a.get(ID, BINDING)["status"] == "unknown"
    assert a.start(ID, BINDING, INTENT)["status"] == "unknown"
    assert f.originate_count == 0

