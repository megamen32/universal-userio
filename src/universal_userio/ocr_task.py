"""Plan attachment OCR and execute it through the first available backend."""
import base64
from contextlib import closing
from dataclasses import dataclass
import hashlib
import http.client
import json
from pathlib import Path
import socket
import subprocess
from threading import BoundedSemaphore
from typing import Literal, Mapping
from urllib.request import Request, urlopen


@dataclass(frozen=True)
class Config:
    socket_path: str
    url: str | None
    binary: str
    models: str
    timeout: float = 30


def configuration(env: Mapping[str, str], user_socket: Path) -> Config:
    path = env.get("USERIO_MESH_CORE_SOCKET")
    if not path:
        system = Path("/run/mesh-core/service.sock")
        path = str(user_socket if user_socket.is_socket() and not system.is_socket() else system)
    return Config(path, env.get("USERIO_OCR_URL"), env.get("USERIO_OCR_BINARY", "/opt/userio-ocr/userio-ocr"),
                  env.get("USERIO_OCR_MODELS", "/opt/userio-ocr/models"))


Step = Literal["mesh", "external", "local"]


def plan_ocr(config: Config) -> tuple[Step, ...]:
    return ("mesh", "external", "local") if config.url else ("mesh", "local")


@dataclass(frozen=True)
class Completed:
    text: str
    extraction: str
    served_by: str | None = None


@dataclass(frozen=True)
class Unavailable:
    pass


class UnixHTTPConnection(http.client.HTTPConnection):
    def __init__(self, path: str, timeout: float):
        super().__init__("localhost", timeout=timeout)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)


def run_step(step: Step, config: Config, data: bytes, mime: str, slot: BoundedSemaphore) -> Completed | Unavailable:
    try:
        if step == "mesh":
            task = {"task_id": hashlib.sha256(data + b"ocr:image").hexdigest(), "class": "ocr:image",
                    "deadline_s": 30, "max_attempts": 3}
            body = json.dumps({"task": task, "input_base64": base64.b64encode(data).decode("ascii"), "mode": "auto"})
            with closing(UnixHTTPConnection(config.socket_path, config.timeout)) as conn:
                conn.request("POST", "/v1/task/run", body, {"Content-Type": "application/json"})
                with conn.getresponse() as response:
                    if response.status != 200:
                        return Unavailable()
                    reply = json.load(response)
            if not isinstance(reply, dict) or reply.get("status") != "completed":
                return Unavailable()
            node = reply.get("served_by")
            if not isinstance(node, str) or not node or not isinstance(reply.get("result_base64"), str):
                return Unavailable()
            return Completed(base64.b64decode(reply["result_base64"], validate=True).decode(), "mesh-ocr", node)
        if step == "external":
            request = Request(config.url, data=data, headers={"Content-Type": mime})
            with urlopen(request, timeout=config.timeout) as response:
                return Completed(response.read().decode(), "external-ocr")
        if not slot.acquire(blocking=False):
            return Unavailable()
        try:
            result = subprocess.run([config.binary, config.models], input=data, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, timeout=60, check=True)
            return Completed(result.stdout.decode("utf-8", errors="replace"), "oar-ocr")
        finally:
            slot.release()
    except (OSError, ValueError, http.client.HTTPException, subprocess.SubprocessError):
        return Unavailable()


def run_ocr(config: Config, data: bytes, mime: str, slot: BoundedSemaphore) -> Completed | Unavailable:
    for step in plan_ocr(config):
        result = run_step(step, config, data, mime, slot)
        if isinstance(result, Completed):
            return result
    return Unavailable()
