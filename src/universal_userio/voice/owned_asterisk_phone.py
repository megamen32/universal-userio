"""Voice-side durable cellular provider boundary, without a live dialer.

Only an injected, independently authorised single-owner Asterisk effect can
be used. CLI success is not lifecycle evidence. The stable admission ID is
also the AudioSocket UUID. An uncertain effect is never replayed.
"""
from dataclasses import dataclass
import hashlib
import re
from typing import Protocol

from ..phone_admission import (
    PhoneAdmissionLedger, PhoneBinding, PhoneIntent, _canonical, _provider_uuid,
    validate_phone_intent,
)

_ACTIVE = {"ringing", "active"}
_TERMINAL = {"completed", "unanswered", "stopped", "failed"}


@dataclass(frozen=True)
class AsteriskEvidence:
    """Trusted actual lifecycle event for the exact AudioSocket UUID."""
    call_id: str
    status: str


class OwnedAsteriskEffects(Protocol):
    """No default implementation: effects must assert the exclusive owner lease."""
    def owns_phone(self) -> bool: ...
    def originate(self, call_id: str, binding: PhoneBinding, intent: PhoneIntent) -> object: ...
    def observe(self, call_id: str) -> AsteriskEvidence | None: ...
    def hangup(self, call_id: str) -> object: ...


def lifecycle_status(call_id, evidence):
    if (isinstance(evidence, AsteriskEvidence) and evidence.call_id == call_id
            and evidence.status in _ACTIVE | _TERMINAL):
        return evidence.status
    return "unknown"


class _VoiceFiles(PhoneAdmissionLedger):
    """Independent service-owned storage; use the same atomic private file primitives."""

    def _record(self, directory, call_id, suffix):
        try:
            record = self._read_json(directory, call_id + suffix)
        except FileNotFoundError:
            return None
        return record

    def reservation(self, call_id, binding_hash, fingerprint=None):
        with self._directory() as directory:
            previous = self._record(directory, call_id, ".voice.json")
            if previous is not None:
                if (not isinstance(previous, dict)
                        or set(previous) != {"version", "call_id", "binding_hash", "intent_hash"}
                        or type(previous["version"]) is not int or previous["version"] != 1
                        or previous["call_id"] != call_id or previous["binding_hash"] != binding_hash
                        or not isinstance(previous["intent_hash"], str)
                        or re.fullmatch(r"[a-f0-9]{64}", previous["intent_hash"]) is None
                        or fingerprint is not None and fingerprint != previous["intent_hash"]):
                    raise PermissionError("invalid or mismatched voice reservation")
                return True
            self._reject_orphan(directory, call_id)
            return False

    def _reject_orphan(self, directory, call_id):
        for suffix in (".voice-stop.json", ".voice-end.json"):
            if self._record(directory, call_id, suffix) is not None:
                raise PermissionError("orphaned voice lifecycle marker")

    def reserve_voice(self, call_id, binding_hash, fingerprint):
        value = {"version": 1, "call_id": call_id, "binding_hash": binding_hash,
                 "intent_hash": fingerprint}
        with self._directory() as directory:
            if self._record(directory, call_id, ".voice.json") is None:
                self._reject_orphan(directory, call_id)
            created = self._publish(directory, value, ".voice.json")
        if not created:
            self.reservation(call_id, binding_hash, fingerprint)
        return created

    def marker(self, call_id, binding_hash, suffix, status=None):
        if suffix not in {".voice-stop.json", ".voice-end.json"}:
            raise ValueError("invalid voice marker")
        with self._directory() as directory:
            value = self._record(directory, call_id, suffix)
            if value is None and status is not None:
                self._publish(directory, {"version": 1, "call_id": call_id,
                              "binding_hash": binding_hash, "status": status}, suffix)
                value = self._record(directory, call_id, suffix)
            if value is None:
                return None
            statuses = _TERMINAL if suffix == ".voice-end.json" else {"stop_requested"}
            if (not isinstance(value, dict) or set(value) != {"version", "call_id", "binding_hash", "status"}
                    or type(value["version"]) is not int or value["version"] != 1
                    or value["call_id"] != call_id or value["binding_hash"] != binding_hash
                    or value["status"] not in statuses):
                raise PermissionError("invalid or mismatched voice marker")
            return value["status"]

    def reserve_hangup(self, call_id, binding_hash):
        with self._directory() as directory:
            created = self._publish(directory, {"version": 1, "call_id": call_id,
                                    "binding_hash": binding_hash, "status": "stop_requested"},
                                    ".voice-stop.json")
        if not created:
            self.marker(call_id, binding_hash, ".voice-stop.json")
        return created


