"""Inbound Matrix call intake inside the existing UserIO runtime.

The connected-account lifecycle already owns the managed Matrix credentials
and the voice transport to the voice host. This module adds the missing half:
it watches those accounts for an incoming MatrixRTC call addressed to the
account and hands the call to the existing control transport, which answers it
on the voice host with the existing Secretary SDK.

Admission is narrow and evidence-based: the caller is the sender of the call
notification, the room must hold exactly the called account and that caller,
and the account must be one the deployment allows. Every call is keyed by the
caller's own call event and recorded as history. Answer admission comes from the current Matrix
call membership, never from that local record.
"""
from __future__ import annotations

import hashlib
from itertools import islice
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
from .matrix_inbound_history_pending import (
    HistoryCallIdentity, PendingHistoryReceipts, canonical_history_record,
    read_compatibility, scope_name, write_compatibility,
)
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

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
    own_device_joined: bool = False

    @property
    def key(self) -> str:
        """Stable engine identity, using the session for device-scoped memberships."""
        return HistoryCallIdentity.from_call(self).key

    def receipt_id(self, account_ref: str) -> str:
        """Stable receipt identity of the original session for one account."""
        return HistoryCallIdentity.from_call(self).receipt_id(account_ref)


class MatrixCallReader:
    """Read MatrixRTC call events of one account; messages are never requested."""

    def __init__(self, homeserver: str, token: str, own_user_id: str,
                 runner: Any = _matrix_open, sync=None, own_device_id="") -> None:
        self.homeserver = homeserver.rstrip("/")
        self.token = token
        self.own_user_id = own_user_id
        self.runner = runner
        self.sync = sync
        self.own_device_id = own_device_id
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
        """Read current call memberships; historical deltas cannot authorize a call."""
        request = urllib.request.Request(
            self.homeserver + "/_matrix/client/v3/rooms/" + urllib.parse.quote(room_id, safe="")
            + "/state", headers={"Authorization": "Bearer " + self.token})
        with self.runner(request, timeout=20) as response:
            data = json.loads(response.read())
        if not isinstance(data, list):
            raise RuntimeError("invalid Matrix room state")
        return {str(event.get("state_key") or ""): event for event in data
                if isinstance(event, dict) and event.get("type") == MEMBER}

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
        live: list[InboundMatrixCall] = []
        historical: list[InboundMatrixCall] = []
        for room_id, room in rooms.items():
            if not isinstance(room, dict):
                continue
            # A ring or any RTC membership change (including our own departure)
            # is only a wakeup. Read current room state for the call decision.
            rings_for_us = any(
                isinstance(event, dict) and event.get("type") == RING
                and self.own_user_id in (((event.get("content") or {}).get("m.mentions") or {}).get("user_ids") or [])
                for event in room.get("timeline", {}).get("events", []))
            if not rings_for_us and not self._delta_members(room):
                continue
            for call in self._room_calls(str(room_id), room):
                reason = admit_call(call, own_user_id=self.own_user_id, allowed_accounts=(self.own_user_id,))
                if reason is None:
                    live.append(call)
                    if len(live) >= limit:
                        break
                elif len(historical) < limit:
                    historical.append(call)
            if len(live) >= limit:
                break
        return live + historical[:max(0, limit - len(live))], next_batch

    def _room_calls(self, room_id: str, room: Mapping[str, Any]):
        """Project current room membership, prioritizing live forms of a session."""
        current_members = self._call_members(room_id)
        own_joined = any(
            value.get("sender") == self.own_user_id
            and (not self.own_device_id or _caller_device(key, self.own_user_id) == self.own_device_id)
            and _membership_is_live(value)
            for key, value in current_members.items())
        joined = self._joined_members(room_id, room)
        signalled: set[tuple[str, str]] = set()
        for current in sorted(current_members.values(), key=lambda value: not _membership_is_live(value)):
            caller = str(current.get("sender") or "")
            if not caller or caller == self.own_user_id:
                continue
            content = _membership_content(current)
            focus = _livekit_focus(content)
            if focus is None:
                continue
            # A membership must prove its lifetime; a ring timestamp cannot.
            expires = content.get("expires")
            origin = _created_ts(current) or current.get("origin_server_ts")
            if type(expires) is not int or expires <= 0 or type(origin) is not int or origin <= 0:
                continue
            # Preserve the session identity used for stable receipts across
            # edits of the same Matrix device membership.
            session_member = self._session_member(room_id, current)
            if session_member is None or not current.get("event_id"):
                continue
            identity = _call_identity(session_member)
            if (caller, identity) in signalled:
                continue
            signalled.add((caller, identity))
            yield InboundMatrixCall(
                room_id=str(room_id),
                event_id=str(current["event_id"]),
                caller=caller,
                call_id=str(content.get("call_id") or ""),
                focus=focus,
                expires_ms=expires,
                origin_server_ts=origin,
                joined=joined,
                caller_device=_caller_device(str(current.get("state_key") or ""), caller),
                membership_id=str(content.get("membershipID") or ""),
                device_session=identity if _device_scoped_membership(current) else "",
                own_device_joined=own_joined,
            )

    def refresh(self, previous: InboundMatrixCall) -> InboundMatrixCall | None:
        """Fresh room state plus joined members for the exact prior call session."""
        for current in self._room_calls(previous.room_id, {}):
            if (current.caller == previous.caller and current.call_id == previous.call_id
                    and current.receipt_id("") == previous.receipt_id("")):
                return current
        return None


