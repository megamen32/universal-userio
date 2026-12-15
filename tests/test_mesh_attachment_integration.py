"""Public attachment boundary against a disposable mesh-core service.

Set MESH_CORE_SERVICE to a locally built canonical mesh-core-service binary.
The executor and attachment are synthetic; no provider or OCR service is used.
"""
import base64
import json
import os
from pathlib import Path
import shutil
import socketserver
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler

import pytest

from universal_userio.contracts import ChannelFile
from universal_userio.mcp_surface import UnifiedChannels, UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_attachment_mesh_and_fallback(tmp_path, monkeypatch, capfd):
    binary = os.environ.get("MESH_CORE_SERVICE") or shutil.which("mesh-core-service")
    if not binary:
        pytest.skip("set MESH_CORE_SERVICE to the canonical mesh-core-service binary")
    socket = tmp_path / "mesh.sock"
    config = tmp_path / "mesh.json"
    config.write_text(json.dumps({"executors": {"ocr:image": ["/usr/bin/printf", "synthetic OCR"]}}))
    monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", str(socket))
    monkeypatch.setenv("USERIO_OCR_BINARY", "/usr/bin/printf")
    monkeypatch.setenv("USERIO_OCR_MODELS", "fallback OCR")
    monkeypatch.setenv("MESH_NODE_ID", "isolated-node")
    monkeypatch.delenv("USERIO_OCR_URL", raising=False)
    image = (Path(__file__).parent / "fixtures" / "userio-ocr.png").read_bytes()
    monkeypatch.setattr(UnifiedChannels, "download", lambda self, **kwargs: ChannelFile("synthetic.png", "image/png", image))
    store = SQLiteUserIOStore(tmp_path / "isolated.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, None, None))

    def download():
        response = json_rpc_response(surface, {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "userio.channels.download", "arguments": {"file_ref": "max:synthetic", "mode": "mcp_resource", "include_images": False},
            "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {},
                      "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"}},
        }})
        return response["result"]["structuredContent"]["file"]

    process = subprocess.Popen([binary, "--socket", str(socket), "--config", str(config)],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 5
        while not socket.exists() and process.poll() is None and time.monotonic() < deadline:
            time.sleep(0.02)
        assert socket.exists(), "disposable mesh-core service did not start"
        result = download()
        assert (result["extraction"], result["text"], result["served_by"]) == ("mesh-ocr", "synthetic OCR", "isolated-node")
    finally:
        process.terminate()
        process.wait(timeout=5)

    monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", str(tmp_path / "missing.sock"))
    result = download()
    assert (result["extraction"], result["text"]) == ("oar-ocr", "fallback OCR")
    assert "served_by" not in result

    class Malformed(BaseHTTPRequestHandler):
        def do_POST(self):
            self.rfile.read(int(self.headers["Content-Length"]))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"{malformed")

        def log_message(self, *args):
            pass

    malformed = tmp_path / "bad.sock"
    with socketserver.UnixStreamServer(str(malformed), Malformed) as server:
        server.timeout = 5
        thread = threading.Thread(target=server.handle_request)
        thread.start()
        try:
            monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", str(malformed))
            result = download()
            assert (result["extraction"], result["extraction_error"]) == ("unavailable", "mesh_outcome_unknown")
            assert result["mesh_task_id"]
            assert "text" not in result
            assert "served_by" not in result
        finally:
            thread.join(timeout=5)
    captured = capfd.readouterr()
    assert "synthetic OCR" not in captured.out + captured.err
    assert base64.b64encode(image).decode() not in captured.out + captured.err
