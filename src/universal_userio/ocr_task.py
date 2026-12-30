"""Plan attachment OCR and execute it through the first available backend."""
import base64
from dataclasses import dataclass
import json
from pathlib import Path
import subprocess
from threading import BoundedSemaphore
from typing import Literal, Mapping
from urllib.request import Request, urlopen
from .mesh_task import MeshOutcomeUnknown, MeshTaskConfig, run_task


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


@dataclass(frozen=True)
class Unknown:
    task_id: str


# REMOVE_AFTER 2027-02-28: replace the Python OCR executor/fallback orchestration with
# the common Rust task adapter; preserve Mesh/external/local selection, slot bounds
# and the no-fallback-on-unknown contract. Keep OCR models and cached text.
def run_step(step: Step, config: Config, data: bytes, mime: str, slot: BoundedSemaphore) -> Completed | Unavailable | Unknown:
    try:
        if step == "mesh":
            result = run_task(MeshTaskConfig(config.socket_path), "ocr:image", data, 30, config.timeout,
                              legacy_task_id=data + b"ocr:image")
            if result is None:
                return Unavailable()
            try:
                text = result.result.decode()
            except UnicodeDecodeError:
                return Unknown(result.task_id)
            return Completed(text, "mesh-ocr", result.served_by)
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
    except MeshOutcomeUnknown as error:
        return Unknown(error.task_id)
    except (OSError, ValueError, subprocess.SubprocessError):
        return Unavailable()


def run_ocr(config: Config, data: bytes, mime: str, slot: BoundedSemaphore) -> Completed | Unavailable | Unknown:
    for step in plan_ocr(config):
        result = run_step(step, config, data, mime, slot)
        if not isinstance(result, Unavailable):
            return result
    return Unavailable()