def _membership_content(member: Mapping[str, Any]) -> Mapping[str, Any]:
    value = member.get("content")
    return value if isinstance(value, Mapping) else {}


def _livekit_focus(content: Mapping[str, Any]) -> Mapping[str, Any] | None:
    foci = content.get("foci_preferred")
    if not isinstance(foci, list):
        return None
    return next((focus for focus in foci if isinstance(focus, dict) and focus.get("type") == "livekit"), None)


def _created_ts(member: Mapping[str, Any]) -> int:
    stamp = _membership_content(member).get("created_ts")
    return stamp if type(stamp) is int and stamp > 0 else 0


def _device_scoped_membership(member: Mapping[str, Any]) -> bool:
    content = _membership_content(member)
    sender = str(member.get("sender") or "")
    device = content.get("device_id") or _caller_device(str(member.get("state_key") or ""), sender)
    return bool(sender and device and content.get("membershipID") == f"{sender}:{device}")


def _continues_membership(previous: Mapping[str, Any], current: Mapping[str, Any]) -> bool:
    before = _membership_content(previous)
    after = _membership_content(current)
    start, end, expires = previous.get("origin_server_ts"), current.get("origin_server_ts"), before.get("expires")
    return bool(_livekit_focus(before) is not None
                and before.get("membershipID") == after.get("membershipID")
                and before.get("call_id") == after.get("call_id")
                and type(start) is int and start > 0 and type(end) is int
                and type(expires) is int and 0 <= end - start < expires)


def _call_identity(member: Mapping[str, Any]) -> str:
    """Identify a session from its membership, never from a ring timestamp."""
    content = _membership_content(member)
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


def _membership_is_live(member: Mapping[str, Any]) -> bool:
    content = _membership_content(member)
    expires = content.get("expires")
    origin = _created_ts(member) or member.get("origin_server_ts")
    return (_livekit_focus(content) is not None
            and type(expires) is int and expires > 0
            and type(origin) is int and origin > 0
            and time.time() <= (origin + expires) / 1000)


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
    if call.own_device_joined:
        return "already_joined"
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
    """Read a durable answer outcome for history projection only."""
    try:
        state, record = read_compatibility(root, receipt_id)
    except ValueError:
        return None
    return record if state == "present" else None


def write_receipt(root: str | Path, receipt_id: str, record: Mapping[str, Any]) -> Path:
    """Store the ordinary compatibility receipt at its original path."""
    return write_compatibility(root, receipt_id, record)


def _history_identity(record, *, account, own_user_id, call, receipt_id):
    """Validate a prior answer outcome, independently of live admission."""
    if not isinstance(record, Mapping):
        return None
    key = record.get("history_event_key")
    when = record.get("history_event_at")
    account_ref = account["id"]
    try:
        valid_time = type(when) in (float, int) and math.isfinite(when) and when > 0
    except OverflowError:
        valid_time = False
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
            or not valid_time):
        return
    engine_id = str(uuid.uuid5(uuid.NAMESPACE_URL, key))
    if (record.get("engine_call_id") != engine_id
            or not verified_answer_receipt(record.get("result"), engine_id)):
        return
    return engine_id, when


