"""MatrixRTC meeting recording over the shared recording pipeline.

This module contains only Matrix room admission and media transport.  The
recorder, transcript projection, and request-id fence are in ``recording.py``.
The room object is a deliberately tiny port so acceptance tests can use an
isolated synthetic room without importing LiveKit or contacting a homeserver.
"""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import threading
import time
import uuid
import wave

from .recording import SharedRecorder, RECORDING_STATES, TERMINAL_STATES

ROOT = Path("/var/lib/universal-userio/matrix-recordings")
MAX_TRACKS = 64


def matrix_recording_id(user_id, request_id):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, "userio:matrix-recording:" + user_id + ":" + request_id))


def validate_matrix_request(*, account_ref, room_id, request_id, max_seconds):
    if not isinstance(account_ref, str) or not account_ref.startswith("matrix:"):
        raise ValueError("matrix account_ref is required")
    if not isinstance(room_id, str) or not room_id.startswith("!"):
        raise ValueError("Matrix room_id is required")
    if not isinstance(request_id, str) or not 16 <= len(request_id) <= 128:
        raise ValueError("invalid meeting request_id")
    if type(max_seconds) is not int or not 30 <= max_seconds <= 7200:
        raise ValueError("invalid meeting bounds")
    return account_ref, room_id, request_id, max_seconds


def should_leave(*, participant_count, elapsed, max_seconds, stop_requested):
    return bool(stop_requested or participant_count == 0 or elapsed >= max_seconds)


def _pcm_to_wav(pcm):
    import io
    output = io.BytesIO()
    with wave.open(output, "wb") as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(16000)
        audio.writeframes(pcm)
    return output.getvalue()


class MatrixRTCRecordingTransport:
    """Small synchronous port around an authenticated MatrixRTC/LiveKit room.

    ``room`` is supplied by the deployment's LiveKit adapter.  It must expose
    ``join(muted=True, camera=False, display_name=...)``, ``remote_tracks()``,
    ``participant_count()`` and ``leave()``.  No provider credential or room
    identifier is printed or placed in an exception.
    """

    def __init__(self, room, *, account_ref, room_id):
        self.room = room
        self.account_ref = account_ref
        self.room_id = room_id
        self.joined = False
        self._pcm = {}
        self._participants = {}

    def authorize(self):
        checker = getattr(self.room, "authorize", None)
        if checker is None:
            return
        try:
            allowed = checker(account_ref=self.account_ref, room_id=self.room_id)
        except TypeError:
            allowed = checker()
        if allowed is not True:
            raise PermissionError("Matrix recording room authorization failed")

    def join(self):
        self.authorize()
        self.room.join(muted=True, camera=False, display_name="UserIO recorder")
        self.joined = True

    def participant_count(self):
        value = self.room.participant_count()
        if type(value) is not int or value < 0:
            raise ValueError("invalid Matrix participant count")
        return value

    def remote_tracks(self):
        tracks = self.room.remote_tracks()
        if tracks is None:
            return []
        if not isinstance(tracks, (list, tuple)):
            raise ValueError("invalid Matrix remote track list")
        return list(tracks)[:MAX_TRACKS]

    @staticmethod
    def _track_identity(track):
        if isinstance(track, dict):
            return str(track.get("participant_id") or track.get("identity") or track.get("index") or "")
        return str(getattr(track, "participant_id", getattr(track, "identity", "")))

    @staticmethod
    def _track_pcm(track):
        if isinstance(track, dict):
            value = track.get("pcm", track.get("audio", b""))
        elif isinstance(track, (bytes, bytearray)):
            value = track
        else:
            value = track.read_pcm()
        if not isinstance(value, (bytes, bytearray)):
            raise ValueError("Matrix remote track is not PCM")
        return bytes(value)

    def collect(self, tracks):
        """Append new PCM from every remote track and return stable track data."""
        result = []
        for position, track in enumerate(tracks, 1):
            participant = self._track_identity(track) or "participant-" + str(position)
            key = participant
            pcm = self._track_pcm(track)
            self._pcm[key] = self._pcm.get(key, b"") + pcm
            self._participants[key] = participant
            result.append({"key": key, "participant_id": participant, "pcm_bytes": len(self._pcm[key])})
        return result

    def track_wav(self, key):
        return _pcm_to_wav(self._pcm.get(key, b""))

    def leave(self):
        if self.joined:
            self.room.leave()
            self.joined = False


