"""Inbound Matrix call intake inside the existing UserIO runtime.

The connected-account lifecycle already owns the managed Matrix credentials
and the voice transport to the voice host. This module adds the missing half:
it watches those accounts for an incoming MatrixRTC call addressed to the
account and hands the call to the existing control transport, which answers it
on the voice host with the existing Secretary SDK.

Admission is narrow and evidence-based: the caller is the sender of the call
notification, the room must hold exactly the called account and that caller,
and the account must be one the deployment allows. Every call is keyed by the
caller's own call event and recorded in the existing durable call store, so a
keepalive, a repeated sync or a restart never answers the same call twice.
"""
from __future__ import annotations

import hashlib
import json
import logging
import math
import re
import os
import socket
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

from .rust_core_binding import CoreBindingError, configured_read_evaluator, evaluate_result

log = logging.getLogger("userio.matrix_inbound_calls")

MEMBER = "org.matrix.msc3401.call.member"
RING = "org.matrix.msc4075.rtc.notification"
CALLEE_ACTION = "matrix_answer_transport"
DEFAULT_POLL_SECONDS = 5.0
DEFAULT_LIMIT = 50
DEFAULT_CALL_ROOT = "/var/lib/universal-userio/matrix-calls"


class _RejectRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError("Matrix redirects may not forward bearer tokens")


def _matrix_open(request, timeout):
    return urllib.request.build_opener(_RejectRedirect).open(request, timeout=timeout)


@dataclass(frozen=True, slots=True)
class InboundMatrixCall:
    """One incoming MatrixRTC call addressed to the polled account."""

    room_id: str
    event_id: str
    caller: str
    call_id: str
    focus: Mapping[str, Any]
    expires_ms: int
    origin_server_ts: int = 0
    joined: tuple[str, ...] = ()
    caller_device: str = ""
    membership_id: str = ""
    device_session: str = ""

    @property
    def key(self) -> str:
        """Stable engine identity, using the session for device-scoped memberships."""
        digest = hashlib.sha256(
            json.dumps([self.room_id, self.device_session or self.event_id, self.call_id],
                       sort_keys=True).encode()
        ).hexdigest()
        return digest

    def receipt_id(self, account_ref: str) -> str:
        """Durable receipt identity of this call for one account.

        The identity is the call itself, not the notification: the same call may
        be announced again, and a restart must still find the same receipt.
        """
        return str(uuid.uuid5(uuid.NAMESPACE_URL, "\0".join(
            [account_ref, self.room_id, self.caller,
             self.device_session or self.membership_id or self.call_id or self.event_id])))


