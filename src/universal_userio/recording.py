"""Shared, provider-neutral meeting recording pipeline.

Only the transport joins a provider room and supplies PCM.  Persistence,
bounded live chunks, diarization, conversation projection and finalization are
shared by every meeting transport.
"""
from __future__ import annotations

import hashlib
import io
import json
import os
from pathlib import Path
import threading
import time
import uuid
import wave

from .contracts import InboxMessage
from .rust_core_binding import configured_read_evaluator, evaluate_result

BYTES_PER_SECOND = 16000 * 2
LIVE_MIN_SECONDS = 45
LIVE_CHUNK_SECONDS = 120
ARCHIVE_CHUNK_SECONDS = 120
RECORDING_STATES = {"accepted", "waiting", "recording", "finalizing"}
TERMINAL_STATES = {"recorded", "no_audio", "failed", "cancelled", "expired", "unknown"}


class SharedRecorder:
    """The service-independent half of a recording job.

    A subclass supplies ``_pending`` and ``_audio_to_file``.  Both methods are
    deliberately small transport ports: they receive an already-authorized
    record and never decide who may be recorded or where the result is sent.
    """

    route_id = "userio-recording"
    source = "userio-recording"
    sender_name = "UserIO recorder"
    register_recording_account = True

    def _message_source(self, record):
        return self.source

    def __init__(self, service, root):
        self.service = service
        self.root = Path(root)
        self.lock = threading.Lock()
        self.active = set()
        self.transcribing = threading.Lock()

    @staticmethod
    def _wav(pcm):
        data = io.BytesIO()
        with wave.open(data, "wb") as chunk:
            chunk.setnchannels(1)
            chunk.setsampwidth(2)
            chunk.setframerate(16000)
            chunk.writeframes(pcm)
        return data.getvalue()

    def _save(self, record):
        folder = self.root / record["id"]
        folder.mkdir(parents=True, mode=0o700, exist_ok=True)
        self._write_json(folder / "meeting.json", record)

    @staticmethod
    def _write_json(path, value):
        temporary = path.parent / ("." + uuid.uuid4().hex)
        with temporary.open("x") as output:
            os.chmod(temporary, 0o600)
            json.dump(value, output, ensure_ascii=False)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)

    def _recording_destination(self, record):
        return {"account_ref": record.get("account_ref", self.source),
                "provider": record.get("provider", self.source),
                "display_name": self.sender_name,
                "credential_ref": record.get("credential_ref", self.source + ":recorder"),
                "route_id": record.get("route_id", self.route_id),
                "title": record.get("conversation_title", "Recorded meeting")}

    def _completion_note(self, record):
        return ""

    def _emit(self, record, body, suffix):
        if self.service is None:
            return
        destination = self._recording_destination(record)
        store = getattr(self.service, "_store", None)
        if self.register_recording_account and store is not None and hasattr(store, "register_account"):
            store.register_account(
                account_id=destination["account_ref"],
                provider=destination["provider"],
                display_name=destination["display_name"],
                can_read=True,
                can_reply=False,
                credential_ref=destination["credential_ref"],
                user_id=record["owner"],
            )
        message = InboxMessage(
            self._message_source(record),
            self.source + "-" + record["id"] + "-" + suffix,
            record["id"],
            body,
            time.time(),
            sender_name=self.sender_name,
            direction="system",
            conversation_kind="group",
            peer_id=record["id"],
            conversation_title=destination["title"],
            reconciliation=True,
        )
        conversation_id, _ = self.service.receive(
            message,
            route_id=destination["route_id"],
            user_id=record["owner"],
            account_ref=destination["account_ref"],
        )
        record["conversation_id"] = conversation_id

    def _pending(self, record, track, offset):
        raise NotImplementedError

    def _audio_to_file(self, record, track, output):
        raise NotImplementedError

    def _transcribe_live(self, record):
        """Transcribe complete live tails once; failed tails remain retryable."""
        from .messenger_max_media import transcribe

        for track in record.get("tracks", []):
            cursor = int(track.get("pending_offset", 0))
            try:
                pcm = self._pending(record, track, cursor)
            except Exception:
                continue
            if len(pcm) < LIVE_MIN_SECONDS * BYTES_PER_SECOND:
                continue
            limit = LIVE_CHUNK_SECONDS * BYTES_PER_SECOND
            if len(pcm) > limit:
                pcm = pcm[: limit - (limit % 2)]
            with self.transcribing:
                try:
                    recognized = transcribe(self._wav(pcm), "audio/wav", diarize=True)
                    diarization = recognized["diarization"]
                    offset = cursor / BYTES_PER_SECOND
                    chunk = {
                        "offset": offset,
                        "text": recognized["transcript"],
                        "diarization": diarization,
                        "speaker_scope": f"track-{track['index']}/chunk-{offset:g}",
                        "live": True,
                    }
                    body = (
                        f"Расшифровка встречи, дорожка {track['index']}, с {offset:g} с. "
                        "Метки говорящих действуют только внутри этого фрагмента.\n"
                        + (diarization.get("speaker_text") or recognized["transcript"])
                    )
                    self._emit(record, body, f"live-{track['index']}-{int(offset)}")
                    track.setdefault("transcripts", []).append(chunk)
                    track["pending_offset"] = cursor + len(pcm)
                    track["live_transcription_status"] = "ready"
                    self._save(record)
                except Exception as error:
                    track["live_transcription_error"] = type(error).__name__
                    self._save(record)

    @staticmethod
    def _archive_resume_frame(cursor, frames):
        # The existing pure ABI name is retained for compatibility; byte/frame
        # conversion is shared by all transports, not a second recorder.
        if type(cursor) is not int or cursor < 0 or cursor % 2 or cursor // 2 > frames:
            raise ValueError("invalid recording cursor")
        evaluator = configured_read_evaluator()
        if evaluator is None:  # explicit Python rollback only
            return cursor // 2
        result = evaluate_result(evaluator, "telemost.plan_archive_resume",
                                 {"pending_offset": cursor, "total_frames": frames})
        frame = result.get("start_frame") if type(result) is dict else None
        if (type(result) is not dict or set(result) != {"start_frame"}
                or type(frame) is not int or not 0 <= frame <= frames or frame * 2 != cursor):
            raise ValueError("invalid_core_response")
        return frame

    def _archive(self, record):
        from .messenger_max_media import transcribe

        for track in record.get("tracks", []):
            if track.get("bytes", 0) <= 44:
                continue
            path = self.root / record["id"] / track["filename"]
            temporary = path.with_suffix(".part")
            with temporary.open("wb") as output:
                os.chmod(temporary, 0o600)
                self._audio_to_file(record, track, output)
                output.flush()
                os.fsync(output.fileno())
            if temporary.stat().st_size != track["bytes"]:
                raise ValueError("recording size mismatch")
            digest = hashlib.sha256()
            with temporary.open("rb") as stream:
                while data := stream.read(65536):
                    digest.update(data)
            if digest.hexdigest() != track["sha256"]:
                raise ValueError("recording SHA mismatch")
            try:
                with wave.open(str(temporary), "rb") as audio:
                    if (
                        audio.getnchannels(),
                        audio.getsampwidth(),
                        audio.getframerate(),
                    ) != (1, 2, 16000):
                        raise ValueError("invalid recording format")
                    cursor = track.get("pending_offset", 0)
                    frame = self._archive_resume_frame(cursor, audio.getnframes())
                    audio.setpos(frame)
                    # Verify both the immutable file and exact cursor before
                    # publishing anything over an existing verified archive.
                    os.replace(temporary, path)
                    track["archived"] = True
                    track.setdefault("transcripts", [])
                    offset = cursor / BYTES_PER_SECOND
                    while pcm := audio.readframes(16000 * ARCHIVE_CHUNK_SECONDS):
                        recognized = transcribe(
                            self._wav(pcm), "audio/wav", diarize=True
                        )
                        diarization = recognized["diarization"]
                        chunk = {
                            "offset": offset,
                            "text": recognized["transcript"],
                            "diarization": diarization,
                            "speaker_scope": f"track-{track['index']}/chunk-{offset:g}",
                        }
                        body = (
                            f"Расшифровка встречи, дорожка {track['index']}, "
                            f"фрагмент с {offset:g} с. Метки говорящих действуют "
                            f"только внутри этого фрагмента.\n"
                            + (diarization.get("speaker_text") or recognized["transcript"])
                        )
                        self._emit(
                            record,
                            body,
                            f"transcript-{track['index']}-{int(offset)}",
                        )
                        track["transcripts"].append(chunk)
                        cursor += len(pcm)
                        track["pending_offset"] = cursor
                        self._save(record)
                        offset += len(pcm) / BYTES_PER_SECOND
                track["transcription_status"] = "ready"
            except Exception as error:
                track.update(
                    transcription_status="failed",
                    transcription_error=type(error).__name__,
                )
            finally:
                temporary.unlink(missing_ok=True)
            self._save(record)
        tracks = [track for track in record.get("tracks", []) if track.get("bytes", 0) > 44]
        self._emit(
            record,
            "Запись встречи завершена. "
            + (
                "Расшифровка с метками говорящих — в этом чате выше."
                if tracks
                and all(track.get("transcription_status") == "ready" for track in tracks)
                else "Расшифровка пока недоступна."
            ) + self._completion_note(record),
            "completed",
        )
        self._save(record)

    def _needs_resume(self, record):
        return record.get("status") in RECORDING_STATES

    def resume(self):
        """Reattach only unfinished jobs; never rejoin a terminal recording."""
        if not self.root.exists():
            return
        for path in sorted(self.root.glob("*/meeting.json")):
            try:
                record = json.loads(path.read_text())
                identity = str(uuid.UUID(str(record.get("id", ""))))
            except (OSError, ValueError, TypeError, json.JSONDecodeError):
                continue
            if not self._needs_resume(record):
                continue
            with self.lock:
                if identity in self.active:
                    continue
                self.active.add(identity)
            try:
                threading.Thread(
                    target=self._watch,
                    args=(identity, record["owner"]),
                    daemon=True,
                    name=self.source + "-resume",
                ).start()
            except Exception:
                self.active.discard(identity)

    def _watch(self, identity, owner):
        raise NotImplementedError