class MatrixMeetings(SharedRecorder):
    """Owner-scoped Matrix recording jobs, using one join per request ID."""

    route_id = "matrix"
    source = "matrix"
    sender_name = "Matrix recorder"

    def __init__(self, service, root=ROOT, *, transport_factory=None):
        super().__init__(service, root)
        self.transport_factory = transport_factory
        self.transports = {}
        self.stop_events = {}

    def _save_record(self, record):
        self._save(record)

    def get(self, identity, owner):
        identity = str(uuid.UUID(identity))
        path = self.root / identity / "meeting.json"
        record = json.loads(path.read_text())
        if record.get("owner") != owner:
            raise KeyError("meeting not found")
        return record

    def _authorized_account(self, user_id, account_ref):
        store = getattr(self.service, "_store", None)
        accounts = getattr(store, "accounts", None)
        if not callable(accounts):
            return
        owned = accounts(user_id=user_id)
        match = next((account for account in owned if account.get("id") == account_ref), None)
        if (match is None or match.get("provider") != "matrix"
                or match.get("enabled") is False):
            raise PermissionError("Matrix account is not owned or enabled")

    def _transport(self, *, user_id, account_ref, room_id):
        if self.transport_factory is not None:
            return self.transport_factory(user_id=user_id, account_ref=account_ref, room_id=room_id)
        factory = getattr(self.service, "_matrix_rtc_recording_factory", None)
        if factory is None:
            raise RuntimeError("MatrixRTC recording transport is not configured")
        return factory(user_id=user_id, account_ref=account_ref, room_id=room_id)

    def start(self, *, user_id, account_ref, room_id, request_id, max_seconds=3600):
        validate_matrix_request(account_ref=account_ref, room_id=room_id,
                                request_id=request_id, max_seconds=max_seconds)
        identity = matrix_recording_id(user_id, request_id)
        path = self.root / identity / "meeting.json"
        with self.lock:
            if path.exists():
                previous = self.get(identity, user_id)
                expected = (previous.get("account_ref"), previous.get("room_id"),
                            previous.get("max_seconds"))
                if expected != (account_ref, room_id, max_seconds):
                    raise ValueError("request ID already used")
                # An accepted or unknown receipt is authoritative: do not join again.
                return previous
            self._authorized_account(user_id, account_ref)
            record = {
                "id": identity, "owner": user_id, "account_ref": account_ref,
                "room_id": room_id, "request_id": request_id,
                "max_seconds": max_seconds, "status": "accepted",
                "started_at": time.time(), "tracks": [], "participants": [],
                "partial": False, "mic_enabled": False, "camera_enabled": False,
                "chat_supported": False, "provider": "matrix",
                "route_id": self.route_id,
            }
            self._save_record(record)
            stop = threading.Event()
            transport = self._transport(user_id=user_id, account_ref=account_ref, room_id=room_id)
            self.transports[identity] = transport
            self.stop_events[identity] = stop
            self.active.add(identity)
            threading.Thread(target=self._run, args=(record, transport, stop),
                             daemon=True, name="matrix-recording").start()
            return record.copy()

    def _pending(self, record, track, offset):
        transport = self.transports.get(record["id"])
        if transport is None:
            return b""
        pcm = getattr(transport, "_pcm", {}).get(track["participant_id"], b"")
        return pcm[offset:]

    def _audio_to_file(self, record, track, output):
        transport = self.transports.get(record["id"])
        if transport is None:
            raise RuntimeError("Matrix recording transport unavailable")
        output.write(transport.track_wav(track["participant_id"]))

    def _watch(self, identity, owner):
        record = self.get(identity, owner)
        transport = self.transports.get(identity)
        if transport is None:
            return
        stop = threading.Event()
        self._run(record, transport, stop)

    def _run(self, record, transport, stop):
        identity = record["id"]
        try:
            transport.join()
            record["status"] = "recording"
            self._save_record(record)
            started = time.monotonic()
            while True:
                updates = transport.collect(transport.remote_tracks())
                for update in updates:
                    track = next((item for item in record["tracks"]
                                  if item["participant_id"] == update["participant_id"]), None)
                    if track is None:
                        if len(record["tracks"]) >= MAX_TRACKS:
                            raise ValueError("too many Matrix tracks")
                        index = len(record["tracks"]) + 1
                        track = {"index": index, "participant_id": update["participant_id"],
                                 "filename": "track-" + str(index) + ".wav",
                                 "bytes": 0, "transcripts": []}
                        record["tracks"].append(track)
                    wav = transport.track_wav(update["key"])
                    track["bytes"] = len(wav)
                    track["sha256"] = hashlib.sha256(wav).hexdigest()
                    if update["participant_id"] not in record["participants"]:
                        record["participants"].append(update["participant_id"])
                self._save_record(record)
                if should_leave(participant_count=transport.participant_count(),
                                elapsed=time.monotonic() - started,
                                max_seconds=record["max_seconds"],
                                stop_requested=stop.is_set()):
                    break
                time.sleep(0.1)
            record["status"] = "finalizing"
            self._save_record(record)
            transport.leave()
            if record["tracks"]:
                self._archive(record)
                record["status"] = "recorded"
            else:
                record["status"] = "no_audio"
        except Exception as error:
            record["status"] = "failed"
            record["error"] = type(error).__name__
            try:
                transport.leave()
            except Exception:
                pass
        finally:
            self._save_record(record)
            self.transports.pop(identity, None)
            self.stop_events.pop(identity, None)
            self.active.discard(identity)

    def stop(self, identity, owner):
        record = self.get(identity, owner)
        if record.get("status") in TERMINAL_STATES:
            return record
        stop_event = self.stop_events.get(record["id"])
        if stop_event is not None:
            stop_event.set()
        transport = self.transports.get(record["id"])
        if transport is not None:
            transport.leave()
        record["stop_requested"] = True
        self._save_record(record)
        return record

    def audio(self, identity, owner, index):
        record = self.get(identity, owner)
        track = next(item for item in record.get("tracks", [])
                     if item["index"] == index and item.get("archived"))
        return self.root / record["id"] / track["filename"]


def meetings_for(service):
    if not hasattr(service, "_matrix_meetings"):
        service._matrix_meetings = MatrixMeetings(service)
    return service._matrix_meetings
