"""Synthetic cellular admission boundary; never invokes a telephony provider."""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
import json
import os

import pytest

from universal_userio.phone_admission import (
    PhoneBinding, PhoneIntent, PhoneAdmissionLedger, PhoneTransportUnavailable,
)

BINDING = PhoneBinding(owner_user_id="fixture-owner", account_ref="phone-fixture",
                       target="+12025550101")
INTENT = PhoneIntent(user_id="fixture-owner", account_ref="phone-fixture",
                     target="+12025550101", purpose="Synthetic acceptance",
                     request_id="fixture-phone-request-001", confirm=True,
                     greeting="", max_seconds=60)


@pytest.mark.parametrize("change,exception", [
    ({"confirm": False}, ValueError),
    ({"confirm": 1}, ValueError),
    ({"user_id": "foreign-owner"}, PermissionError),
    ({"account_ref": "foreign-account"}, PermissionError),
    ({"target": "+12025550102"}, PermissionError),
    ({"target": "2025550101"}, ValueError),
    ({"request_id": "short"}, ValueError),
    ({"request_id": "invalid request id"}, ValueError),
    ({"purpose": " "}, ValueError),
    ({"max_seconds": 601}, ValueError),
    ({"max_seconds": True}, ValueError),
])
def test_rejected_intent_leaves_no_admission(tmp_path, change, exception):
    ledger = PhoneAdmissionLedger(tmp_path / "ledger")
    with pytest.raises(exception):
        ledger.reserve(BINDING, replace(INTENT, **change))
    assert list(ledger.root.iterdir()) == []


def test_durable_request_identity_no_replay_after_restart(tmp_path):
    root = tmp_path / "ledger"
    created = PhoneAdmissionLedger(root).reserve(BINDING, INTENT)
    assert created.created is True
    assert created.receipt["status"] == "reserved"
    assert created.receipt["provider_contacted"] is None
    call_id = created.receipt["call_id"]
    assert INTENT.target not in json.dumps(created.receipt)
    ledger = PhoneAdmissionLedger(root)
    replay = ledger.reserve(BINDING, INTENT)
    assert replay.created is False
    assert replay.receipt["call_id"] == call_id
    assert replay.receipt["status"] == "unknown"
    assert ledger.get(call_id, INTENT.user_id) == replay.receipt
    stored = root / (call_id + ".json")
    assert stored.stat().st_mode & 0o777 == 0o600
    assert INTENT.target not in stored.read_text()
    with pytest.raises(ValueError, match="request ID"):
        ledger.reserve(BINDING, replace(INTENT, purpose="Changed purpose"))


def test_multiple_ledger_instances_admit_at_most_once(tmp_path):
    root = tmp_path / "ledger"
    PhoneAdmissionLedger(root)
    with ThreadPoolExecutor(max_workers=6) as pool:
        results = list(pool.map(lambda _: PhoneAdmissionLedger(root).reserve(BINDING, INTENT), range(12)))
    assert sum(r.created for r in results) == 1
    assert len({r.receipt["call_id"] for r in results}) == 1
    assert len(list(root.iterdir())) == 1


def test_owned_get_and_stop_fail_closed_when_provider_lacks_contract(tmp_path):
    ledger = PhoneAdmissionLedger(tmp_path / "ledger")
    call_id = ledger.reserve(BINDING, INTENT).receipt["call_id"]
    with pytest.raises(KeyError):
        ledger.get(call_id, "foreign")
    with pytest.raises(KeyError):
        ledger.stop(call_id, "foreign")
    before = ledger.get(call_id, INTENT.user_id)
    with pytest.raises(PhoneTransportUnavailable, match="owned stop"):
        ledger.stop(call_id, INTENT.user_id)
    assert ledger.get(call_id, INTENT.user_id) == before


def test_corrupt_or_unprivate_receipt_is_not_overwritten(tmp_path):
    ledger = PhoneAdmissionLedger(tmp_path / "ledger")
    call_id = ledger.reserve(BINDING, INTENT).receipt["call_id"]
    record = ledger.root / (call_id + ".json")
    record.write_text("broken")
    with pytest.raises((OSError, ValueError)):
        ledger.reserve(BINDING, INTENT)
    assert record.read_text() == "broken"
    record.chmod(0o644)
    with pytest.raises(PermissionError):
        ledger.get(call_id, INTENT.user_id)
    with pytest.raises(PermissionError):
        ledger.reserve(BINDING, INTENT)