def sync_dir(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


class PCMSpool:
    """Private, bounded mono PCM spooled by publication, not participant."""

    def __init__(self, path, *, max_tracks, max_pcm_bytes):
        self.path = path
        self.max_tracks, self.max_pcm_bytes = max_tracks, max_pcm_bytes
        self.lock = threading.Lock()
        self.by_sid = {}
        self.total = 0
        for meta in sorted(path.glob("track-*.json")):
            item = json.loads(meta.read_text())
            self.by_sid[item["sid"]] = item
            self.total += self.size(item["index"])

    def file(self, index):
        return self.path / f"track-{index}.pcm"

    def size(self, index):
        path = self.file(index)
        return path.stat().st_size & ~1 if path.exists() else 0

    def append(self, sid, participant, pcm):
        if not sid or not participant or len(pcm) % 2:
            raise ValueError("invalid recording audio frame")
        if not pcm:
            return
        with self.lock:
            if self.total + len(pcm) > self.max_pcm_bytes:
                raise BufferError("PCM recording storage limit reached")
            item = self.by_sid.get(sid)
            if item is None:
                if len(self.by_sid) >= self.max_tracks:
                    raise BufferError("PCM recording track limit reached")
                index = len(self.by_sid) + 1
                item = {"sid": sid, "participant_id": participant, "index": index,
                        "filename": f"track-{index}.wav"}
                SharedRecorder._write_json(self.path / f"track-{index}.json", item)
                sync_dir(self.path)
                self.by_sid[sid] = item
            if item["participant_id"] != participant:
                raise ValueError("PCM recording publication identity changed")
            fd = os.open(self.file(item["index"]), os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
            with os.fdopen(fd, "wb") as stream:
                stream.write(pcm)
            self.total += len(pcm)

    def update(self, record):
        current = {item["index"]: item for item in record["tracks"]}
        with self.lock:
            for item in sorted(self.by_sid.values(), key=lambda entry: entry["index"]):
                index = item["index"]
                size = self.size(index)
                if size:
                    track = current.get(index)
                    if track is None:
                        track = {k: v for k, v in item.items() if k != "sid"}
                        track["transcripts"] = []
                        record["tracks"].append(track)
                    track["bytes"] = size + 44
        record["participants"] = list(dict.fromkeys(t["participant_id"] for t in record["tracks"]))

    def write_wav(self, index, output):
        size = self.size(index)
        with self.file(index).open("rb") as source, wave.open(output, "wb") as target:
            target.setparams((1, 2, 16000, size // 2, "NONE", "not compressed"))
            while size:
                pcm = source.read(min(size, 65536))
                if not pcm:
                    raise ValueError("truncated PCM recording")
                target.writeframesraw(pcm)
                size -= len(pcm)


    def digest(self, index):
        output = _Digest()
        self.write_wav(index, output)
        return output.hash.hexdigest()


class _Digest:
    def __init__(self):
        self.hash = hashlib.sha256()

    def write(self, data):
        self.hash.update(data)

    def flush(self):
        pass
