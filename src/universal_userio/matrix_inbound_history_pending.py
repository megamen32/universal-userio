"""Protected, bounded incoming history replay receipts, never call admission."""

from __future__ import annotations

from contextlib import contextmanager
from dataclasses import asdict, dataclass
import fcntl
import hashlib
from itertools import islice
import json
import os
from pathlib import Path
import stat
from typing import Any, Mapping
import uuid

_NAMESPACE = ".matrix-incoming-history-v1"
_MAX_BYTES = 1024 * 1024
_LIMIT = 16
_DIR_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
_RECORD_FIELDS = (
    "call_id", "user_id", "account_ref", "matrix_user_id", "room_id", "target",
    "direction", "engine_call_id", "created_at", "status", "answered",
    "history_event_key", "history_event_at",
)
_RESULT_FIELDS = (
    "type", "state", "callId", "turns", "text",
    "cleanup_acknowledged", "local_speech_acknowledged",
)


@dataclass(frozen=True, slots=True)
class HistoryCallIdentity:
    """Original call identifiers only; this cannot be admitted as a live call."""

    room_id: str
    event_id: str
    caller: str
    call_id: str
    membership_id: str
    device_session: str

    @classmethod
    def from_call(cls, call):
        return cls(**{name: getattr(call, name) for name in cls.__slots__})

    @classmethod
    def parse(cls, value):
        if (not isinstance(value, dict) or set(value) != set(cls.__slots__)
                or any(type(v) is not str for v in value.values())
                or not value["room_id"] or not value["event_id"] or not value["caller"]):
            raise ValueError("invalid original call identity")
        return cls(**value)

    @property
    def key(self):
        return hashlib.sha256(json.dumps(
            [self.room_id, self.device_session or self.event_id, self.call_id],
            sort_keys=True).encode()).hexdigest()

    def receipt_id(self, account_ref):
        return str(uuid.uuid5(uuid.NAMESPACE_URL, "\0".join(
            [account_ref, self.room_id, self.caller,
             self.device_session or self.membership_id or self.call_id or self.event_id])))


def canonical_history_record(record):
    """The actual verified receipt fields, without unrelated response metadata."""
    if not isinstance(record, Mapping) or not isinstance(record.get("result"), Mapping):
        raise ValueError("invalid history result")
    try:
        return {**{name: record[name] for name in _RECORD_FIELDS},
                "result": {name: record["result"][name] for name in _RESULT_FIELDS}}
    except KeyError:
        raise ValueError("incomplete history result") from None


def scope_name(account, own_user_id):
    values = (account["user_id"], account["id"], account["credential_ref"], own_user_id)
    if any(type(value) is not str or not value for value in values):
        raise ValueError("invalid history scope")
    return hashlib.sha256(json.dumps(values, separators=(",", ":")).encode()).hexdigest()


def _filename(receipt_id):
    if type(receipt_id) is not str or str(uuid.UUID(receipt_id)) != receipt_id:
        raise ValueError("invalid receipt id")
    return receipt_id + ".json"


def _private_regular(descriptor):
    info = os.fstat(descriptor)
    return (stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid()
            and info.st_mode & 0o077 == 0)


def _child_directory(parent_fd, name, create):
    if create:
        try:
            os.mkdir(name, 0o700, dir_fd=parent_fd)
            os.fsync(parent_fd)
        except FileExistsError:
            pass
    descriptor = os.open(name, _DIR_FLAGS, dir_fd=parent_fd)
    info = os.fstat(descriptor)
    if info.st_uid != os.geteuid() or info.st_mode & 0o077:
        os.close(descriptor)
        raise PermissionError("history directory is not private")
    return descriptor


@contextmanager
def _locked_scope(root, scope, create):
    if create:
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
    descriptors = []
    try:
        root_fd = os.open(root, _DIR_FLAGS)
        descriptors.append(root_fd)
        namespace_fd = _child_directory(root_fd, _NAMESPACE, create)
        descriptors.append(namespace_fd)
        scope_fd = _child_directory(namespace_fd, scope, create)
        descriptors.append(scope_fd)
        flags = os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK
        lock_fd = os.open(".lock", flags | (os.O_CREAT if create else 0),
                          0o600, dir_fd=scope_fd)
        descriptors.append(lock_fd)
        if not _private_regular(lock_fd):
            raise PermissionError("history lock is not private")
        fcntl.flock(lock_fd, fcntl.LOCK_EX)
        yield scope_fd
    finally:
        for fd in reversed(descriptors):
            os.close(fd)


def _read(fd, filename):
    descriptor = os.open(filename, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    with os.fdopen(descriptor, "rb") as handle:
        if not _private_regular(handle.fileno()):
            raise PermissionError("history receipt is not private")
        raw = handle.read(_MAX_BYTES + 1)
        if len(raw) > _MAX_BYTES:
            raise ValueError("history receipt too large")
        return raw


def _publish(fd, filename, raw, *, replace=False):
    if not replace and len(raw) > _MAX_BYTES:
        raise ValueError("history receipt too large")
    temporary = ".pending-" + uuid.uuid4().hex
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                         0o600, dir_fd=fd)
    try:
        with os.fdopen(descriptor, "wb") as handle:
            handle.write(raw)
            handle.flush()
            os.fsync(handle.fileno())
        # Publish one file containing receipt and pending binding. Never
        # overwrite the first verified outcome for the same receipt identity.
        if replace:
            os.replace(temporary, filename, src_dir_fd=fd, dst_dir_fd=fd)
        else:
            os.link(temporary, filename, src_dir_fd=fd, dst_dir_fd=fd, follow_symlinks=False)
        os.fsync(fd)
    finally:
        try:
            os.unlink(temporary, dir_fd=fd)
        except FileNotFoundError:
            pass
        os.fsync(fd)


