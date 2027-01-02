"""Matrix meeting receipts. Media admission is owned by the MatrixRTC adapter."""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor, TimeoutError as CaptureTimeout
import fcntl
import json
import os
from pathlib import Path
import threading
import time
import uuid

from .matrix_rtc_recording import MatrixRTCRecordingRoom, owned_account
from .recording import (
    BYTES_PER_SECOND, LIVE_CHUNK_SECONDS, PCMSpool, RECORDING_STATES, SharedRecorder, sync_dir,
)

ROOT = Path("/var/lib/universal-userio/matrix-recordings")
MAX_TRACKS = 64
MAX_PCM_BYTES = 512 * 1024 * 1024
_MANAGER_LOCK = threading.Lock()


def matrix_recording_id(user_id, request_id):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, "userio:matrix-recording:" + user_id + ":" + request_id))


def validate_matrix_request(*, account_ref, room_id, request_id, max_seconds):
    if not isinstance(account_ref, str) or not account_ref.startswith("matrix:"):
        raise ValueError("matrix account_ref is required")
    if not isinstance(room_id, str) or not room_id.startswith("!") or not 2 <= len(room_id) <= 512:
        raise ValueError("Matrix room_id is required")
    if not isinstance(request_id, str) or not 16 <= len(request_id) <= 128:
        raise ValueError("invalid meeting request_id")
    if type(max_seconds) is not int or not 30 <= max_seconds <= 7200:
        raise ValueError("invalid meeting bounds")


