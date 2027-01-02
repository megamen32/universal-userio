"""Inbound Matrix call intake inside the existing UserIO runtime.

The connected-account lifecycle already owns the managed Matrix credentials
and the voice transport to the voice host. This module adds the missing half:
it watches those accounts for an incoming MatrixRTC call addressed to the
account and hands the call to the existing control transport, which answers it
on the voice host with the existing Secretary SDK.

Admission is narrow and evidence-based: the caller is the sender of the call
notification, the room must hold exactly the called account and that caller,
and the account must be one the deployment allows. Whether to answer is decided
from the live Matrix room state: the caller has a live call membership and our
own device is not already in the call. No answered-call record gates admission;
only pending local history projections are retried.
"""
from __future__ import annotations

import hashlib
import json
import logging
import math
import re
import os
import socket
import tempfile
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
    device_in_call: bool = False
    own_device: str = ""

    @property
    def key(self) -> str:
        """Stable engine identity, using the session for device-scoped memberships."""
        digest = hashlib.sha256(
            json.dumps([self.room_id, self.device_session or self.event_id, self.call_id],
                       sort_keys=True).encode()
        ).hexdigest()
        return digest

    def receipt_id(self, account_ref: str) -> str:
        """Stable identity of this call for one account.

        The identity is the call itself, not the notification: the same call
        announced again keeps the same history event id and recipient proof.
        """
        return str(uuid.uuid5(uuid.NAMESPACE_URL, "\0".join(
            [account_ref, self.room_id, self.caller,
             self.device_session or self.membership_id or self.call_id or self.event_id])))