def read_compatibility(root, receipt_id):
    """Read the exact known legacy path without following a symbolic link."""
    _filename(receipt_id)
    descriptors = []
    try:
        root_fd = os.open(root, _DIR_FLAGS)
        descriptors.append(root_fd)
        child_fd = _child_directory(root_fd, receipt_id, False)
        descriptors.append(child_fd)
        record = json.loads(_read(child_fd, "call.json"))
        return ("present", record) if isinstance(record, dict) else ("invalid", None)
    except FileNotFoundError:
        return "missing", None
    except (OSError, ValueError, UnicodeError):
        return "invalid", None
    finally:
        for fd in reversed(descriptors):
            os.close(fd)


def write_compatibility(root, receipt_id, record):
    """Keep the original call.json path, but never follow a UUID directory symlink."""
    _filename(receipt_id)
    root = Path(root)
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    descriptors = []
    try:
        root_fd = os.open(root, _DIR_FLAGS)
        descriptors.append(root_fd)
        child_fd = _child_directory(root_fd, receipt_id, True)
        descriptors.append(child_fd)
        _publish(child_fd, "call.json", json.dumps(dict(record), ensure_ascii=False).encode(), replace=True)
        return root / receipt_id / "call.json"
    finally:
        for fd in reversed(descriptors):
            os.close(fd)


@dataclass(frozen=True, slots=True)
class PendingReceipt:
    receipt_id: str
    identity: HistoryCallIdentity
    record: dict[str, Any]
    digest: str


def _decode(raw, filename, account, own_user_id):
    data = json.loads(raw)
    if (not isinstance(data, dict)
            or set(data) != {"version", "credential_ref", "identity", "receipt"}
            or type(data["version"]) is not int or data["version"] != 1
            or data["credential_ref"] != account["credential_ref"]):
        raise ValueError("invalid pending history binding")
    identity = HistoryCallIdentity.parse(data["identity"])
    record = canonical_history_record(data["receipt"])
    if (record != data["receipt"] or record["user_id"] != account["user_id"]
            or record["account_ref"] != account["id"]
            or record["matrix_user_id"] != own_user_id
            or record["room_id"] != identity.room_id or record["target"] != identity.caller
            or record["call_id"] != identity.receipt_id(account["id"])
            or filename != _filename(record["call_id"])
            or record["history_event_key"] != identity.key
            or record["direction"] != "incoming"):
        raise ValueError("pending history receipt identity mismatch")
    return PendingReceipt(record["call_id"], identity, record, hashlib.sha256(raw).hexdigest())


class PendingHistoryReceipts:
    """One canonical receipt per verified call in its private account scope."""

    def __init__(self):
        self._scans = {}

    def publish(self, root, account, own_user_id, call, record):
        identity = HistoryCallIdentity.from_call(call)
        canonical = canonical_history_record(record)
        filename = _filename(canonical["call_id"])
        raw = json.dumps({
            "version": 1, "credential_ref": account["credential_ref"],
            "identity": asdict(identity), "receipt": canonical,
        }, ensure_ascii=False, allow_nan=False).encode()
        # Validate before making the canonical receipt discoverable.
        _decode(raw, filename, account, own_user_id)
        scope = scope_name(account, own_user_id)
        with _locked_scope(root, scope, True) as fd:
            try:
                raw = _read(fd, filename)
            except FileNotFoundError:
                _publish(fd, filename, raw)
            return _decode(raw, filename, account, own_user_id)

    def batch(self, root, account, own_user_id):
        scope = scope_name(account, own_user_id)
        key = (root, scope)
        try:
            with _locked_scope(root, scope, False) as fd:
                info = os.fstat(fd)
                identity = (info.st_dev, info.st_ino)
                old = self._scans.get(key)
                if old is not None and old[0] != identity:
                    self._close_scan(key)
                    old = None
                if old is None:
                    old = (identity, os.scandir(fd))
                    self._scans[key] = old
                entries = list(islice(old[1], _LIMIT))
                if len(entries) < _LIMIT:
                    self._close_scan(key)
                result = []
                for entry in entries:
                    try:
                        filename = entry.name
                        if not filename.endswith(".json") or _filename(filename[:-5]) != filename:
                            continue
                        result.append(_decode(_read(fd, filename), filename, account, own_user_id))
                    except (OSError, ValueError, UnicodeError, TypeError):
                        # A missing, symlinked, malformed or foreign entry is
                        # not authority to project or erase any other record.
                        continue
                return result
        except OSError:
            self._close_scan(key)
            return []

    def settle(self, root, account, own_user_id, item):
        scope = scope_name(account, own_user_id)
        filename = _filename(item.receipt_id)
        try:
            with _locked_scope(root, scope, False) as fd:
                raw = _read(fd, filename)
                if hashlib.sha256(raw).hexdigest() != item.digest:
                    return
                _decode(raw, filename, account, own_user_id)
                os.unlink(filename, dir_fd=fd)
                os.fsync(fd)
        except (OSError, ValueError, UnicodeError):
            return

    def _close_scan(self, key):
        previous = self._scans.pop(key, None)
        if previous is not None:
            previous[1].close()

    def close_inactive(self, active):
        for key in list(self._scans):
            if key not in active:
                self._close_scan(key)