class MatrixCallReader:
    """Read MatrixRTC call events of one account; messages are never requested."""

    def __init__(self, homeserver: str, token: str, own_user_id: str,
                 runner: Any = _matrix_open, sync=None) -> None:
        self.homeserver = homeserver.rstrip("/")
        self.token = token
        self.own_user_id = own_user_id
        self.runner = runner
        self.sync = sync
        if not self.homeserver or not self.token or not self.own_user_id:
            raise ValueError("matrix call reader config incomplete")

    def _joined_members(self, room_id: str, room: Mapping[str, Any]) -> tuple[str, ...]:
        """The room's current members: the sync state first, the room view after."""
        joined = {str(event.get("state_key") or "")
                  for event in ((room.get("state") or {}).get("events") or [])
                  if isinstance(event, dict) and event.get("type") == "m.room.member"
                  and (event.get("content") or {}).get("membership") == "join"}
        if joined:
            return tuple(sorted(joined))
        # A call usually arrives without the members in this delta, so the room
        # view is the persistent source of the member set.
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/rooms/" + urllib.parse.quote(room_id, safe="")
            + "/joined_members", headers={"Authorization": "Bearer " + self.token})
        with self.runner(request, timeout=20) as response:
            data = json.loads(response.read())
        members = data.get("joined")
        if not isinstance(members, dict):
            raise RuntimeError("invalid Matrix joined members response")
        return tuple(sorted(str(key) for key in members))

    def _event(self, room_id: str, event_id: str) -> Mapping[str, Any]:
        """Read one room event by its identifier."""
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/rooms/" + urllib.parse.quote(room_id, safe="")
            + "/event/" + urllib.parse.quote(event_id, safe=""),
            headers={"Authorization": "Bearer " + self.token})
        with self.runner(request, timeout=20) as response:
            data = json.loads(response.read())
        return data if isinstance(data, dict) else {}

    @staticmethod
    def _delta_members(room: Mapping[str, Any]) -> dict[str, Mapping[str, Any]]:
        """The call memberships that this sync delta carries."""
        members: dict[str, Mapping[str, Any]] = {}
        events = list(((room.get("state") or {}).get("events") or []))
        events += list((room.get("timeline") or {}).get("events") or [])
        for event in events:
            if isinstance(event, dict) and event.get("type") == MEMBER:
                members[str(event.get("state_key") or "")] = event
        return members

    def _call_members(self, room_id: str, room: Mapping[str, Any]) -> dict[str, Mapping[str, Any]]:
        """The call memberships of the room: the delta plus the room state.

        A call membership is a state event and is published before the ring, so
        it is usually not part of the delta that carries the ring; the room
        state is the persistent source of the member set.
        """
        members = self._delta_members(room)
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/rooms/" + urllib.parse.quote(room_id, safe="")
            + "/state", headers={"Authorization": "Bearer " + self.token})
        with self.runner(request, timeout=20) as response:
            data = json.loads(response.read())
        for event in data if isinstance(data, list) else []:
            if isinstance(event, dict) and event.get("type") == MEMBER:
                members[str(event.get("state_key") or "")] = event
        return members

    def _call_member(self, room_id: str, room: Mapping[str, Any],
                     ring: Mapping[str, Any], caller: str) -> Mapping[str, Any] | None:
        """The call membership of this ring.

        The ring references its own membership event, and that exact event is
        the call of this ring. The room state is the fallback for a ring
        without a reference; the newest membership of the caller wins.
        """
        relates = (ring.get("content") or {}).get("m.relates_to") or {}
        event_id = str(relates.get("event_id") or "")
        if event_id:
            event = self._event(room_id, event_id)
            if event.get("type") == MEMBER and str(event.get("sender") or "") == caller:
                return event
        members = self._call_members(room_id, room)
        return next((value for key, value in sorted(
            members.items(),
            key=lambda item: int(item[1].get("origin_server_ts") or 0),
            reverse=True)
            if key.startswith("_" + caller + "_")
            and str(value.get("sender") or "") == caller), None)

    def _session_member(self, room_id: str, member: Mapping[str, Any]) -> Mapping[str, Any] | None:
        """Find the initial membership for a device-scoped ID without created_ts."""
        if not _device_scoped_membership(member):
            return member
        # Synapse exposes the replaced state event. Follow contiguous live
        # memberships to make the origin_server_ts fallback restart-safe.
        for _ in range(16):
            if _created_ts(member):
                return member
            previous_id = (member.get("unsigned") or {}).get("replaces_state")
            if not previous_id:
                return member
            try:
                previous = self._event(room_id, previous_id)
            except urllib.error.HTTPError as error:
                if error.code not in (403, 404):
                    raise
                return None
            if (previous.get("event_id") != previous_id or previous.get("type") != MEMBER
                    or previous.get("sender") != member.get("sender")
                    or previous.get("state_key") != member.get("state_key")):
                return None
            if not _continues_membership(previous, member):
                return member
            member = previous
        return None  # Do not answer if the session start cannot be established.

    def poll(self, cursor: str | None, *, limit: int = DEFAULT_LIMIT) -> tuple[list[InboundMatrixCall], str]:
        query = {"timeout": "0", "filter": json.dumps({"types": [MEMBER, RING]}, separators=(",", ":"))}
        if cursor:
            query["since"] = cursor
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/sync?" + urllib.parse.urlencode(query),
            headers={"Authorization": "Bearer " + self.token})
        if self.sync is not None:
            data = self.sync(cursor)
        else:
            with self.runner(request, timeout=30) as response:
                data = json.loads(response.read())
        next_batch = data.get("next_batch")
        rooms = data.get("rooms", {}).get("join", {})
        if not isinstance(next_batch, str) or not isinstance(rooms, dict):
            raise RuntimeError("invalid Matrix sync response")
        if cursor is None:
            return [], next_batch
        calls: list[InboundMatrixCall] = []
        for room_id, room in rooms.items():
            if not isinstance(room, dict):
                continue
            rings: list[Mapping[str, Any]] = []
            for event in room.get("timeline", {}).get("events", []):
                if not isinstance(event, dict) or event.get("type") != RING:
                    continue
                mentions = (event.get("content") or {}).get("m.mentions") or {}
                if self.own_user_id in (mentions.get("user_ids") or []):
                    rings.append(event)
            # The call signals of this room: a ring that mentions us, and the
            # call membership of the other participant. A real client publishes
            # the membership and no notification at all, so the membership is
            # a call signal of its own.
            signals: list[tuple[str, Mapping[str, Any], Mapping[str, Any], str]] = []
            signalled: set[tuple[str, str]] = set()
            sessions: dict[str, Mapping[str, Any] | None] = {}

            def add_signal(caller: str, event: Mapping[str, Any],
                           member: Mapping[str, Any]) -> None:
                member_id = str(member.get("event_id") or "")
                if not member_id:
                    log.warning("matrix inbound call skipped reason=missing_membership_event_id")
                    return
                if member_id not in sessions:
                    sessions[member_id] = self._session_member(room_id, member)
                session_member = sessions[member_id]
                if session_member is None:
                    log.warning("matrix inbound call skipped reason=unresolved_membership_start")
                    return
                identity = _call_identity(session_member)
                if (caller, identity) not in signalled:
                    signalled.add((caller, identity))
                    device_session = identity if _device_scoped_membership(member) else ""
                    signals.append((caller, event, member, device_session))

            for ring in rings:
                # The call notification names the caller; the call membership
                # belongs to that same caller and to no one else.
                caller = str(ring.get("sender") or "")
                member = self._call_member(room_id, room, ring, caller)
                if member is None:
                    log.warning("matrix inbound call skipped reason=missing_ring_membership")
                    continue
                add_signal(caller, ring, member)
            delta_members = self._delta_members(room)
            for member in delta_members.values():
                caller = str(member.get("sender") or "")
                if not caller or caller == self.own_user_id:
                    continue
                content = member.get("content") or {}
                if not content.get("foci_preferred"):
                    # A cleared membership is the end of a call, not a call.
                    continue
                add_signal(caller, member, member)
            if not signals:
                continue
            joined = self._joined_members(room_id, room)
            for caller, event, member, device_session in signals:
                content = member.get("content") or {}
                focus = next((item for item in content.get("foci_preferred", [])
                              if isinstance(item, dict) and item.get("type") == "livekit"), None)
                if focus is None:
                    log.warning("matrix inbound call skipped reason=no_livekit_focus")
                    continue
                calls.append(InboundMatrixCall(
                    room_id=str(room_id),
                    event_id=str(event.get("event_id") or ""),
                    caller=caller,
                    call_id=str(content.get("call_id") or ""),
                    focus=focus,
                    expires_ms=int(content.get("expires") or 0),
                    origin_server_ts=int(event.get("origin_server_ts") or 0),
                    joined=joined,
                    caller_device=_caller_device(str(member.get("state_key") or ""), caller),
                    membership_id=str(content.get("membershipID") or ""),
                    device_session=device_session,
                ))
                if len(calls) >= limit:
                    break
            if len(calls) >= limit:
                break
        return [call for call in calls if call.event_id and call.caller], next_batch