def test_ledger_never_follows_directory_or_receipt_symlinks(tmp_path):
    real = tmp_path / "real"
    real.mkdir(mode=0o700)
    link = tmp_path / "linked"
    link.symlink_to(real, target_is_directory=True)
    with pytest.raises(PermissionError):
        PhoneAdmissionLedger(link)
    ledger = PhoneAdmissionLedger(tmp_path / "ledger")
    call_id = ledger.reserve(BINDING, INTENT).receipt["call_id"]
    record = ledger.root / (call_id + ".json")
    outside = tmp_path / "outside"
    outside.write_bytes(record.read_bytes())
    outside.chmod(0o600)
    record.unlink()
    record.symlink_to(outside)
    with pytest.raises(OSError):
        ledger.reserve(BINDING, INTENT)
    assert record.is_symlink()


def _provider_receipt(identifier, **updates):
    import uuid
    value = {
        "admission_id": identifier,
        "owner_user_id": BINDING.owner_user_id,
        "account_ref": BINDING.account_ref,
        "target": BINDING.target,
        "provider_call_id": str(uuid.UUID(int=42)),
        "status": "active",
        "provider_contacted": True,
        "ended": False,
    }
    return dict(value, **updates)


@pytest.mark.parametrize("updates", [
    {"admission_id": "wrong-id"},
    {"owner_user_id": "foreign"},
    {"account_ref": "foreign"},
    {"target": "+12025550102"},
    {"provider_call_id": "not-a-provider-uuid"},
    {"provider_contacted": False},
    {"ended": True},
    {"status": "stopped", "ended": False},
    {"status": "unknown", "ended": True},
    {"status": ["active"]},
    {"status": "not_admitted", "provider_contacted": True},
])
def test_typed_provider_result_cannot_cross_owner_scope_or_invent_completion(tmp_path, updates):
    from universal_userio.phone_admission import validate_phone_provider_receipt
    reservation = PhoneAdmissionLedger(tmp_path / "ledger").reserve(BINDING, INTENT)
    with pytest.raises((ValueError, PermissionError)):
        validate_phone_provider_receipt(BINDING, INTENT, _provider_receipt(reservation.receipt["call_id"], **updates))


def test_typed_provider_receipt_is_redacted_and_reconciles_same_call(tmp_path):
    from universal_userio.phone_admission import validate_phone_provider_receipt
    reservation = PhoneAdmissionLedger(tmp_path / "ledger").reserve(BINDING, INTENT)
    call_id = reservation.receipt["call_id"]
    active = _provider_receipt(call_id)
    received = validate_phone_provider_receipt(BINDING, INTENT, active)
    assert received.status == "active"
    assert received.ended is False
    assert BINDING.target not in repr(received)
    stopped = validate_phone_provider_receipt(
        BINDING, INTENT, dict(active, status="stopped", ended=True),
        expected_provider_call_id=received.provider_call_id,
    )
    assert stopped.ended is True
    with pytest.raises(ValueError, match="provider call"):
        validate_phone_provider_receipt(BINDING, INTENT, active,
                                        expected_provider_call_id="00000000-0000-0000-0000-000000000022")
    unknown = validate_phone_provider_receipt(
        BINDING, INTENT, dict(active, status="unknown", provider_contacted=None)
    )
    assert unknown.status == "unknown"
    assert unknown.provider_contacted is None
    assert unknown.ended is False
    not_admitted = validate_phone_provider_receipt(
        BINDING, INTENT, dict(active, status="not_admitted", provider_call_id=None, provider_contacted=False)
    )
    assert not_admitted.status == "not_admitted"
    assert not_admitted.provider_contacted is False


def test_ambiguous_directory_fsync_failure_never_creates_second_reservation(tmp_path, monkeypatch):
    import stat
    root = tmp_path / "ledger"
    ledger = PhoneAdmissionLedger(root)
    original = os.fsync

    def fail_directory(descriptor):
        if stat.S_ISDIR(os.fstat(descriptor).st_mode):
            raise OSError("synthetic directory fsync failure")
        return original(descriptor)

    with monkeypatch.context() as patch:
        patch.setattr(os, "fsync", fail_directory)
        with pytest.raises(OSError, match="synthetic directory"):
            ledger.reserve(BINDING, INTENT)
    replay = PhoneAdmissionLedger(root).reserve(BINDING, INTENT)
    assert replay.created is False
    assert replay.receipt["status"] == "unknown"
