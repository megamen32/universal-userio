"""Receive-only MatrixRTC recording over the account's existing trusted focus."""
from __future__ import annotations

import asyncio
import os
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit

from .account_connections import ConnectorSecrets
from .matrix_calls import request_json

MEMBER = "org.matrix.msc3401.call.member"
LABEL = "UserIO recorder"


class RecordingRefused(RuntimeError):
    """The recorder did not attempt to enter the call."""


def _sdk():
    from livekit import rtc
    return rtc


def trusted_url(value, *, scheme):
    parts = urlsplit(value)
    if (parts.scheme != scheme or not parts.hostname or parts.username is not None
            or parts.query or parts.fragment):
        raise RecordingRefused("invalid MatrixRTC transport URL")
    return value


def owned_account(store, owner, ref):
    account = next((a for a in store.accounts(user_id=owner)
                    if a["id"] == ref and a["provider"] == "matrix" and a["enabled"]), None)
    if account is None:
        raise PermissionError("Matrix account is not owned or enabled")
    return account


def active_membership(event, now_ms):
    content = event.get("content") or {}
    ts, ttl = event.get("origin_server_ts"), content.get("expires")
    return (event.get("type") == MEMBER and content.get("application") == "m.call"
            and content.get("scope") == "m.room" and content.get("call_id") == ""
            and isinstance(ts, int) and isinstance(ttl, int) and 0 <= now_ms - ts < ttl)


def select_focus(events, *, own, state_key, joined, room_id, auth_url, now_ms):
    if any(event.get("type") == "m.room.encryption" for event in events):
        raise RecordingRefused("encrypted group recording is not supported")
    active = [event for event in events if active_membership(event, now_ms)]
    if any(event.get("state_key") == state_key for event in active):
        raise RecordingRefused("Matrix device is already in this call")
    remotes = [event for event in active if event.get("sender") in joined and event["sender"] != own]
    if not remotes:
        raise RecordingRefused("no active MatrixRTC group call")
    # Same focus selection used by the participating MatrixRTC clients.
    oldest = min(remotes, key=lambda event: event["origin_server_ts"])
    focus = next((f for f in oldest["content"].get("foci_preferred", [])
                  if f.get("type") == "livekit"), {})
    if (focus.get("livekit_alias") != room_id
            or str(focus.get("livekit_service_url", "")).rstrip("/") != auth_url):
        raise RecordingRefused("active MatrixRTC focus does not match the configured route")
    return {"type": "livekit", "livekit_service_url": auth_url, "livekit_alias": room_id}


def end_reason(*, stopped, empty, elapsed, max_seconds):
    if stopped:
        return "stop"
    if empty:
        return "empty"
    if elapsed >= max_seconds:
        return "limit"
    return None