def _created_ts(member: Mapping[str, Any]) -> int:
    stamp = (member.get("content") or {}).get("created_ts")
    return stamp if type(stamp) is int and stamp > 0 else 0


def _device_scoped_membership(member: Mapping[str, Any]) -> bool:
    content = member.get("content") or {}
    sender = str(member.get("sender") or "")
    device = content.get("device_id") or _caller_device(str(member.get("state_key") or ""), sender)
    return bool(sender and device and content.get("membershipID") == f"{sender}:{device}")


def _continues_membership(previous: Mapping[str, Any], current: Mapping[str, Any]) -> bool:
    before = previous.get("content") or {}
    after = current.get("content") or {}
    start = int(previous.get("origin_server_ts") or 0)
    gap = int(current.get("origin_server_ts") or 0) - start
    return bool(before.get("foci_preferred")
                and before.get("membershipID") == after.get("membershipID")
                and before.get("call_id") == after.get("call_id")
                and start and 0 <= gap < int(before.get("expires") or 0))


def _call_identity(member: Mapping[str, Any]) -> str:
    """Identify a session from its membership, never from a ring timestamp."""
    content = member.get("content") or {}
    session = str(content.get("membershipID") or "")
    if _device_scoped_membership(member):
        started = _created_ts(member) or member.get("origin_server_ts") or member.get("event_id")
        return "device-session:" + json.dumps([session, started], separators=(",", ":"))
    if session:
        return session
    return str(member.get("state_key") or "") + ":" + str(content.get("call_id") or "")


