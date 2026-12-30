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
        temporary = folder / ("." + uuid.uuid4().hex)
        with temporary.open("x") as output:
            os.chmod(temporary, 0o600)
            json.dump(record, output, ensure_ascii=False)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, folder / "meeting.json")

    def _emit(self, record, body, suffix):
        if self.service is None:
            return
        store = getattr(self.service, "_store", None)
        if store is not None and hasattr(store, "register_account"):
            store.register_account(
                account_id=record.get("account_ref", self.source),
                provider=record.get("provider", self.source),
                display_name=self.sender_name,
                can_read=True,
                can_reply=False,
                credential_ref=record.get("credential_ref", self.source + ":recorder"),
                user_id=record["owner"],
            )
        message = InboxMessage(
            self.source,
            self.source + "-" + record["id"] + "-" + suffix,
            record["id"],
            body,
            time.time(),
            sender_name=self.sender_name,
            direction="system",
            conversation_kind="group",
            peer_id=record["id"],
            conversation_title=record.get("conversation_title", "Recorded meeting"),
            reconciliation=True,
        )
        conversation_id, _ = self.service.receive(
            message,
            route_id=record.get("route_id", self.route_id),
            user_id=record["owner"],
            account_ref=record.get("account_ref", self.source),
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
                    track.setdefault("transcripts", []).append(chunk)
                    track["pending_offset"] = cursor + len(pcm)
                    track["live_transcription_status"] = "ready"
                    self._save(record)
                    body = (
                        f"Расшифровка встречи, дорожка {track['index']}, с {offset:g} с. "
                        "Метки говорящих действуют только внутри этого фрагмента.\n"
                        + (diarization.get("speaker_text") or recognized["transcript"])
                    )
                    self._emit(record, body, f"live-{track['index']}-{int(offset)}")
                    self._save(record)
                except Exception as error:
                    track["live_transcription_error"] = type(error).__name__
                    self._save(record)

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
            if temporary.stat().st_size != track["bytes"]:
                raise ValueError("recording size mismatch")
            digest = hashlib.sha256()
            with temporary.open("rb") as stream:
                while data := stream.read(65536):
                    digest.update(data)
            if digest.hexdigest() != track["sha256"]:
                raise ValueError("recording SHA mismatch")
            os.replace(temporary, path)
            track["archived"] = True
            track.setdefault("transcripts", [])
            try:
                with wave.open(str(path), "rb") as audio:
                    if (
                        audio.getnchannels(),
                        audio.getsampwidth(),
                        audio.getframerate(),
                    ) != (1, 2, 16000):
                        raise ValueError("invalid recording format")
                    cursor = int(track.get("pending_offset", 0))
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
                        track["transcripts"].append(chunk)
                        cursor += len(pcm)
                        track["pending_offset"] = cursor
                        self._save(record)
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
                        offset += len(pcm) / BYTES_PER_SECOND
                track["transcription_status"] = "ready"
            except Exception as error:
                track.update(
                    transcription_status="failed",
                    transcription_error=type(error).__name__,
                )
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
            ),
            "completed",
        )
        self._save(record)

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
            if record.get("status") not in RECORDING_STATES:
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
