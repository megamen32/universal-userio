"""Owner-scoped durable Telemost jobs over the shared recorder."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import threading
import time
import uuid

from . import meeting_url
from ..recording import SharedRecorder
from ..rust_core_binding import configured_read_evaluator, evaluate_result
from ..telemost_recorder_config import recorder_mode

ROOT = Path("/var/lib/universal-userio/telemost")
REMOTE = "/home/roomhacker/.local/share/userio-telemost"
TERMINAL = {"recorded", "no_audio", "failed", "cancelled", "expired", "unknown"}


class Meetings(SharedRecorder):
    route_id = "telemost"
    source = "telemost"
    sender_name = "Телемост"

    def __init__(self, service, root=ROOT):
        super().__init__(service, root)

    def _command(self):
        mode = recorder_mode(os.environ)
        if mode is None:
            raise RuntimeError("Telemost recorder not configured")
        if mode == "local":
            import sys
            return [sys.executable, "-m", "universal_userio.telemost.client"]
        host = os.environ["USERIO_TELEMOST_SSH_HOST"]
        return [
            "runuser", "-u", "roomhacker", "--", "ssh", "-o", "BatchMode=yes",
            "-o", "ConnectTimeout=5", "roomhacker@" + host, "env",
            "PYTHONPATH=" + REMOTE + "/source", REMOTE + "/venv/bin/python",
            "-m", "universal_userio.telemost.client",
        ]

    def _remote(self, payload, output=None):
        if output is not None:
            result = subprocess.run(
                self._command(), input=json.dumps(payload).encode(),
                stdout=output, stderr=subprocess.PIPE, timeout=180,
            )
            if result.returncode:
                raise RuntimeError("Telemost worker unavailable")
            return None
        result = subprocess.run(
            self._command(), input=json.dumps(payload).encode(),
            capture_output=True, timeout=25,
        )
        if result.returncode or len(result.stdout) > 1024 * 1024:
            raise RuntimeError("Telemost worker unavailable")
        return json.loads(result.stdout)

    def _save(self, record):
        folder = self.root / record['id']
        folder.mkdir(parents=True, mode=0o700, exist_ok=True)
        temp = folder / ('.' + uuid.uuid4().hex)
        with temp.open('x') as out:
            os.chmod(temp, 0o600)
            json.dump(record, out, ensure_ascii=False)
            out.flush()
            os.fsync(out.fileno())
        os.replace(temp, folder / 'meeting.json')

    def get(self, identity, owner):
        identity = str(uuid.UUID(identity))
        try:
            record = json.loads((self.root / identity / 'meeting.json').read_text())
        except FileNotFoundError:
            # An ID that was never issued is not a broken connection.
            raise KeyError('meeting not found') from None
        if record['owner'] != owner:
            raise KeyError('meeting not found')

        return record

    @staticmethod
    def _match(record, expected):
        keys = ("id", "owner", "request_id", "url", "max_seconds")
        if not isinstance(record, dict) or any(
            record.get(key) != expected.get(key) for key in keys
        ):
            raise ValueError("meeting receipt binding mismatch")
        return record

    def _lookup(self, record):
        reply = self._remote({
            "op": "lookup", "id": record["id"], "owner": record["owner"],
        })
        if (
            not isinstance(reply, dict)
            or reply.get("id") != record["id"]
            or reply.get("owner") != record["owner"]
        ):
            raise RuntimeError("meeting lookup binding mismatch")
        if reply.get("found") is True:
            return self._match(reply.get("meeting"), record)
        if reply.get("found") is False and "meeting" not in reply:
            return None
        raise RuntimeError("invalid meeting lookup receipt")

    def _submit(self, record):
        # A second start is allowed only after an authoritative lookup says
        # that the first request had no effect. Any unknown lookup stays fenced.
        for attempt in range(2):
            try:
                submitted = self._remote(dict(record, op="start", confirm=True))
            except Exception:
                recovered = self._lookup(record)
                if recovered is not None:
                    return recovered
                if attempt == 0:
                    continue
                raise
            self._match(submitted, record)
            try:
                current = self._remote({
                    "op": "get", "id": record["id"], "owner": record["owner"],
                })
            except Exception:
                current = self._lookup(record)
            return self._match(current, record)
        raise RuntimeError("meeting submission not reconciled")

    def get(self, identity, owner):
        identity = str(uuid.UUID(identity))
        record = json.loads((self.root / identity / "meeting.json").read_text())
        if record["owner"] != owner:
            raise KeyError("meeting not found")
        return record

    def list(self, owner):
        if not self.root.exists():
            return []
        records = []
        for path in self.root.glob("*/meeting.json"):
            record = json.loads(path.read_text())
            if record["owner"] == owner:
                records.append(record)
        # The existing loader/owner boundary above remains authoritative.
        # Only the admitted numeric ordering keys cross the pure core ABI;
        # original records (including all opaque fields) remain in Python.
        evaluator=configured_read_evaluator()
        if evaluator is None:
            return sorted(records, key=lambda item: item["started_at"], reverse=True)[:50]
        result=evaluate_result(evaluator,'telemost.order_metadata_times',
                               {'started_at':[r['started_at'] for r in records]})
        indices=result.get('indices') if type(result) is dict else None
        if (type(result) is not dict or set(result)!={'indices'} or type(indices) is not list
                or len(indices)!=min(len(records),50)
                or any(type(i) is not int or i<0 or i>=len(records) for i in indices)
                or len(set(indices))!=len(indices)):
            raise ValueError('invalid_core_response')
        return [records[i] for i in indices]

    def start(self, *, user_id, url, request_id, max_seconds=3600, confirm=None):
        # The explicit MCP call authorizes entry; ignore a stale client flag.
        url = meeting_url(url)
        if (
            not isinstance(request_id, str)
            or not 16 <= len(request_id) <= 128
            or type(max_seconds) is not int
            or not 30 <= max_seconds <= 7200
        ):
            raise ValueError("invalid meeting bounds")
        self._command()
        identity = str(uuid.uuid5(
            uuid.NAMESPACE_URL, "userio:telemost:" + user_id + ":" + request_id,
        ))
        with self.lock:
            path = self.root / identity / "meeting.json"
            if path.exists():
                record = self.get(identity, user_id)
                if (record["url"], record["max_seconds"]) != (url, max_seconds):
                    raise ValueError("request ID already used")
                if record["status"] not in {"submitting", "unknown"}:
                    return record
                recovered = self._lookup(record)
                if recovered is not None:
                    record = recovered
                elif record.get("status") == "submitting" or record.get(
                    "submission_pending"
                ) is True:
                    record = self._submit(record)
                else:
                    raise RuntimeError("previous meeting receipt not found")
            else:
                record = {
                    "id": identity, "owner": user_id, "url": url,
                    "request_id": request_id, "max_seconds": max_seconds,
                    "status": "submitting", "started_at": time.time(),
                    "tracks": [], "mic_enabled": False, "camera_enabled": False,
                    "chat_supported": False, "submission_pending": True,
                }
                self._save(record)
                try:
                    record = self._submit(record)
                except Exception:
                    record["status"] = "unknown"
                    self._save(record)
                    raise
            self._save(record)
            if identity not in self.active:
                self.active.add(identity)
                threading.Thread(
                    target=self._watch, args=(identity, user_id),
                    daemon=True, name="telemost-status",
                ).start()
            return record

    def stop(self, identity, owner):
        record = self.get(identity, owner)
        payload = {"op": "stop", "id": record["id"], "owner": owner}
        for attempt in range(2):
            acknowledged = False
            try:
                self._remote(payload)
                acknowledged = True
            except Exception:
                pass
            current = self._remote(dict(payload, op="get"))
            if current.get("id") != record["id"] or current.get("owner") != owner:
                raise ValueError("meeting stop receipt binding mismatch")
            if (
                current.get("stop_requested") is True
                or current.get("status") in TERMINAL - {"unknown"}
            ):
                return current
            if acknowledged and "stop_requested" not in current:
                return current
            if not (
                current.get("stop_requested") is False
                and current.get("status") in {"accepted", "waiting", "recording", "finalizing"}
            ):
                break
        raise RuntimeError("meeting stop not verified")

    def _pending(self, record, track, offset):
        result = subprocess.run(
            self._command(),
            input=json.dumps({
                "op": "pending", "id": record["id"], "owner": record["owner"],
                "index": track["index"], "offset": offset,
            }).encode(),
            capture_output=True, timeout=60,
        )
        if result.returncode:
            raise RuntimeError("Telemost worker unavailable")
        return result.stdout

    def _audio_to_file(self, record, track, output):
        self._remote({
            "op": "audio", "id": record["id"], "owner": record["owner"],
            "index": track["index"],
        }, output)

    def _watch(self, identity, owner):
        record = self.get(identity, owner)
        try:
            deadline = time.monotonic() + record["max_seconds"] + 60
            last = ""
            while time.monotonic() < deadline:
                record = self._remote({"op": "get", "id": identity, "owner": owner})
                if record["status"] != last:
                    last = record["status"]
                    self._emit(record, {
                        "waiting": "Ожидаю допуска организатора встречи.",
                        "recording": (
                            "Запись встречи начата. Микрофон и камера выключены. "
                            "Расшифровка появится в чате по ходу разговора."
                        ),
                        "failed": (
                            "Не удалось подключиться к Телемосту. "
                            "Автоматический повтор не выполняется."
                        ),
                    }.get(last, "Состояние встречи: " + last), "status-" + last)
                self._save(record)
                if last in TERMINAL:
                    break
                if last == "recording":
                    self._transcribe_live(record)
                time.sleep(15)
            else:
                raise TimeoutError("meeting status deadline")
            if record["status"] in {"recorded", "failed"}:
                self._archive(record)
        except Exception as error:
            record.update(
                status="unknown" if record.get("status") not in TERMINAL else record["status"],
                processing_error=type(error).__name__,
            )
        finally:
            self._save(record)
            with self.lock:
                self.active.discard(identity)

    def audio(self, identity, owner, index):
        record = self.get(identity, owner)
        track = next(
            item for item in record["tracks"]
            if item["index"] == index and item.get("archived")
        )
        return self.root / record["id"] / track["filename"]


def meetings_for(service):
    if not hasattr(service, "_telemost_meetings"):
        service._telemost_meetings = Meetings(service)
    return service._telemost_meetings
