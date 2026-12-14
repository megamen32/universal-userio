import base64
from dataclasses import replace
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from socketserver import UnixStreamServer
from threading import BoundedSemaphore, Event, Thread

import pytest

from universal_userio.ocr_task import Completed, Config, Unavailable, Unknown, plan_ocr, run_ocr


@pytest.fixture
def config(tmp_path):
    return Config(str(tmp_path / "core.sock"), None, "/bin/cat", "-", timeout=0.25)


def test_plan(config):
    assert plan_ocr(config) == ("mesh", "local")
    assert plan_ocr(replace(config, url="http://ocr")) == ("mesh", "external", "local")


@pytest.mark.parametrize("outcome", ["completed", "unknown", "hang", "drop", "invalid"])
def test_mesh_result_or_unknown(config, outcome):
    calls = []
    release = Event()

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            calls.append((self.path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
            if outcome == "hang":
                release.wait(5)
                return
            if outcome == "drop":
                return
            body = json.dumps({"status": "completed" if outcome == "invalid" else outcome,
                               "result_base64": "!" if outcome == "invalid" else "cmVtb3Rl",
                               "served_by": "worker"}).encode()
            self.send_response(200)
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    with UnixStreamServer(config.socket_path, Handler) as server:
        thread = Thread(target=server.handle_request)
        thread.start()
        slot = BoundedSemaphore(1)
        if outcome == "completed":
            slot.acquire()
        try:
            result = run_ocr(config, b"local", "image/png", slot)
        finally:
            release.set()
            thread.join()
    assert calls == [("/v1/task/run", {
        "task": {"task_id": hashlib.sha256(b"localocr:image").hexdigest(), "class": "ocr:image",
                 "deadline_s": 30, "max_attempts": 3},
        "input_base64": base64.b64encode(b"local").decode(), "mode": "auto"})]
    expected = (Completed("remote", "mesh-ocr", "worker") if outcome == "completed"
                else Unknown(hashlib.sha256(b"localocr:image").hexdigest()))
    assert result == expected


def test_external_with_busy_helper(config):
    observed = []

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            observed.append((self.headers["Content-Type"], self.rfile.read(int(self.headers["Content-Length"]))))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"text")

    slot = BoundedSemaphore(1)
    slot.acquire()
    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.handle_request)
        thread.start()
        url = f"http://127.0.0.1:{server.server_port}"
        assert run_ocr(replace(config, url=url), b"png", "image/png", slot) == Completed("text", "external-ocr")
        thread.join()
    assert observed == [("image/png", b"png")]
    assert run_ocr(replace(config, url=url), b"png", "image/png", slot) == Unavailable()


def test_attachment_preserves_unavailable_metadata(config, monkeypatch):
    from universal_userio.contracts import ChannelFile
    from universal_userio.mcp_files import mcp_attachment

    monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", config.socket_path)
    monkeypatch.setenv("USERIO_OCR_BINARY", "/missing/userio-ocr")
    monkeypatch.delenv("USERIO_OCR_URL", raising=False)
    metadata, blocks = mcp_attachment(ChannelFile("sample.png", "image/png", b"sample"), include_images=False)
    assert (metadata["extraction"], metadata["extraction_error"]) == ("unavailable", "ocr_unavailable")
    assert blocks == []