class MatrixInboundCallWorker:
    """Watch managed accounts and answer calls from current Matrix state."""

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
        self._pending_admission: dict[str, dict[str, InboundMatrixCall]] = {}
        # History-only recovery while this worker is alive, never an answer guard.
        # Each entry carries the exact previously admitted call and durable outcome.
        self._pending_history: dict[tuple[str, str], dict[str, tuple]] = {}
        self._durable_history = PendingHistoryReceipts()

    def start(self) -> None:
        self.thread = threading.Thread(target=self.run, name="userio-matrix-inbound-calls", daemon=True)
        self.thread.start()

    def _reader(self, account: Mapping[str, str], secret: Mapping[str, str]) -> MatrixCallReader:
        from .matrix_crypto import for_account, enabled_for
        return MatrixCallReader(secret["homeserver"], secret["access_token"], secret["matrix_user_id"],
                                sync=for_account(secret).poll if enabled_for(secret) else None,
                                own_device_id=secret.get("device_id", ""))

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
    # retain reader cursor, live membership admission, authorized owner pair and strict terminal receipt.
    def run(self) -> None:
        try:
            while not self.stop.is_set():
                try:
                    self.poll_once()
                except Exception as error:
                    log.warning("matrix inbound call poll failed: %s", type(error).__name__)
                self.stop.wait(self.poll_seconds)
        finally:
            self._durable_history.close_inactive(set())

    def _project_verified_history(self, record, *, account, own_user_id, call, receipt_id):
        """Return whether projection is settled (complete or permanent collision)."""
        # Old/archive-only records without a frozen identity are not a backfill source.
        identity = _history_identity(record, account=account, own_user_id=own_user_id,
                                     call=call, receipt_id=receipt_id)
        if identity is None or record.get("history_event_written") is True:
            return True
        engine_id, when = identity
        account_ref = account["id"]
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
                        return False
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
                        row = existing(connection)
                        if not matches(row):
                            return row is not None
            write_receipt(self.call_root, receipt_id, dict(record, history_event_written=True))
            return True
        except Exception as error:
            # Keep the durable verified receipt pending. The same receipt can
            # be projected on a repeat poll independently of live admission.
            log.warning("matrix inbound history projection pending: %s", type(error).__name__)
            return False

    def _attempt_verified_history(self, record, *, account, own_user_id, call, receipt_id):
        """Keep verified history retries independent of future Matrix call signals."""
        if _history_identity(record, account=account, own_user_id=own_user_id,
                             call=call, receipt_id=receipt_id) is None:
            return
        key = (account["user_id"], account["id"])
        pending = self._pending_history.setdefault(key, {})
        try:
            settled = self._project_verified_history(
                record, account=account, own_user_id=own_user_id, call=call, receipt_id=receipt_id)
        except Exception as error:
            log.warning("matrix inbound history recovery failed: %s", type(error).__name__)
            settled = False
        if settled:
            pending.pop(receipt_id, None)
        else:
            pending[receipt_id] = (account["credential_ref"], own_user_id, call, record)
        if not pending:
            self._pending_history.pop(key, None)

    def _retry_verified_history(self, account, own_user_id):
        """Revisit a bounded number of exact pending records even on quiet sync."""
        key = (account["user_id"], account["id"])
        pending = self._pending_history.get(key)
        if not pending:
            return
        # The account and credential are observed again by poll_once. The stored
        # result and frozen identity must still match; a receipt never causes a call.
        for receipt_id, (credential_ref, recorded_user, call, record) in list(islice(pending.items(), 16)):
            pending.pop(receipt_id)
            if credential_ref != account["credential_ref"] or recorded_user != own_user_id:
                continue
            current = load_receipt(self.call_root, receipt_id)
            if current is None:
                # A temporarily unreadable file remains pending at the tail.
                pending[receipt_id] = (credential_ref, recorded_user, call, record)
                continue
            if (not isinstance(current, Mapping)
                    or {k: v for k, v in current.items() if k != "history_event_written"}
                       != {k: v for k, v in record.items() if k != "history_event_written"}):
                # Do not backfill a replaced or inconsistent outcome.
                continue
            self._attempt_verified_history(current, account=account, own_user_id=own_user_id,
                                           call=call, receipt_id=receipt_id)
        if not pending:
            self._pending_history.pop(key, None)

    def _project_durable_history(self, item, account, own_user_id, *, preferred=None):
        """Reconcile the canonical receipt independently of any current call."""
        if _history_identity(item.record, account=account, own_user_id=own_user_id,
                             call=item.identity, receipt_id=item.receipt_id) is None:
            return
        state, current = read_compatibility(self.call_root, item.receipt_id)
        if state == "invalid":
            return
        matches = False
        if current is not None:
            try:
                matches = canonical_history_record(current) == item.record
            except ValueError:
                pass
            if not matches and not (
                    current.get("status") in {"unknown", "accepted"}
                    and all(current.get(field) == item.record[field] for field in
                            ("call_id", "user_id", "account_ref", "matrix_user_id",
                             "room_id", "target", "direction"))):
                # Never replace a different verified or foreign outcome.
                return
        if not matches:
            current = item.record
            if preferred is not None and canonical_history_record(preferred) == item.record:
                current = preferred
            # The canonical pending receipt already exists. This older path
            # is a compatibility copy, not part of a cross-file transaction.
            write_receipt(self.call_root, item.receipt_id, current)
        self._project_verified_history(current, account=account, own_user_id=own_user_id,
                                      call=item.identity, receipt_id=item.receipt_id)
        state, marked = read_compatibility(self.call_root, item.receipt_id)
        if (state == "present" and marked.get("history_event_written") is True
                and canonical_history_record(marked) == item.record):
            # The local history event was inserted or exactly reconciled and
            # its compatibility marker committed; clear only this exact receipt.
            self._durable_history.settle(self.call_root, account, own_user_id, item)

    def _retry_durable_history(self, account, own_user_id):
        """A bounded protected account enumeration; never invokes answers."""
        for item in self._durable_history.batch(self.call_root, account, own_user_id):
            try:
                self._project_durable_history(item, account, own_user_id)
            except Exception as error:
                log.warning("matrix durable history retry pending: %s", type(error).__name__)

    def poll_once(self) -> int:
        vault = self.vault or self._default_vault()
        answered = 0
        active_history_scopes = set()
        active_admission_scopes = set()
        for account in self._accounts():
            if self.stop.is_set():
                break
            try:
                secret = vault.load(account["credential_ref"], user_id=account["user_id"], provider="matrix")
                own_user_id = str(secret.get("matrix_user_id") or "")
                if own_user_id not in self.allowed_accounts:
                    continue
                scope = scope_name(account, own_user_id)
                active_history_scopes.add((self.call_root, scope))
                active_admission_scopes.add(scope)
                self._retry_durable_history(account, own_user_id)
                self._retry_verified_history(account, own_user_id)
                reader = self.reader_factory(account, secret)
                calls, nxt = reader.poll(self._cursors.get(account["id"]))
                self._cursors[account["id"]] = nxt
                candidates = dict(self._pending_admission.get(scope, {}))
                candidates.update((call.receipt_id(account["id"]), call) for call in calls)
                retry: dict[str, InboundMatrixCall] = {}
                self._pending_admission[scope] = retry
                for call in candidates.values():
                    reason = admit_call(call, own_user_id=own_user_id,
                                       allowed_accounts=self.allowed_accounts)
                    if reason not in (None, "call_expired", "already_joined"):
                        log.warning("matrix inbound call skipped reason=%s", reason)
                        continue
                    receipt_id = call.receipt_id(account["id"])
                    previous = load_receipt(self.call_root, receipt_id)
                    if previous is not None:
                        # Recover history independently of live answer admission.
                        self._attempt_verified_history(previous, account=account,
                            own_user_id=own_user_id, call=call, receipt_id=receipt_id)
                    if reason is not None:
                        log.warning("matrix inbound call skipped reason=%s", reason)
                        continue
                    try:
                        refreshed = reader.refresh(call)
                    except Exception as error:
                        # Only a failed read is retained; expiry and account scope
                        # are checked again before the next attempt.
                        retry[receipt_id] = call
                        log.warning("matrix current call state read pending: %s", type(error).__name__)
                        continue
                    if refreshed is None:
                        continue
                    reason = admit_call(refreshed, own_user_id=own_user_id,
                                       allowed_accounts=self.allowed_accounts)
                    if reason is not None:
                        log.warning("matrix inbound call skipped reason=%s", reason)
                        continue
                    call = refreshed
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
                    # A verified outcome is a history record, not an admission guard.
                    # Preserve its original projection identity across reanswers.
                    preserve_history = _history_identity(
                        previous, account=account, own_user_id=own_user_id,
                        call=call, receipt_id=receipt_id) is not None
                    try:
                        receipt = self.answers(request)
                    except Exception as error:
                        if not preserve_history:
                            write_receipt(self.call_root, receipt_id, dict(
                                base, status="unknown", answered=False,
                                error=type(error).__name__))
                        log.warning("matrix inbound call answer failed room=%s error=%s",
                                   call.room_id, type(error).__name__)
                        continue
                    verified = verified_answer_receipt(receipt, base["engine_call_id"])
                    record = dict(base, status="sent" if verified else "unknown",
                                  answered=verified, result=receipt)
                    if verified:
                        record.update(history_event_key=call.key, history_event_at=time.time())
                    if not preserve_history:
                        if verified:
                            # Preserve the actual verified result and original
                            # identity atomically before creating the legacy copy.
                            pending = self._durable_history.publish(
                                self.call_root, account, own_user_id, call, record)
                            self._project_durable_history(pending, account, own_user_id,
                                                          preferred=record)
                        else:
                            write_receipt(self.call_root, receipt_id, record)
                    answered += int(verified)
                    log.info("matrix inbound call handled room=%s caller=%s verified_transport=%s",
                             call.room_id, call.caller, verified)
            except Exception as error:
                log.warning("matrix inbound call account %s failed: %s", account.get("id"), type(error).__name__)
        self._pending_admission = {scope: calls for scope, calls in self._pending_admission.items()
                                   if scope in active_admission_scopes and calls}
        self._durable_history.close_inactive(active_history_scopes)
        return answered
