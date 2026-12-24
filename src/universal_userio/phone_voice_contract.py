"""Private typed cellular operation boundary; no default/live provider.

The transport must independently implement owned durable start/get/stop.
An injected synthetic provider can demonstrate the contract, but this module
is not installed in the AgentCall legacy control dispatcher or public MCP.
"""
from dataclasses import fields
from typing import Protocol

from .phone_admission import (
    PhoneAdmissionLedger, PhoneBinding, PhoneIntent, PhoneProviderReceipt,
    PhoneTransportUnavailable, validate_phone_intent, validate_phone_provider_receipt,
)


class OwnedPhoneProvider(Protocol):
    def start(self, admission_id: str, binding: PhoneBinding, intent: PhoneIntent) -> dict: ...
    def get(self, admission_id: str, binding: PhoneBinding) -> dict: ...
    def stop(self, admission_id: str, binding: PhoneBinding, provider_call_id: str) -> dict: ...


class PhoneVoiceContract:
    def __init__(self, binding: PhoneBinding, ledger: PhoneAdmissionLedger,
                 provider: OwnedPhoneProvider | None = None):
        self.binding = binding
        self.ledger = ledger
        self.provider = provider

    @staticmethod
    def _unknown(admission_id, provider_id=None):
        return PhoneProviderReceipt(admission_id, provider_id, "unknown", None, False)

    def _invoke(self, action, admission_id, intent):
        provider_id = None
        try:
            # Read the immutable provider binding before any possible side effect.
            provider_id = self.ledger.provider_call_id(self.binding, intent)
            if action == "start":
                # A new local reservation is not proof that the provider has
                # never seen this ID (e.g. after a local state restore).
                prior = validate_phone_provider_receipt(
                    self.binding, intent, self.provider.get(admission_id, self.binding),
                    expected_provider_call_id=provider_id)
                if prior.provider_call_id is not None:
                    self.ledger.remember_provider(self.binding, intent, prior.provider_call_id)
                if prior.status != "not_admitted":
                    return prior
                evidence = self.provider.start(admission_id, self.binding, intent)
            elif action == "stop":
                if provider_id is None:
                    return self._unknown(admission_id)
                evidence = self.provider.stop(admission_id, self.binding, provider_id)
            elif action == "get":
                evidence = self.provider.get(admission_id, self.binding)
            else:
                raise ValueError("unsupported cellular operation")
            receipt = validate_phone_provider_receipt(
                self.binding, intent, evidence, expected_provider_call_id=provider_id)
            if receipt.provider_call_id is not None:
                self.ledger.remember_provider(self.binding, intent, receipt.provider_call_id)
            # A read may race the first reserved dispatch. Even a transient
            # not-admitted read cannot release the no-replay reservation.
            if action != "start" and receipt.status == "not_admitted":
                return self._unknown(admission_id, provider_id)
            return receipt
        except Exception:
            # No raw provider errors, credentials, or recipient details. A
            # thrown or invalid result does not prove absence of a side effect.
            return self._unknown(admission_id, provider_id)

    def handle(self, request):
        if (not isinstance(request, dict) or set(request) != {"action", "intent"}
                or request["action"] not in ("start", "get", "stop")
                or not isinstance(request["intent"], dict)
                or set(request["intent"]) != {f.name for f in fields(PhoneIntent)}):
            raise ValueError("invalid typed cellular request")
        intent = PhoneIntent(**request["intent"])
        validate_phone_intent(self.binding, intent)
        if self.provider is None:
            raise PhoneTransportUnavailable("no verified owned cellular transport")
        action = request["action"]
        if action == "start":
            reservation = self.ledger.reserve(self.binding, intent)
            return self._invoke("start" if reservation.created else "get",
                                reservation.receipt["call_id"], intent)
        admission_id = self.ledger.existing_admission(self.binding, intent)
        current = self._invoke("get", admission_id, intent)
        if action == "get" or current.status not in {"accepted", "ringing", "active"}:
            return current
        if current.provider_call_id is None:
            return self._unknown(admission_id)
        # Record the stop reservation before calling the exact owned provider.
        # A duplicated or ambiguous stop can only reconcile, never replay.
        if self.ledger.reserve_stop(self.binding, intent, current.provider_call_id):
            return self._invoke("stop", admission_id, intent)
        return self._invoke("get", admission_id, intent)