def _caller_device(state_key: str, caller: str) -> str:
    """The caller's device from its RTC membership key."""
    prefix = "_" + caller + "_"
    if not state_key.startswith(prefix) or not state_key.endswith("_m.call"):
        return ""
    return state_key[len(prefix):-len("_m.call")]


def admit_call(call: InboundMatrixCall, *, own_user_id: str, allowed_accounts: Sequence[str],
               now: float | None = None) -> str | None:
    """Return the reason a call is refused, or None when it may be answered.

    The trusted caller is the sender of the call notification and the room must
    hold exactly the called account and that caller. An expired call, an
    unknown account or a room with other members is never answered.
    """
    if own_user_id not in allowed_accounts:
        return "account_not_allowed"
    if not call.caller or call.caller == own_user_id:
        return "caller_not_trusted"
    if set(call.joined) != {own_user_id, call.caller}:
        return "room_not_one_to_one"
    if call.expires_ms and call.origin_server_ts:
        expires_at = call.origin_server_ts / 1000 + call.expires_ms / 1000
        if (now if now is not None else time.time()) > expires_at:
            return "call_expired"
    return None


def control_socket_path(config_path: str | Path = "/etc/userio-containers/matrix-call-control.json") -> str:
    """Resolve the existing private control route of the voice host."""
    from .matrix_calls import read_private_control_route
    path = Path(config_path)
    return read_private_control_route(path, path.lstat())["socket_path"]


def build_answer_request(call: InboundMatrixCall, *, account: Mapping[str, str],
                         secret: Mapping[str, str], identity: Mapping[str, str],
                         rtc_auth_url: str, purpose: str = "") -> dict[str, Any]:
    """Build the control request that answers one admitted call on the voice host.

    The request carries the trusted caller and the room; the person identity is
    resolved by the voice host from its own verified identity registry.
    """
    if not call.caller or call.caller == account.get("matrix_user_id"):
        raise ValueError("matrix call is not addressed to the polled account")
    request = {
        "action": CALLEE_ACTION,
        "call": {
            # The wire call id stays room-scoped like the working caller, and
            # the internal engine uuid is a separate field.
            "call_id": "",
            "engine_call_id": str(uuid.uuid5(uuid.NAMESPACE_URL, call.key)),
            "room_id": call.room_id,
            "caller": call.caller,
            "caller_device": call.caller_device,
            "membership_id": call.membership_id,
            "purpose": purpose or f"Входящий Matrix-звонок от {call.caller}",
            "max_seconds": 120,
            "focus": dict(call.focus),
            "expires_ms": call.expires_ms,
        },
        "account": dict(secret, id=account["id"]),
        "identity": dict(identity),
        "rtc_auth_url": rtc_auth_url,
    }
    from .matrix_voice_recipient import bind_recipient
    bind_recipient(request['call'], receipt_id=call.receipt_id(account['id']),
                   account_ref=account['id'], token=os.environ.get('USERIO_MATRIX_NOTICE_TOKEN',''))
    return request


def answer_call(request: Mapping[str, Any], socket_path: str, *, timeout: float = 240.0) -> dict[str, Any]:
    """Send the answer request over the existing control transport."""
    payload = (json.dumps(request, ensure_ascii=False) + "\n").encode()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(timeout)
        client.connect(socket_path)
        client.sendall(payload)
        stream = client.makefile("rb")
        while True:
            line = stream.readline()
            if not line:
                break
            event = json.loads(line)
            if event.get("event") == "matrix_crypto":
                from .matrix_rtc_crypto import CryptoControl
                try:
                    response = CryptoControl(request).handle(event)
                except Exception as error:
                    response = {"type": "matrix_crypto_result", "request_id": event.get("request_id"),
                                "error": type(error).__name__}
                client.sendall((json.dumps(response) + "\n").encode())
                continue
            if event.get("type") in {"receipt", "error"}:
                return event
    return {"type": "error", "error": "no_receipt"}