class MatrixRTCRecordingRoom:
    """One capture invocation; the caller owns the job, files and transcription."""

    def __init__(self, account, owner, *, auth_url=None):
        self.secret = ConnectorSecrets().load(account["credential_ref"], user_id=owner, provider="matrix")
        self.base = self.secret["homeserver"].rstrip("/")
        self.auth_url = auth_url

    def _api(self, path, *, method="GET", data=None):
        return request_json(self.base + path, self.secret["access_token"], data, method)

    def _whoami(self):
        result = self._api("/_matrix/client/v3/account/whoami")
        user, device = result.get("user_id"), result.get("device_id")
        if user != self.secret["matrix_user_id"] or not isinstance(device, str) or not device:
            raise RecordingRefused("Matrix recorder identity does not match the owned session")
        return user, device

    @staticmethod
    def _room_path(room_id):
        return "/_matrix/client/v3/rooms/" + quote(room_id, safe="")

    @staticmethod
    def _member_path(room_path, state_key):
        return room_path + "/state/" + MEMBER + "/" + quote(state_key, safe="")

    def reconcile(self, record, lease):
        """Read back and clear only our exact membership, never attempt to join."""
        own, device = self._whoami()
        if lease != {"user": own, "device": device}:
            raise RuntimeError("Matrix recorder session changed; membership cannot be cleared")
        path = self._member_path(self._room_path(record["room_id"]), f"_{own}_{device}_m.call")
        try:
            content = self._api(path)
        except HTTPError as error:
            if error.code == 404:
                return
            raise
        if content.get("membershipID") != record["id"]:
            return
        try:
            self._api(path, method="PUT", data={})
        except (OSError, ValueError):
            # A lost acknowledgement isn't a reason to clear the state again.
            pass
        if self._api(path).get("membershipID") == record["id"]:
            raise RuntimeError("Matrix recorder membership still present")

    def capture(self, record, *, stopping, append, ready, journal):
        return asyncio.run(self._capture(record, stopping, append, ready, journal))

    async def _capture(self, record, stopping, append, ready, journal):
        rtc = _sdk()
        auth_url = trusted_url(self.auth_url or os.environ.get("USERIO_MATRIX_RTC_AUTH_URL", ""),
                               scheme="https").rstrip("/")
        room_id = record["room_id"]
        room_path = self._room_path(room_id)
        own, device = await asyncio.to_thread(self._whoami)
        joined = (await asyncio.to_thread(self._api, room_path + "/joined_members")).get("joined")
        if not isinstance(joined, dict) or own not in joined:
            raise RecordingRefused("Matrix account is not joined to the room")
        events = await asyncio.to_thread(self._api, room_path + "/state")
        key = f"_{own}_{device}_m.call"
        focus = select_focus(events, own=own, state_key=key, joined=joined, room_id=room_id,
                             auth_url=auth_url, now_ms=int(time.time() * 1000))
        if stopping():
            return "stop"
        openid = await asyncio.to_thread(self._api,
            "/_matrix/client/v3/user/" + quote(own, safe="") + "/openid/request_token",
            method="POST", data={})
        ticket = await asyncio.to_thread(request_json, auth_url + "/sfu/get", "",
            {"room": room_id, "openid_token": openid, "device_id": device}, "POST")
        url = trusted_url(ticket["url"], scheme="wss")
        if stopping():
            return "stop"

        room = rtc.Room()
        tasks = set()
        errors = []
        disconnected = asyncio.Event()
        allowed = asyncio.Event()
        membership = self._member_path(room_path, key)
        lease = {"user": own, "device": device}
        connect_attempted = False
        member_attempted = False

        async def receive(track, publication, participant):
            await allowed.wait()
            if publication.encryption_type != rtc.EncryptionType.NONE:
                raise RuntimeError("cannot capture an encrypted MatrixRTC track")
            stream = rtc.AudioStream(track, sample_rate=16000, num_channels=1,
                                     frame_size_ms=20, capacity=0)
            try:
                async for event in stream:
                    append(publication.sid, participant.identity, bytes(event.frame.data))
            finally:
                await stream.aclose()

        def completed(task):
            tasks.discard(task)
            if not task.cancelled() and (error := task.exception()) is not None:
                errors.append(error)

        def subscribed(track, publication, participant):
            if track.kind == rtc.TrackKind.KIND_AUDIO:
                task = asyncio.create_task(receive(track, publication, participant))
                tasks.add(task)
                task.add_done_callback(completed)

        room.on("track_subscribed", subscribed)
        room.on("disconnected", lambda *_: disconnected.set())
        room.on("reconnecting", lambda *_: disconnected.set())

        try:
            notice = await asyncio.to_thread(self._api,
                room_path + "/send/m.room.message/" + record["id"],
                method="PUT", data={"msgtype": "m.notice",
                                    "body": LABEL + ": подключается для записи звонка."})
            if not notice.get("event_id"):
                raise RecordingRefused("Matrix recorder notice was not acknowledged")
            if stopping():
                return "stop"
            journal(lease)  # Durable exact device binding precedes any membership effect.
            member_attempted = True
            response = await asyncio.to_thread(self._api, membership, method="PUT", data={
                "application": "m.call", "scope": "m.room", "call_id": "", "device_id": device,
                "expires": (record["max_seconds"] + 60) * 1000, "membershipID": record["id"],
                "foci_preferred": [focus],
                "focus_active": {"type": "livekit", "focus_selection": "oldest_membership"},
                "m.call.intent": "audio", "org.userio.recorder": LABEL,
            })
            if not response.get("event_id"):
                raise RuntimeError("Matrix recorder membership was not acknowledged")
            if stopping():
                return "stop"
            connect_attempted = True
            # Deliberately never create or publish a local track.
            await room.connect(url, ticket["jwt"], rtc.RoomOptions(auto_subscribe=True, connect_timeout=15))
            if room.local_participant.identity != f"{own}:{device}":
                raise RuntimeError("MatrixRTC participant identity mismatch")
            allowed.set()
            ready.set()
            started = time.monotonic()
            while True:
                reason = end_reason(stopped=stopping(), empty=not room.remote_participants,
                                    elapsed=time.monotonic() - started, max_seconds=record["max_seconds"])
                if errors:
                    raise errors[0]
                if disconnected.is_set():
                    raise RuntimeError("MatrixRTC media disconnected")
                if reason:
                    return reason
                await asyncio.sleep(.1)
        finally:
            try:
                active = tuple(tasks)
                for task in active:
                    task.cancel()
                await asyncio.gather(*active, return_exceptions=True)
                if connect_attempted:
                    await asyncio.wait_for(room.disconnect(), timeout=12)
            finally:
                if member_attempted:
                    await asyncio.to_thread(self.reconcile, record, lease)
                    journal(None)