class MatrixCallReader:
    """Read MatrixRTC call events of one account; messages are never requested."""

    def __init__(self, homeserver: str, token: str, own_user_id: str,
                 runner: Any = _matrix_open, sync=None, own_device: str = "") -> None:
        self.homeserver = homeserver.rstrip("/")
        self.token = token
        self.own_user_id = own_user_id
        self.own_device = str(own_device or "").strip()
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

    def _call_members(self, room_id: str) -> dict[str, Mapping[str, Any]]:
        """Only current room state is authoritative for live membership."""
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/rooms/" + urllib.parse.quote(room_id, safe="")
            + "/state", headers={"Authorization": "Bearer " + self.token})
        with self.runner(request, timeout=20) as response:
            data = json.loads(response.read())
        if not isinstance(data, list):
            raise RuntimeError("invalid Matrix room state")
        return {str(event.get("state_key") or ""): event for event in data
                if isinstance(event, dict) and event.get("type") == MEMBER}

    def _resolve_own_device(self) -> str:
        """Resolve the token-authenticated Matrix device for this reader and answer."""
        if self.own_device:
            return self.own_device
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/account/whoami",
            headers={"Authorization": "Bearer " + self.token})
        with self.runner(request, timeout=20) as response:
            data = json.loads(response.read())
        device = str(data.get("device_id") or "").strip() if isinstance(data, dict) else ""
        if not isinstance(data, dict) or data.get("user_id") != self.own_user_id or not device:
            raise RuntimeError("Matrix authenticated answer device is unknown")
        self.own_device = device
        return self.own_device

    def _own_device_in_call(self, members: Mapping[str, Mapping[str, Any]]) -> bool:
        """The room state says our own device already has a live call member."""
        own_device = self._resolve_own_device()
        prefix = "_" + self.own_user_id + "_"
        suffix = "_m.call"
        now_ms = int(time.time() * 1000)
        for state_key, event in members.items():
            if not state_key.startswith(prefix) or not state_key.endswith(suffix):
                continue
            if state_key[len(prefix):-len(suffix)] != own_device:
                continue
            content = event.get("content") or {}
            foci = content.get("foci_preferred")
            if not isinstance(foci, list) or not foci:
                continue
            expires = content.get("expires")
            if type(expires) is int and expires > 0:
                started = content.get("created_ts")
                if type(started) is not int or started <= 0:
                    started = int(event.get("origin_server_ts") or 0)
                if started and now_ms > started + expires:
                    continue
            return True
        return False

    def _call_member(self, room_id: str, members: Mapping[str, Mapping[str, Any]],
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
            if event.get("type") != MEMBER or str(event.get("sender") or "") != caller:
                return None
            state_key = str(event.get("state_key") or "")
            current = members.get(state_key)
            if current is None or not self._same_live_session(room_id, event, current):
                return None
            # Keep the referenced event as the session identity. Current state
            # is only the authority that this exact session is still active.
            return event
        return next((value for key, value in sorted(
            members.items(),
            key=lambda item: int(item[1].get("origin_server_ts") or 0),
            reverse=True)
            if key.startswith("_" + caller + "_")
            and str(value.get("sender") or "") == caller
            and self._same_live_session(room_id, value, value)), None)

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

    def _same_live_session(self, room_id: str, historical: Mapping[str, Any],
                           current: Mapping[str, Any]) -> bool:
        """Whether current room state still carries the referenced live call."""
        if (not historical.get("state_key")
                or historical.get("state_key") != current.get("state_key")
                or historical.get("sender") != current.get("sender")):
            return False
        content = current.get("content") or {}
        foci = content.get("foci_preferred")
        if not isinstance(foci, list) or not foci:
            return False
        historical_session = self._session_member(room_id, historical)
        current_session = self._session_member(room_id, current)
        if historical_session is None or current_session is None:
            return False
        expires = content.get("expires")
        if type(expires) is int and expires > 0:
            started = (_created_ts(current_session)
                       or int(current_session.get("origin_server_ts") or 0))
            if started <= 0 or int(time.time() * 1000) > started + expires:
                return False
        return bool(
            str((historical.get("content") or {}).get("call_id") or "")
                == str(content.get("call_id") or "")
            and _call_identity(historical_session) == _call_identity(current_session))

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
        calls: list[InboundMatrixCall] = []
        for room_id, room in rooms.items():
            if not isinstance(room, dict):
                continue
            rings: list[Mapping[str, Any]] = []
            # On startup recover from live memberships, not old rings.
            timeline = room.get("timeline", {}).get("events", []) if cursor else ()
            for event in timeline:
                if not isinstance(event, dict) or event.get("type") != RING:
                    continue
                mentions = (event.get("content") or {}).get("m.mentions") or {}
                if self.own_user_id in (mentions.get("user_ids") or []):
                    rings.append(event)
            delta_members = self._delta_members(room)
            if not rings and not delta_members:
                continue
            current_members = self._call_members(room_id)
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
                member = self._call_member(room_id, current_members, ring, caller)
                if member is None:
                    log.warning("matrix inbound call skipped reason=missing_ring_membership")
                    continue
                add_signal(caller, ring, member)
            candidates = current_members if cursor is None else delta_members
            for member in candidates.values():
                caller = str(member.get("sender") or "")
                if not caller or caller == self.own_user_id:
                    continue
                content = member.get("content") or {}
                if not content.get("foci_preferred"):
                    # A cleared membership is the end of a call, not a call.
                    continue
                state_key = str(member.get("state_key") or "")
                current = current_members.get(state_key)
                if current is None or not self._same_live_session(room_id, member, current):
                    log.warning("matrix inbound call skipped reason=membership_not_current")
                    continue
                add_signal(caller, member, member)
            if not signals:
                continue
            joined = self._joined_members(room_id, room)
            device_in_call = self._own_device_in_call(current_members)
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
                    device_in_call=device_in_call,
                    own_device=self.own_device,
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
    return (_verified_answer_ack(result, engine_call_id)
            and isinstance(result.get("text"), str) and bool(result["text"].strip()))


def _verified_answer_ack(result: Any, engine_call_id: str) -> bool:
    return (isinstance(result, Mapping)
            and result.get("type") == "receipt"
            and result.get("state") == "answered"
            and result.get("callId") == engine_call_id
            and type(result.get("turns")) is int and result["turns"] > 0
            and result.get("cleanup_acknowledged") is True
            and result.get("local_speech_acknowledged") is True)


class MatrixInboundCallWorker:
    """Watch the managed accounts and answer live incoming calls."""

    def __init__(self, service: Any, *, allowed_accounts: Sequence[str], rtc_auth_url: str,
                 control_config: str | Path = "/etc/userio-containers/matrix-call-control.json",
                 reader_factory: Any = None, answers: Any = None, vault: Any = None,
                 poll_seconds: float = DEFAULT_POLL_SECONDS) -> None:
        self.service = service
        self.allowed_accounts = tuple(allowed_accounts)
        self.rtc_auth_url = rtc_auth_url
        self.control_config = Path(control_config)
        self.reader_factory = reader_factory or self._reader
        self.answers = answers or self._answer
        self.vault = vault
        self.poll_seconds = max(1.0, float(poll_seconds))
        self.stop = threading.Event()
        self.thread: threading.Thread | None = None
        self._cursors: dict[str, str] = {}
        # A failed local insertion must not turn into a second transport answer.
        # Only unprojected, verified proofs live here; admission never reads it.
        self._pending_history: dict[tuple[str, str, str, str, str],
                                    tuple[dict[str, Any], InboundMatrixCall]] = {}

    def start(self) -> None:
        self.thread = threading.Thread(target=self.run, name="userio-matrix-inbound-calls", daemon=True)
        self.thread.start()

    def _reader(self, account: Mapping[str, str], secret: Mapping[str, str]) -> MatrixCallReader:
        from .matrix_crypto import for_account, enabled_for
        return MatrixCallReader(secret["homeserver"], secret["access_token"], secret["matrix_user_id"],
                                sync=for_account(secret).poll if enabled_for(secret) else None,
                                own_device=str(secret.get("device_id") or ""))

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
    # retain reader cursor, live call membership, authorized owner pair and strict terminal receipt.
    def run(self) -> None:
        while not self.stop.is_set():
            try:
                self.poll_once()
            except Exception as error:
                log.warning("matrix inbound call poll failed: %s", type(error).__name__)
            self.stop.wait(self.poll_seconds)

    def _project_verified_history(self, record, *, account, own_user_id, call, receipt_id) -> bool:
        """Project by event id; false means retry, true means terminal (including refusal)."""
        # Older/archive-only records have no frozen projection identity. They
        # are not a backfill source. Only admitted, verified answers are.
        if not isinstance(record, Mapping):
            return True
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
            return True
        engine_id = str(uuid.uuid5(uuid.NAMESPACE_URL, key))
        result = record.get("result")
        if (record.get("engine_call_id") != engine_id
                or not (verified_answer_receipt(result, engine_id)
                        or (record.get("spoken_text_verified") is True
                            and _verified_answer_ack(result, engine_id)))):
            return True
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
                    return False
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
                        return True
                    row = existing(connection)
                    if row is not None:
                        # An exact already-inserted event needs no ingest at all.
                        # A collision is not a request to edit any existing row.
                        if not matches(row):
                            return True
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
                            return True
                        self.service.receive(message, route_id="matrix-read-only",
                                             user_id=user_id, account_ref=account_ref)
                        if not matches(existing(connection)):
                            return False
        except Exception as error:
            # The event id makes a later projection of the same answer idempotent.
            log.warning("matrix inbound history projection pending: %s", type(error).__name__)
            return False
        return True

    @staticmethod
    def _history_binding(account) -> tuple[str, str, str]:
        return account["user_id"], account["id"], account["credential_ref"]

    def _history_outbox(self) -> Path | None:
        store = getattr(self.service, "_store", None)
        path = getattr(store, "_path", None)
        if path and not getattr(store, "_in_memory", False):
            return Path(path + ".matrix-history-outbox")
        return None

    @staticmethod
    def _projection_name(key) -> str:
        return hashlib.sha256(json.dumps(key).encode()).hexdigest() + ".json"

    def _persist_pending_history(self, key, record, call) -> None:
        root = self._history_outbox()
        if root is None:
            return
        try:
            root.mkdir(mode=0o700, exist_ok=True)
            # Only the verified proof flags and projection identity are needed;
            # never spool speech text, media details or credentials.
            evidence = {k: record["result"][k] for k in (
                "type", "state", "callId", "turns", "cleanup_acknowledged",
                "local_speech_acknowledged")}
            identity = {k: getattr(call, k) for k in (
                "room_id", "event_id", "caller", "call_id", "membership_id", "device_session")}
            with tempfile.NamedTemporaryFile(mode="w", dir=root, delete=False) as pending:
                temp = Path(pending.name)
                try:
                    json.dump([key, dict(record, result=evidence, spoken_text_verified=True),
                               identity], pending)
                    pending.flush()
                    os.fsync(pending.fileno())
                    try:
                        os.link(temp, root / self._projection_name(key))
                    except FileExistsError:
                        pass  # Keep the first frozen projection.
                    fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
                    try:
                        os.fsync(fd)
                    finally:
                        os.close(fd)
                finally:
                    temp.unlink(missing_ok=True)
        except OSError as error:
            log.warning("matrix inbound history outbox write pending: %s", type(error).__name__)

    def _restore_pending_history(self) -> None:
        root = self._history_outbox()
        if root is None:
            return
        try:
            paths = tuple(root.glob("*.json"))
        except OSError as error:
            log.warning("matrix inbound history outbox scan failed: %s", type(error).__name__)
            return
        for path in paths:
            try:
                binding, record, identity = json.loads(path.read_text())
                key = tuple(binding)
                if (len(key) != 5 or not all(isinstance(part, str) for part in key)
                        or path.name != self._projection_name(key)):
                    raise ValueError("invalid projection binding")
                self._pending_history[key] = record, InboundMatrixCall(
                    **identity, focus={}, expires_ms=0)
            except FileNotFoundError:
                continue  # Another worker completed the projection.
            except (OSError, ValueError, TypeError) as error:
                log.warning("matrix inbound history outbox read failed: %s", type(error).__name__)

    def _forget_pending_history(self, key) -> None:
        root = self._history_outbox()
        try:
            if root is not None:
                (root / self._projection_name(key)).unlink(missing_ok=True)
            self._pending_history.pop(key, None)
        except OSError as error:
            log.warning("matrix inbound history outbox cleanup pending: %s", type(error).__name__)

    def _retry_pending_history(self, account, own_user_id: str) -> None:
        binding = self._history_binding(account)
        for key, (record, call) in tuple(self._pending_history.items()):
            if key[:3] != binding:
                continue
            if (key[3] != own_user_id or own_user_id not in self.allowed_accounts
                    or self._project_verified_history(record, account=account,
                        own_user_id=own_user_id, call=call, receipt_id=key[4]) is not False):
                self._forget_pending_history(key)
            else:
                self._persist_pending_history(key, record, call)

    def poll_once(self) -> int:
        vault = self.vault or self._default_vault()
        answered = 0
        accounts = self._accounts()
        active = {self._history_binding(account) for account in accounts}
        self._restore_pending_history()
        for key in tuple(self._pending_history):
            if key[:3] not in active:
                self._forget_pending_history(key)
        for account in accounts:
            if self.stop.is_set():
                break
            try:
                secret = vault.load(account["credential_ref"], user_id=account["user_id"], provider="matrix")
                own_user_id = str(secret.get("matrix_user_id") or "")
                self._retry_pending_history(account, own_user_id)
                if own_user_id not in self.allowed_accounts:
                    continue
                reader = self.reader_factory(account, secret)
                calls, nxt = reader.poll(self._cursors.get(account["id"]))
                self._cursors[account["id"]] = nxt
                for call in calls:
                    if self.stop.is_set():
                        return answered
                    reason = admit_call(call, own_user_id=own_user_id,
                                       allowed_accounts=self.allowed_accounts)
                    if reason is not None:
                        log.warning("matrix inbound call skipped reason=%s", reason)
                        continue
                    if call.device_in_call:
                        log.warning("matrix inbound call skipped reason=device_in_call")
                        continue
                    receipt_id = call.receipt_id(account["id"])
                    request = build_answer_request(
                        call,
                        account={"id": account["id"], "matrix_user_id": own_user_id},
                        secret=secret,
                        identity={"device_id": call.own_device or secret.get("device_id", "")},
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
                    if self.stop.is_set():
                        return answered
                    try:
                        receipt = self.answers(request)
                    except Exception as error:
                        log.warning("matrix inbound call answer failed room=%s error=%s",
                                   call.room_id, type(error).__name__)
                        continue
                    verified = verified_answer_receipt(receipt, base["engine_call_id"])
                    if verified:
                        answered += 1
                        record = dict(base, status="sent", answered=True, result=receipt,
                                      history_event_key=call.key, history_event_at=time.time())
                        # Keep the first verified event identity/timestamp while
                        # its local insert is pending. This is projection only,
                        # never an admission or transport retry decision.
                        pending_key = (*self._history_binding(account), own_user_id, receipt_id)
                        if (pending_key not in self._pending_history and
                                self._project_verified_history(record, account=account,
                                    own_user_id=own_user_id, call=call, receipt_id=receipt_id) is False):
                            self._pending_history[pending_key] = record, call
                            self._persist_pending_history(pending_key, record, call)
                    log.info("matrix inbound call handled room=%s caller=%s verified_transport=%s",
                             call.room_id, call.caller, verified)
            except Exception as error:
                log.warning("matrix inbound call account %s failed: %s", account.get("id"), type(error).__name__)
        return answered