def verified_answer_receipt(result: Any, engine_call_id: str) -> bool:
    """Recognize only exact local speech capture and cleanup acknowledgements.

    The voice host's receipt establishes local transport evidence, not that
    the Secretary completed a request or that both memberships were read back.
    Old, unbound, unanswered or uncertain receipts cannot establish success.
    """
    try:
        evaluator = configured_read_evaluator()
        if evaluator is not None:
            # Only these fixed fields are required by the local pure decision.
            # Do not forward arbitrary receipt metadata across the binding.
            fields = ("type", "state", "callId", "turns", "text",
                      "cleanup_acknowledged", "local_speech_acknowledged")
            receipt = {field: result.get(field) for field in fields} if isinstance(result, Mapping) else None
            decision = evaluate_result(evaluator, "matrix.verify_answer_receipt",
                                       {"receipt": receipt, "engine_call_id": engine_call_id})
            return (type(decision) is dict and set(decision) == {"verified"}
                    and decision["verified"] is True)
    except (CoreBindingError, RuntimeError, ValueError, TypeError):
        # The durable claim already fences the answer effect. Missing or
        # incompatible validation cannot publish a successful receipt.
        return False
    # Explicit Python mode remains the legacy reference/rollback only.
    return (isinstance(result, Mapping)
            and result.get("type") == "receipt"
            and result.get("state") == "answered"
            and result.get("callId") == engine_call_id
            and type(result.get("turns")) is int and result["turns"] > 0
            and isinstance(result.get("text"), str) and bool(result["text"].strip())
            and result.get("cleanup_acknowledged") is True
            and result.get("local_speech_acknowledged") is True)


def receipt_path(root: str | Path, receipt_id: str) -> Path:
    return Path(root) / receipt_id / "call.json"


def load_receipt(root: str | Path, receipt_id: str) -> dict[str, Any] | None:
    """Read an existing durable receipt; its presence means the call was handled."""
    path = receipt_path(root, receipt_id)
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def write_receipt(root: str | Path, receipt_id: str, record: Mapping[str, Any]) -> Path:
    """Store the durable receipt of one handled call in the existing call store."""
    folder = Path(root) / receipt_id
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = folder / "call.json"
    temporary = folder / (".call-" + uuid.uuid4().hex)
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
        json.dump(dict(record), handle, ensure_ascii=False)
        handle.flush()
        os.fsync(handle.fileno())
    os.replace(temporary, path)
    return path


def _sync_directory(path: Path) -> None:
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def claim_receipt(root: str | Path, receipt_id: str, record: Mapping[str, Any]) -> Path:
    """Publish one exclusive, complete and durable claim before any answer.

    An existing call.json (including an unreadable one) is never replaced by
    a claim. Only the successful claimant may later settle its own receipt.
    """
    folder = Path(root) / receipt_id
    missing = []
    directory = folder
    while not directory.exists():
        missing.append(directory)
        directory = directory.parent
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    for directory in reversed(missing):
        _sync_directory(directory.parent)
    path = folder / "call.json"
    temporary = folder / (".claim-" + uuid.uuid4().hex)
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            json.dump(dict(record, status="accepted", claimed_at=time.time()), handle, ensure_ascii=False)
            handle.flush()
            os.fsync(handle.fileno())
        # Atomic publication without replacement, on the same filesystem.
        os.link(temporary, path, follow_symlinks=False)
        _sync_directory(folder)
        _sync_directory(folder.parent)
    finally:
        temporary.unlink(missing_ok=True)
    return path


def _inbound_intake_action(reason: str | None, receipt_present: bool, stopping: bool) -> str:
    # Only an admitted or expired one-to-one call reaches this pure decision.
    if reason not in (None, "call_expired"):
        raise ValueError("matrix_call_intake_not_admitted")
    eligibility = "eligible" if reason is None else "expired"
    expected = ("stop" if stopping else "project_previous" if receipt_present
                else "refuse" if reason is not None else "claim")
    evaluator = configured_read_evaluator()
    if evaluator is None:  # explicit Python rollback (REMOVE_AFTER 2027-03-07)
        return expected
    result = evaluate_result(evaluator, "matrix.plan_inbound_intake",
                             {"eligibility": eligibility, "receipt_present": receipt_present,
                              "stopping": stopping})
    # The effect boundary must never claim a call on an incompatible plan.
    if type(result) is not dict or set(result) != {"action"} or result.get("action") != expected:
        raise ValueError("invalid_core_response")
    return result["action"]


