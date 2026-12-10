"""Small fail-open client for mesh-core task execution."""
import base64
from contextlib import closing
import hashlib
import http.client
import json
import socket
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping


@dataclass(frozen=True)
class MeshTaskConfig:
    socket_path: str


@dataclass(frozen=True)
class TaskResult:
    result: bytes
    served_by: str


class UnixHTTPConnection(http.client.HTTPConnection):
    def __init__(self, path: str, timeout: float):
        super().__init__("localhost", timeout=timeout)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)


def configuration(env: Mapping[str, str], user_socket: Path) -> MeshTaskConfig:
    path = env.get("USERIO_MESH_CORE_SOCKET")
    if not path:
        system = Path("/run/mesh-core/service.sock")
        path = str(user_socket if user_socket.is_socket() and not system.is_socket() else system)
    return MeshTaskConfig(path)


def task_id(task_class: str, input_bytes: bytes) -> str:
    return hashlib.sha256(task_class.encode() + input_bytes).hexdigest()


def run_task(config: MeshTaskConfig, task_class: str, input_bytes: bytes,
             deadline_s: int, timeout: float, max_attempts: int = 3,
             legacy_task_id: bytes | None = None) -> TaskResult | None:
    digest = hashlib.sha256(legacy_task_id if legacy_task_id is not None
                            else task_class.encode() + input_bytes).hexdigest()
    task = {"task_id": digest, "class": task_class,
            "deadline_s": deadline_s, "max_attempts": max_attempts}
    body = json.dumps({"task": task, "input_base64": base64.b64encode(input_bytes).decode("ascii"),
                       "mode": "auto"})
    try:
        with closing(UnixHTTPConnection(config.socket_path, timeout)) as conn:
            conn.request("POST", "/v1/task/run", body, {"Content-Type": "application/json"})
            with conn.getresponse() as response:
                if response.status != 200:
                    return None
                reply = json.load(response)
        if (not isinstance(reply, dict) or reply.get("status") != "completed"
                or not isinstance(reply.get("served_by"), str)
                or not reply["served_by"] or not isinstance(reply.get("result_base64"), str)):
            return None
        return TaskResult(base64.b64decode(reply["result_base64"], validate=True), reply["served_by"])
    except (OSError, ValueError, http.client.HTTPException, json.JSONDecodeError):
        return None