def _try_lock(path):
    fd = os.open(path, os.O_CREAT | os.O_RDWR, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        os.close(fd)
        return None
    except BaseException:
        os.close(fd)
        raise
    return fd


class MatrixMeetings(SharedRecorder):
    """At most one media admission per durable, owner-bound request ID."""

    route_id = "matrix-read-only"
    source = "matrix"
    sender_name = "Matrix recorder"
    register_recording_account = False  # Never replace the Matrix login with a synthetic one.

    def __init__(self, service, root=None, *, room_factory=MatrixRTCRecordingRoom):
        super().__init__(service, ROOT if root is None else root)
        self.room_factory = room_factory

    def _message_source(self, record):
        return record["account_ref"]  # The connected account owns the existing read route.

    def _spool(self, record):
        return PCMSpool(self.root / record["id"], max_tracks=MAX_TRACKS, max_pcm_bytes=MAX_PCM_BYTES)

    def get(self, identity, owner):
        identity = str(uuid.UUID(identity))
        try:
            record = json.loads((self.root / identity / "meeting.json").read_text())
        except FileNotFoundError:
            raise KeyError("meeting not found") from None
        if record.get("owner") != owner:
            raise KeyError("meeting not found")
        if (self.root / identity / "stop").exists():
            record["stop_requested"] = True
        return record

    def _launch(self, record, fd, room=None, route_fd=None):
        def work():
            try:
                self._run(record, room)
            finally:
                os.close(fd)
                if route_fd is not None:
                    os.close(route_fd)

        threading.Thread(target=work, daemon=True, name="matrix-recording").start()

    def start(self, *, user_id, account_ref, room_id, request_id, max_seconds=3600):
        validate_matrix_request(account_ref=account_ref, room_id=room_id, request_id=request_id,
                                max_seconds=max_seconds)
        identity = matrix_recording_id(user_id, request_id)
        folder = self.root / identity
        with self.lock:
            if (folder / "meeting.json").exists():
                previous = self.get(identity, user_id)
                expected = (previous["account_ref"], previous["room_id"], previous["max_seconds"])
                if expected != (account_ref, room_id, max_seconds):
                    raise ValueError("request ID already used")
                return previous
            account = owned_account(self.service._store, user_id, account_ref)
            room = self.room_factory(account, user_id)
            self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
            folder.mkdir(mode=0o700, exist_ok=True)
            sync_dir(self.root)
            sync_dir(self.root.parent)
            fd = _try_lock(folder / "worker.lock")
            if fd is None:
                raise RuntimeError("Matrix recording request is being admitted; read its receipt")
            route_fd = None
            try:
                # The per-job flock also fences races between backend processes.
                if (folder / "meeting.json").exists():
                    previous = self.get(identity, user_id)
                    if (previous["account_ref"], previous["room_id"], previous["max_seconds"]) != (
                            account_ref, room_id, max_seconds):
                        raise ValueError("request ID already used")
                    return previous
                route = uuid.uuid5(uuid.NAMESPACE_URL, user_id + "\0" + account_ref)
                route_fd = _try_lock(self.root / (str(route) + ".account-lock"))
                if route_fd is None:
                    raise RuntimeError("another recording is active for this Matrix account")
                record = {
                    "id": identity, "owner": user_id, "account_ref": account_ref,
                    "room_id": room_id, "request_id": request_id, "max_seconds": max_seconds,
                    "status": "accepted", "started_at": time.time(), "tracks": [], "participants": [],
                    "partial": False, "mic_enabled": False, "camera_enabled": False,
                    "chat_supported": False, "provider": "matrix", "route_id": self.route_id,
                }
                self._save(record)
                sync_dir(folder)  # No provider effect before the durable receipt.
                accepted = dict(record, tracks=[], participants=[])
                try:
                    self._launch(record, fd, room, route_fd)
                except RuntimeError as error:
                    record.update(status="failed", join_outcome="not_attempted", error=type(error).__name__)
                    self._save(record)
                    sync_dir(folder)
                    return record
                fd = route_fd = None
                return accepted
            finally:
                for lock in (fd, route_fd):
                    if lock is not None:
                        os.close(lock)

    def stop(self, identity, owner):
        record = self.get(identity, owner)
        if record["status"] in RECORDING_STATES and not record.get("stop_requested"):
            folder = self.root / record["id"]
            (folder / "stop").touch(mode=0o600, exist_ok=True)
            sync_dir(folder)
        return self.get(identity, owner)

    def _pending(self, record, track, offset):
        path = self.root / record["id"] / f"track-{track['index']}.pcm"
        with path.open("rb") as stream:
            stream.seek(offset)
            return stream.read(LIVE_CHUNK_SECONDS * BYTES_PER_SECOND)

    def _audio_to_file(self, record, track, output):
        self._spool(record).write_wav(track["index"], output)

    def _capture(self, room, record, spool):
        marker = self.root / record["id"] / "membership.json"
        stop_path = marker.with_name("stop")
        ready = threading.Event()

        def journal(lease):
            self._write_json(marker, lease)
            sync_dir(marker.parent)

        with ThreadPoolExecutor(max_workers=1, thread_name_prefix="matrix-rtc") as executor:
            capture = executor.submit(room.capture, record.copy(), stopping=stop_path.exists,
                                      append=spool.append, ready=ready, journal=journal)
            while True:
                try:
                    record["end_reason"] = capture.result(timeout=.5)
                    break
                except CaptureTimeout:
                    if capture.done():
                        capture.result()
                    if ready.is_set():
                        record["status"] = "recording"
                        record["join_outcome"] = "observed"
                        spool.update(record)
                        self._save(record)
                        self._transcribe_live(record)
                except Exception:
                    if ready.is_set():
                        record["join_outcome"] = "observed"
                    raise
        if ready.is_set():
            record["join_outcome"] = "observed"

    def _reconcile(self, record, marker):
        lease = json.loads(marker.read_text()) if marker.exists() else None
        if lease is not None:
            account = owned_account(self.service._store, record["owner"], record["account_ref"])
            self.room_factory(account, record["owner"]).reconcile(record, lease)
            self._write_json(marker, None)
            sync_dir(marker.parent)

    def _run(self, record, room=None):
        marker = self.root / record["id"] / "membership.json"
        try:
            spool = self._spool(record)
            try:
                if room is not None:
                    self._capture(room, record, spool)
                else:
                    # After a crash the SFU connection is gone. Recover only the
                    # exact Matrix membership and local transcription, never join.
                    record.update(partial=True, end_reason="interrupted")
                    self._reconcile(record, marker)
            except Exception as error:
                record.update(partial=True, error=type(error).__name__)
            record["cleanup_pending"] = marker.exists() and json.loads(marker.read_text()) is not None
            if "join_outcome" not in record:
                record["join_outcome"] = "unknown" if marker.exists() else "not_attempted"
            spool.update(record)
            if record["tracks"]:
                record["status"] = "finalizing"
                for track in record["tracks"]:
                    track["sha256"] = spool.digest(track["index"])
                self._save(record)
                self._archive(record)
                record["status"] = "recorded"
            elif record["join_outcome"] == "unknown":
                record["status"] = "unknown"
            elif "error" in record:
                record["status"] = "failed"
            else:
                record["status"] = "no_audio"
        except Exception as error:
            record.update(status="failed", partial=True, error=type(error).__name__)
        self._save(record)
        sync_dir(marker.parent)
        # Keep spools only until WAVs have been checked and durably recorded.
        if record["status"] == "recorded":
            for track in record["tracks"]:
                spool.file(track["index"]).unlink(missing_ok=True)

    def _needs_resume(self, record):
        return super()._needs_resume(record) or record.get("cleanup_pending") is True

    def _watch(self, identity, owner):
        try:
            path = self.root / identity
            fd = _try_lock(path / "worker.lock")
            if fd is None:
                return
            try:
                record = self.get(identity, owner)
                if record["status"] in RECORDING_STATES:
                    self._run(record)
                elif record.get("cleanup_pending"):
                    try:
                        self._reconcile(record, path / "membership.json")
                    except Exception:
                        return
                    record["cleanup_pending"] = False
                    self._save(record)
            finally:
                os.close(fd)
        finally:
            with self.lock:
                self.active.discard(identity)

    def audio(self, identity, owner, index):
        record = self.get(identity, owner)
        track = next(item for item in record.get("tracks", [])
                     if item["index"] == index and item.get("archived"))
        return self.root / record["id"] / track["filename"]


def meetings_for(service):
    with _MANAGER_LOCK:
        if not hasattr(service, "_matrix_meetings"):
            service._matrix_meetings = MatrixMeetings(service)
        return service._matrix_meetings