def _inbound_checkpoint_advance(all_processed: bool, stopping: bool) -> bool:
    expected = all_processed and not stopping
    evaluator = configured_read_evaluator()
    if evaluator is None:  # explicit Python rollback (REMOVE_AFTER 2027-03-07)
        return expected
    result = evaluate_result(evaluator, "matrix.plan_inbound_checkpoint",
                             {"all_processed": all_processed, "stopping": stopping})
    # The opaque sync token stays at the caller; an incompatible plan cannot
    # move it past an unresolved item.
    if type(result) is not dict or set(result) != {"advance"} or result.get("advance") is not expected:
        raise ValueError("invalid_core_response")
    return result["advance"]


class MatrixInboundCallWorker:
    """Watch the managed accounts and answer an incoming call once."""

    def __init__(self, service: Any, *, allowed_accounts: Sequence[str], rtc_auth_url: str,
                 call_root: str | Path = DEFAULT_CALL_ROOT,
                 control_config: str | Path = "/etc/userio-containers/matrix-call-control.json",
                 reader_factory: Any = None, answers: Any = None, vault: Any = None,
                 poll_seconds: float = DEFAULT_POLL_SECONDS) -> None:
        self.service = service
        self.allowed_accounts = tuple(allowed_accounts)
        self.rtc_auth_url = rtc_auth_url
        self.call_root = Path(call_root)
        self.control_config = Path(control_config)
        self.reader_factory = reader_factory or self._reader
        self.answers = answers or self._answer
        self.vault = vault
        self.poll_seconds = max(1.0, float(poll_seconds))
        self.stop = threading.Event()
        self.thread: threading.Thread | None = None
        self._cursors: dict[str, str] = {}

    def start(self) -> None:
        self.thread = threading.Thread(target=self.run, name="userio-matrix-inbound-calls", daemon=True)
        self.thread.start()

    def _reader(self, account: Mapping[str, str], secret: Mapping[str, str]) -> MatrixCallReader:
        from .matrix_crypto import for_account, enabled_for
        return MatrixCallReader(secret["homeserver"], secret["access_token"], secret["matrix_user_id"],
                                sync=for_account(secret).poll if enabled_for(secret) else None)

    def _accounts(self) -> list[Mapping[str, str]]:
        with self.service._store._lock:
            rows = [dict(row) for row in self.service._store._connection.execute(
                """SELECT user_id,id,provider,credential_ref FROM provider_accounts
                   WHERE enabled=1 AND provider='matrix' AND credential_ref LIKE 'connector:%'
                   ORDER BY user_id,id""")]
        return rows

    def _answer(self, request: Mapping[str, Any]) -> dict[str, Any]:
        return answer_call(request, control_socket_path(self.control_config))

    @staticmethod
    def _default_vault():
        from .account_connections import ConnectorSecrets
        return ConnectorSecrets()

    # REMOVE_AFTER 2027-03-07: replace the Python inbound poll/answer dispatcher with the registered Matrix call-event consumer;
    # retain reader cursor, durable answer claims, authorized owner pair and strict terminal receipt.
    def run(self) -> None:
        while not self.stop.is_set():
            try:
                self.poll_once()
            except Exception as error:
                log.warning("matrix inbound call poll failed: %s", type(error).__name__)
            self.stop.wait(self.poll_seconds)

    def _project_verified_history(self, record, *, account, own_user_id, call, receipt_id):
        """Project the exact new receipt locally; never answer again or infer archive completion."""
        # Older/archive-only records have no frozen projection identity. They
        # are not a backfill source. Only new admitted, verified receipts are.
        if not isinstance(record, Mapping) or record.get("history_event_written") is True:
            return
        key = record.get("history_event_key")
        when = record.get("history_event_at")
        account_ref = account["id"]
        if (not account_ref.startswith("matrix:")
                or record.get("status") != "sent" or record.get("answered") is not True
                or record.get("call_id") != receipt_id
                or receipt_id != call.receipt_id(account_ref)
                or record.get("user_id") != account["user_id"]
                or record.get("account_ref") != account_ref
                or record.get("matrix_user_id") != own_user_id
                or record.get("room_id") != call.room_id
                or record.get("target") != call.caller
                or record.get("direction") != "incoming"
                or not isinstance(key, str) or not re.fullmatch(r"[0-9a-f]{64}", key)
                or type(when) not in (float, int) or not math.isfinite(when) or when <= 0):
            return
        engine_id = str(uuid.uuid5(uuid.NAMESPACE_URL, key))
        if (record.get("engine_call_id") != engine_id
                or not verified_answer_receipt(record.get("result"), engine_id)):
            return
        # Same local native history entry point as the outgoing Matrix manager.
        # The receipt proves an answered transport, not completed recording.
        from .contracts import InboxMessage
        event_id = "matrixcall-" + receipt_id + "-answered"
        body = "Входящий звонок принят через Matrix"
        message = InboxMessage(
            account_ref, event_id, engine_id, body, when, peer_id=call.room_id,
            sender_name="Matrix", conversation_kind="direct",
            direction="system", reconciliation=True)
        user_id = account["user_id"]
        store = self.service._store

        def existing(connection):
            # Include tombstones: the ordinary public message reader hides
            # them and a duplicate ingest must not modify or revive one.
            return connection.execute("""
                SELECT m.sender,m.body,m.direction,m.received_at,m.deleted_at,
                       c.source conversation_source,c.account_ref,c.peer_id
                FROM messages m LEFT JOIN conversations c
                    ON c.user_id=m.user_id AND c.id=m.conversation_id
                WHERE m.user_id=? AND m.source=? AND m.message_id=?
                """, (user_id, account_ref, event_id)).fetchone()

        def matches(row):
            return (row is not None and row["deleted_at"] is None
                    and row["sender"] == engine_id and row["body"] == body
                    and row["direction"] == "system" and row["received_at"] == when
                    and row["conversation_source"] == account_ref
                    and row["account_ref"] == account_ref and row["peer_id"] == call.room_id)

        try:
            # The normal ingest path may update a duplicate message. Acquire
            # the SQLite writer fence BEFORE checking its primary key. The
            # same connection's native receive/ingest uses this transaction;
            # its inner connection context commits only after the insert.
            with store._lock:
                connection = store._connection
                # Never borrow or roll back an unrelated open transaction
                # (e.g. the index batch has written state but not committed).
                # Enter the rollback/commit context only after our own BEGIN
                # succeeded, so a failed BEGIN does not own another transaction.
                if connection.in_transaction:
                    return
                connection.execute("BEGIN IMMEDIATE")
                with connection:
                    owned = connection.execute("""
                        SELECT 1 FROM provider_accounts
                        WHERE user_id=? AND id=? AND provider='matrix' AND enabled=1
                          AND can_read=1 AND credential_ref=?
                        """,(user_id,account_ref,account["credential_ref"])).fetchone()
                    policy = store.policy_for(message, fallback_route_id="matrix-read-only", user_id=user_id)
                    if owned is None or not store.route_allowed(
                            user_id=user_id, source=account_ref, route_id=policy.route_id):
                        return
                    row = existing(connection)
                    if row is not None:
                        # An exact already-inserted event needs no ingest at all.
                        # A collision is not a request to edit any existing row.
                        if not matches(row):
                            return
                    else:
                        # Protect the existing conversation identity too; route
                        # resolution must never attach this event to a foreign chat.
                        from .contact_keys import peer_conversation_key
                        from .rust_core_binding import store_read_evaluator
                        conversation_key = peer_conversation_key(
                            account_ref, account_ref, call.room_id, engine_id,
                            evaluator=store_read_evaluator(store))
                        conversation_id = store.conversation_id_for_key(conversation_key, user_id=user_id)
                        conversation_id = conversation_id or "conv_" + hashlib.sha256(
                            user_id.encode()+bytes([0])+conversation_key.encode()).hexdigest()[:24]
                        conversation = connection.execute("""
                            SELECT source,account_ref,peer_id FROM conversations
                            WHERE user_id=? AND id=?
                            """,(user_id,conversation_id)).fetchone()
                        if conversation is not None and (
                                conversation["source"] != account_ref
                                or conversation["account_ref"] != account_ref
                                or conversation["peer_id"] != call.room_id):
                            return
                        self.service.receive(message, route_id="matrix-read-only",
                                             user_id=user_id, account_ref=account_ref)
                        if not matches(existing(connection)):
                            return
            write_receipt(self.call_root, receipt_id, dict(record, history_event_written=True))
        except Exception as error:
            # Keep the durable verified receipt pending. The same receipt can
            # be projected on a repeat poll, never retriggering the answer.
            log.warning("matrix inbound history projection pending: %s", type(error).__name__)

    def poll_once(self) -> int:
        vault = self.vault or self._default_vault()
        answered = 0
        for account in self._accounts():
            if self.stop.is_set():
                break
            try:
                secret = vault.load(account["credential_ref"], user_id=account["user_id"], provider="matrix")
                own_user_id = str(secret.get("matrix_user_id") or "")
                if own_user_id not in self.allowed_accounts:
                    continue
                reader = self.reader_factory(account, secret)
                calls, nxt = reader.poll(self._cursors.get(account["id"]))
                all_processed = True
                for call in calls:
                    if self.stop.is_set():
                        return answered
                    try:
                        reason = admit_call(call, own_user_id=own_user_id,
                                           allowed_accounts=self.allowed_accounts)
                        if reason not in (None, "call_expired"):
                            log.info("matrix inbound call refused room=%s reason=%s", call.room_id, reason)
                            continue
                        receipt_id = call.receipt_id(account["id"])
                        previous = load_receipt(self.call_root, receipt_id)
                        action = _inbound_intake_action(reason, previous is not None, self.stop.is_set())
                        if action == "stop":
                            return answered
                        if action == "project_previous":
                            log.warning("matrix inbound call skipped reason=existing_receipt receipt=%s",
                                        receipt_id)
                            # An exact new verified receipt may need local projection,
                            # even after expiry; an existing call is never reanswered.
                            self._project_verified_history(previous, account=account,
                                own_user_id=own_user_id, call=call, receipt_id=receipt_id)
                            continue
                        if action == "refuse":
                            log.info("matrix inbound call refused room=%s reason=%s", call.room_id, reason)
                            continue
                        request = build_answer_request(
                            call,
                            account={"id": account["id"], "matrix_user_id": own_user_id},
                            secret=secret, identity={"device_id": secret.get("device_id", "")},
                            rtc_auth_url=self.rtc_auth_url)
                        base = {
                            "call_id": receipt_id,
                            "user_id": account["user_id"],
                            "account_ref": account["id"],
                            "matrix_user_id": own_user_id,
                            "room_id": call.room_id,
                            "target": call.caller,
                            "direction": "incoming",
                            "engine_call_id": request['call']['engine_call_id'],
                            "created_at": time.time(),
                        }
                        # The claim lands before the external answer, so a crash in
                        # the middle of the call can never replay it.
                        if self.stop.is_set():
                            return answered
                        try:
                            claim_receipt(self.call_root, receipt_id, base)
                        except FileExistsError:
                            # Another claimant won, or an existing unreadable claim
                            # still fences the effect. Do not lose other calls in
                            # this sync just because this call was already handled.
                            previous = load_receipt(self.call_root, receipt_id)
                            if previous is not None and not self.stop.is_set():
                                self._project_verified_history(previous, account=account,
                                    own_user_id=own_user_id, call=call, receipt_id=receipt_id)
                            continue
                        if self.stop.is_set():
                            write_receipt(self.call_root, receipt_id, dict(
                                base, status="unknown", answered=False,
                                error="worker_stopping_before_answer", claimed_at=time.time()))
                            return answered
                        try:
                            receipt = self.answers(request)
                        except Exception as error:
                            write_receipt(self.call_root, receipt_id, dict(
                                base, status="unknown", answered=False,
                                error=type(error).__name__, claimed_at=time.time()))
                            log.warning("matrix inbound call answer failed room=%s error=%s",
                                       call.room_id, type(error).__name__)
                            continue
                        verified = verified_answer_receipt(receipt, base["engine_call_id"])
                        record = dict(base, status="sent" if verified else "unknown",
                                      answered=verified, result=receipt)
                        if verified:
                            record.update(history_event_key=call.key, history_event_at=time.time())
                        write_receipt(self.call_root, receipt_id, record)
                        answered += int(verified)
                        if verified:
                            self._project_verified_history(record, account=account,
                                own_user_id=own_user_id, call=call, receipt_id=receipt_id)
                        log.info("matrix inbound call handled room=%s caller=%s verified_transport=%s",
                                 call.room_id, call.caller, verified)
                    except Exception as error:
                        # Keep the original cursor for unresolved items, but a
                        # different call in this sync still gets its chance.
                        # Completed/unknown answers retain their durable claim,
                        # so replaying this batch cannot answer them again.
                        all_processed = False
                        log.warning("matrix inbound call item failed: %s", type(error).__name__)
                if (_inbound_checkpoint_advance(all_processed, self.stop.is_set())
                        and not self.stop.is_set()):
                    self._cursors[account["id"]] = nxt
            except Exception as error:
                log.warning("matrix inbound call account %s failed: %s", account.get("id"), type(error).__name__)
        return answered