class OwnedAsteriskPhone:
    """Implements OwnedPhoneProvider on a private, authoritative voice-side ledger."""

    def __init__(self, binding: PhoneBinding, root, effects: OwnedAsteriskEffects):
        self.binding = binding
        self.files = _VoiceFiles(root)
        self.effects = effects
        self.binding_hash = hashlib.sha256(_canonical(
            [binding.owner_user_id, binding.account_ref, binding.target])).hexdigest()

    def _scope(self, call_id, binding):
        if binding != self.binding:
            raise PermissionError("voice binding mismatch")
        _provider_uuid(call_id)

    def _receipt(self, call_id, status, *, reserved=False):
        return {"admission_id": call_id, "owner_user_id": self.binding.owner_user_id,
                "account_ref": self.binding.account_ref, "target": self.binding.target,
                "provider_call_id": call_id if reserved else None,
                "status": status, "provider_contacted": (
                    False if status == "not_admitted" else None if status == "unknown" else True),
                "ended": status in _TERMINAL}

    def _owned(self):
        try:
            return self.effects.owns_phone() is True
        except Exception:
            return False

    def get(self, admission_id, binding):
        self._scope(admission_id, binding)
        reserved = False
        try:
            if not self._owned():
                return self._receipt(admission_id, "unknown")
            reserved = self.files.reservation(admission_id, self.binding_hash)
            if not reserved:
                # A partial restore may have erased the reservation but not
                # provider lifecycle. A failed/unexpected observation is not
                # proof of absence.
                if self.effects.observe(admission_id) is not None:
                    return self._receipt(admission_id, "unknown")
                return self._receipt(admission_id, "not_admitted")
            terminal = self.files.marker(admission_id, self.binding_hash, ".voice-end.json")
            if terminal is not None:
                return self._receipt(admission_id, terminal, reserved=True)
            status = lifecycle_status(admission_id, self.effects.observe(admission_id))
            if status in _TERMINAL:
                status = self.files.marker(admission_id, self.binding_hash,
                                           ".voice-end.json", status)
            elif self.files.marker(admission_id, self.binding_hash, ".voice-stop.json"):
                status = "unknown"
            return self._receipt(admission_id, status, reserved=True)
        except Exception:
            return self._receipt(admission_id, "unknown", reserved=reserved)

    def start(self, admission_id, binding, intent):
        self._scope(admission_id, binding)
        expected, fingerprint = validate_phone_intent(binding, intent)
        if expected != admission_id:
            raise PermissionError("voice admission ID mismatch")
        if not self._owned():
            return self._receipt(admission_id, "unknown")
        try:
            if not self.files.reservation(admission_id, self.binding_hash, fingerprint):
                if self.effects.observe(admission_id) is not None:
                    return self._receipt(admission_id, "unknown")
            if not self.files.reserve_voice(admission_id, self.binding_hash, fingerprint):
                return self.get(admission_id, binding)
            # Publication and fsync precede any possible originate. No retry
            # after an exception or return code; reconcile exact lifecycle.
            if self._owned():
                self.effects.originate(admission_id, binding, intent)
        except Exception:
            # Ambiguous reservation/CLI outcome remains reserved; never replay.
            return self._receipt(admission_id, "unknown", reserved=True)
        return self.get(admission_id, binding)

    def stop(self, admission_id, binding, provider_call_id):
        self._scope(admission_id, binding)
        if provider_call_id != admission_id:
            raise PermissionError("voice stop UUID mismatch")
        current = self.get(admission_id, binding)
        if current["status"] not in _ACTIVE:
            return current
        try:
            if self.files.reserve_hangup(admission_id, self.binding_hash) and self._owned():
                self.effects.hangup(admission_id)
        except Exception:
            return self._receipt(admission_id, "unknown", reserved=True)
        # A no-match, nonzero CLI exit, or even successful command cannot
        # prove termination. Only exact lifecycle evidence can do that.
        return self.get(admission_id, binding)

