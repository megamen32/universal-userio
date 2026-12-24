"""Internal cellular reservation contract, not a dialer or public MCP capability.

A legacy AgentCall prepare request generates a new provider UUID and has no
caller-owned start/get/stop receipt. This ledger records a stable reservation
*before* any future typed provider admission. It never dispatches or claims an
answered call. Reopening any reservation is uncertain and cannot authorize a
second dispatch. A separate, verified provider contract must supply owned
status and stop semantics before this module can be wired to a call surface.
"""
from __future__ import annotations

from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import time
import uuid


_MAX_RECORD_BYTES = 16384
_TARGET = re.compile(r"\+[1-9][0-9]{7,14}")
_REQUEST_ID = re.compile(r"[A-Za-z0-9_.:-]{16,128}")


class PhoneTransportUnavailable(RuntimeError):
    """No owned cellular provider operation has been verified."""


@dataclass(frozen=True)
class PhoneBinding:
    """Exact binding from protected operator configuration, never from MCP."""

    owner_user_id: str
    account_ref: str
    target: str


@dataclass(frozen=True)
class PhoneIntent:
    user_id: str
    account_ref: str
    target: str
    purpose: str
    request_id: str
    confirm: bool = False
    greeting: str = ""
    max_seconds: int = 120


@dataclass(frozen=True)
class PhoneReservation:
    created: bool
    receipt: dict


def _bounded_label(value, maximum):
    return (isinstance(value, str) and 0 < len(value) <= maximum
            and bool(value.strip()) and not any(ord(c) < 32 for c in value))


def _canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":")).encode("utf-8")


def validate_phone_intent(binding: PhoneBinding, intent: PhoneIntent):
    """Pure exact-match validation; no normalization, discovery or fallback."""
    if (not _bounded_label(binding.owner_user_id, 128)
            or not _bounded_label(binding.account_ref, 128)
            or not isinstance(binding.target, str)
            or not _TARGET.fullmatch(binding.target)):
        raise PermissionError("protected phone binding is invalid")
    if (intent.confirm is not True
            or not isinstance(intent.target, str) or not _TARGET.fullmatch(intent.target)
            or not isinstance(intent.request_id, str) or not _REQUEST_ID.fullmatch(intent.request_id)
            or not _bounded_label(intent.purpose, 500)
            or not isinstance(intent.greeting, str) or len(intent.greeting) > 1000
            or type(intent.max_seconds) is not int or not 30 <= intent.max_seconds <= 600):
        raise ValueError("invalid cellular admission or missing explicit confirmation")
    if (intent.user_id, intent.account_ref, intent.target) != (
            binding.owner_user_id, binding.account_ref, binding.target):
        raise PermissionError("phone owner, account or target binding mismatch")
    call_id = str(uuid.uuid5(uuid.NAMESPACE_URL,
                             "userio:phone:" + _canonical([intent.user_id, intent.request_id]).decode()))
    # Keep only the private intent fingerprint. The dial target and spoken text
    # are not copied into the ledger or returned by receipt inspection.
    fingerprint = hashlib.sha256(_canonical([
        intent.user_id, intent.account_ref, intent.target, intent.purpose,
        intent.greeting, intent.max_seconds,
    ])).hexdigest()
    return call_id, fingerprint


def _private_directory(metadata):
    return (stat.S_ISDIR(metadata.st_mode) and metadata.st_uid == os.geteuid()
            and not metadata.st_mode & 0o077)


def _private_file(metadata):
    return (stat.S_ISREG(metadata.st_mode) and metadata.st_uid == os.geteuid()
            and not metadata.st_mode & 0o077 and metadata.st_size <= _MAX_RECORD_BYTES)


