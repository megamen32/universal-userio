"""Exercise the typed private voice contract through synthetic sockets/provider."""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, replace
import json
import socket
import threading
import uuid

import pytest

from universal_userio.phone_admission import (
    PhoneBinding, PhoneIntent, PhoneAdmissionLedger, PhoneTransportUnavailable,
)
from universal_userio.phone_voice_contract import PhoneVoiceContract

BINDING = PhoneBinding("fixture-owner", "phone-fixture", "+12025550101")
INTENT = PhoneIntent("fixture-owner", "phone-fixture", BINDING.target,
                     "fixture", "voice-contract-0001", True)
PROVIDER_ID = str(uuid.UUID(int=99))


class Provider:
    def __init__(self):
        self.starts = self.reads = self.stops = 0
        self.status = "not_admitted"
        self.fail_start = False
        self.fail_stop = False
        self.provider_id = PROVIDER_ID

    def evidence(self, admission, binding):
        return {
            "admission_id": admission, "owner_user_id": binding.owner_user_id,
            "account_ref": binding.account_ref, "target": binding.target,
            "provider_call_id": None if self.status == "not_admitted" else self.provider_id,
            "status": self.status, "provider_contacted": self.status != "not_admitted",
            "ended": self.status == "stopped",
        }

    def start(self, admission, binding, intent):
        assert intent.target == binding.target
        self.starts += 1
        self.status = "active"
        if self.fail_start:
            raise TimeoutError("unknown fixture admission; no replay")
        return self.evidence(admission, binding)

    def get(self, admission, binding):
        self.reads += 1
        return self.evidence(admission, binding)

    def stop(self, admission, binding, provider_id):
        assert provider_id == self.provider_id
        self.stops += 1
        self.status = "stopped"
        if self.fail_stop:
            raise TimeoutError("unknown fixture stop; no replay")
        return self.evidence(admission, binding)


def request(action, intent=INTENT):
    return {"action": action, "intent": asdict(intent)}


def exchange(contract, payload):
    """Real Unix stream framing around the typed handler, never a live socket."""
    client, server = socket.socketpair()
    errors = []

    def handle():
        try:
            with server, server.makefile("rb") as stream:
                evidence = contract.handle(json.loads(stream.readline()))
                server.sendall(json.dumps(asdict(evidence)).encode() + b"\n")
        except BaseException as exc:
            errors.append(exc)

    worker = threading.Thread(target=handle)
    worker.start()
    with client, client.makefile("rb") as response:
        client.sendall(json.dumps(payload).encode() + b"\n")
        line = response.readline()
    worker.join(timeout=3)
    assert not worker.is_alive() and not errors
    return json.loads(line)


def test_typed_start_get_stop_over_unix_stream_no_redial(tmp_path):
    provider = Provider()
    root = tmp_path / "ledger"
    contract = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(root), provider)
    started = exchange(contract, request("start"))
    assert started["status"] == "active"
    assert BINDING.target not in json.dumps(started)
    reopened = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(root), provider)
    duplicate = exchange(reopened, request("start"))
    assert duplicate == started
    assert provider.starts == 1
    assert exchange(reopened, request("get")) == started
    ended = exchange(reopened, request("stop"))
    assert ended["status"] == "stopped" and ended["ended"] is True
    assert exchange(contract, request("stop")) == ended
    assert provider.stops == 1


def test_ambiguous_start_and_stop_reconcile_without_replaying(tmp_path):
    provider = Provider()
    provider.fail_start = provider.fail_stop = True
    root = tmp_path / "ledger"
    contract = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(root), provider)
    assert contract.handle(request("start")).status == "unknown"
    restarted = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(root), provider)
    assert restarted.handle(request("start")).status == "active"
    assert provider.starts == 1
    assert restarted.handle(request("stop")).status == "unknown"
    assert contract.handle(request("stop")).status == "stopped"
    assert provider.stops == 1


def test_changed_provider_id_never_authorizes_stop(tmp_path):
    provider = Provider()
    contract = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(tmp_path / "ledger"), provider)
    assert contract.handle(request("start")).status == "active"
    provider.provider_id = str(uuid.UUID(int=100))
    assert contract.handle(request("get")).status == "unknown"
    assert contract.handle(request("stop")).status == "unknown"
    assert provider.stops == 0


def test_concurrent_duplicate_starts_and_stops_are_one_effect_each(tmp_path):
    root = tmp_path / "ledger"
    PhoneAdmissionLedger(root)
    provider = Provider()

    def run(action):
        return PhoneVoiceContract(BINDING, PhoneAdmissionLedger(root), provider).handle(request(action))

    with ThreadPoolExecutor(max_workers=6) as pool:
        list(pool.map(lambda _: run("start"), range(10)))
        list(pool.map(lambda _: run("stop"), range(10)))
    assert provider.starts == provider.stops == 1


def test_wrong_scope_unknown_transport_and_nonexistent_get_never_dispatch(tmp_path):
    provider = Provider()
    ledger = PhoneAdmissionLedger(tmp_path / "ledger")
    contract = PhoneVoiceContract(BINDING, ledger, provider)
    with pytest.raises(PermissionError):
        contract.handle(request("start", replace(INTENT, account_ref="other")))
    with pytest.raises(KeyError):
        contract.handle(request("get"))
    with pytest.raises(KeyError):
        contract.handle(request("stop"))
    with pytest.raises(ValueError):
        contract.handle(request("legacy_prepare"))
    with pytest.raises(PhoneTransportUnavailable):
        PhoneVoiceContract(BINDING, ledger).handle(request("start"))
    assert list(ledger.root.iterdir()) == []
    assert provider.starts == provider.reads == provider.stops == 0


def test_provider_already_owns_admission_even_if_local_ledger_empty(tmp_path):
    provider = Provider()
    provider.status = "active"
    contract = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(tmp_path / "ledger"), provider)
    assert contract.handle(request("start")).status == "active"
    assert provider.starts == 0


def test_unknown_provider_preflight_does_not_dispatch(tmp_path):
    class Unavailable(Provider):
        def get(self, admission, binding):
            raise ConnectionError("synthetic read unavailable")
    provider = Unavailable()
    contract = PhoneVoiceContract(BINDING, PhoneAdmissionLedger(tmp_path / "ledger"), provider)
    assert contract.handle(request("start")).status == "unknown"
    assert provider.starts == 0
    assert contract.handle(request("start")).status == "unknown"
    assert provider.starts == 0