class PhoneAdmissionLedger:
    """Atomic no-overwrite reservation; no provider implementation or live I/O."""

    def __init__(self, root: Path):
        self.root = Path(root)
        self.root.mkdir(mode=0o700, exist_ok=True)
        if not _private_directory(self.root.lstat()):
            raise PermissionError("phone admission directory must be private and service owned")

    @contextmanager
    def _directory(self):
        descriptor = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            if not _private_directory(os.fstat(descriptor)):
                raise PermissionError("phone admission directory must be private and service owned")
            yield descriptor
        finally:
            os.close(descriptor)

    @staticmethod
    def _read(directory, call_id):
        descriptor = os.open(call_id + ".json",
                             os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                             dir_fd=directory)
        with os.fdopen(descriptor, "rb") as stream:
            if not _private_file(os.fstat(stream.fileno())):
                raise PermissionError("phone admission receipt must be private and service owned")
            raw = stream.read(_MAX_RECORD_BYTES + 1)
        if len(raw) > _MAX_RECORD_BYTES:
            raise ValueError("phone admission receipt is too large")
        record = json.loads(raw)
        fields = {"version", "call_id", "owner_user_id", "account_ref", "fingerprint", "created_at"}
        if (not isinstance(record, dict) or set(record) != fields
                or type(record["version"]) is not int or record["version"] != 1 or record["call_id"] != call_id
                or not _bounded_label(record["owner_user_id"], 128)
                or not _bounded_label(record["account_ref"], 128)
                or not isinstance(record["fingerprint"], str)
                or not re.fullmatch(r"[a-f0-9]{64}", record["fingerprint"])
                or type(record["created_at"]) not in {int, float}):
            raise ValueError("invalid phone admission receipt")
        return record

    @staticmethod
    def _receipt(record, *, created=False):
        return {
            "call_id": record["call_id"],
            "account_ref": record["account_ref"],
            "status": "reserved" if created else "unknown",
            "provider_contacted": None,
            "created_at": record["created_at"],
        }

    @staticmethod
    def _publish(directory, record):
        temporary = ".reservation-" + uuid.uuid4().hex
        descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                             mode=0o600, dir_fd=directory)
        try:
            with os.fdopen(descriptor, "wb") as stream:
                stream.write(_canonical(record))
                stream.flush()
                os.fsync(stream.fileno())
            try:
                # Hard-link the complete record only if no prior request won.
                # Unlike replace(), link() never overwrites a prior receipt.
                os.link(temporary, record["call_id"] + ".json", src_dir_fd=directory,
                        dst_dir_fd=directory, follow_symlinks=False)
            except FileExistsError:
                return False
            os.fsync(directory)
            return True
        finally:
            os.unlink(temporary, dir_fd=directory)

    def reserve(self, binding: PhoneBinding, intent: PhoneIntent):
        call_id, fingerprint = validate_phone_intent(binding, intent)
        record = {
            "version": 1, "call_id": call_id, "owner_user_id": intent.user_id,
            "account_ref": intent.account_ref, "fingerprint": fingerprint,
            "created_at": time.time(),
        }
        with self._directory() as directory:
            if self._publish(directory, record):
                return PhoneReservation(True, self._receipt(record, created=True))
            previous = self._read(directory, call_id)
            if (previous["owner_user_id"] != intent.user_id
                    or previous["account_ref"] != intent.account_ref
                    or previous["fingerprint"] != fingerprint):
                raise ValueError("request ID already belongs to a different phone admission")
            return PhoneReservation(False, self._receipt(previous))

    def get(self, call_id, user_id):
        try:
            normalized_id = str(uuid.UUID(call_id))
        except (ValueError, TypeError, AttributeError):
            raise KeyError("phone admission not found") from None
        with self._directory() as directory:
            try:
                record = self._read(directory, normalized_id)
            except FileNotFoundError:
                raise KeyError("phone admission not found") from None
        if record["owner_user_id"] != user_id:
            raise KeyError("phone admission not found")
        return self._receipt(record)

    def stop(self, call_id, user_id):
        self.get(call_id, user_id)
        raise PhoneTransportUnavailable("cellular provider has no verified owned stop contract")


@dataclass(frozen=True)
class PhoneProviderReceipt:
    """Redacted provider evidence, not proof merely from a local reservation."""

    admission_id: str
    provider_call_id: str | None
    status: str
    provider_contacted: bool | None
    ended: bool


def validate_phone_provider_receipt(binding, intent, value, *, expected_provider_call_id=None):
    """Validate typed voice-side evidence before projecting an owned receipt."""
    admission_id, _ = validate_phone_intent(binding, intent)
    fields = {
        "admission_id", "owner_user_id", "account_ref", "target",
        "provider_call_id", "status", "provider_contacted", "ended",
    }
    if not isinstance(value, dict) or set(value) != fields:
        raise ValueError("invalid cellular provider receipt schema")
    if (value["admission_id"], value["owner_user_id"], value["account_ref"], value["target"]) != (
            admission_id, binding.owner_user_id, binding.account_ref, binding.target):
        raise PermissionError("cellular provider receipt identity mismatch")
    provider_id = value["provider_call_id"]
    if provider_id is not None:
        try:
            if str(uuid.UUID(provider_id)) != provider_id:
                raise ValueError
        except (ValueError, TypeError, AttributeError):
            raise ValueError("invalid cellular provider call ID") from None
    if expected_provider_call_id is not None and provider_id != expected_provider_call_id:
        raise ValueError("cellular provider call ID changed")
    status = value["status"]
    if not isinstance(status, str):
        raise ValueError("invalid cellular provider receipt status")
    contacted, ended = value["provider_contacted"], value["ended"]
    if type(ended) is not bool or contacted is not None and type(contacted) is not bool:
        raise ValueError("invalid cellular provider delivery evidence")
    active = {"accepted", "ringing", "active"}
    terminal = {"completed", "unanswered", "stopped", "failed"}
    if status in active:
        valid = contacted is True and not ended and provider_id is not None
    elif status in terminal:
        valid = contacted is True and ended and provider_id is not None
    elif status == "unknown":
        valid = contacted is not False and not ended
    elif status == "not_admitted":
        valid = contacted is False and not ended and provider_id is None
    else:
        valid = False
    if not valid:
        raise ValueError("inconsistent cellular provider delivery evidence")
    return PhoneProviderReceipt(admission_id, provider_id, status, contacted, ended)
