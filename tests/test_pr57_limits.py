"""Regression tests for the configurable media limits in PR #57."""

import base64
import hashlib
import importlib
import json
import sys
from pathlib import Path
from types import SimpleNamespace
from io import BytesIO

import pytest

from universal_userio.adapters import DionChannelAdapter
from universal_userio.contracts import ChannelFile
from universal_userio.limits import Limits, MiB
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.semantic_index import resolve_settings


def test_non_telegram_base64_download_uses_configured_limit(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    surface = UserIOMcpSurface(store, UserIOService(store, object(), object()))
    calls = []
    data = b"fixture attachment"

    def provider(self, **kwargs):
        calls.append(kwargs)
        return ChannelFile("fixture.txt", "text/plain", data)

    monkeypatch.setenv("MAX_MCP_FILE_BYTES", "123456")
    monkeypatch.setattr(DionChannelAdapter, "download", provider)
    result = surface.dispatch("userio.channels.download", {
        "file_ref": "dion:fixture", "attachment_index": 1, "mode": "base64",
    })

    assert calls == [{"file_ref": "fixture", "attachment_index": 1, "max_bytes": 123456}]
    assert result["ok"] is True
    assert result["file"]["encoding"] == "base64"
    assert result["file"]["sha256"] == hashlib.sha256(data).hexdigest()
    assert base64.b64decode(result["file"]["data"]) == data


def test_first_settings_save_without_limits_stores_empty_object(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    result = store.set_user_search_settings({"enabled": False})
    assert result["limits"] == {}
    assert json.loads(store.user_search_settings()["limits_json"]) == {}
    assert resolve_settings(store, environment={}).limits == Limits()


def test_partial_settings_saves_preserve_limits_without_reencoding(tmp_path):
    path = tmp_path / "userio.sqlite3"
    store = SQLiteUserIOStore(path)
    limits = {"mcp_file_bytes": 4096, "embedding_deadline_seconds": 30}
    assert store.set_user_search_settings({"limits": limits})["limits"] == limits
    for changes in ({"enabled": True}, {"dimensions": 1024}, {"enabled": False}):
        assert store.set_user_search_settings(changes)["limits"] == limits
        assert json.loads(store.user_search_settings()["limits_json"]) == limits
    reopened = SQLiteUserIOStore(path)
    assert reopened.user_search_settings_public()["limits"] == limits
    assert resolve_settings(reopened, environment={}).limits.mcp_file_bytes == 4096
    assert resolve_settings(reopened, environment={}).limits.embedding_deadline_seconds == 30
    assert reopened.set_user_search_settings({"limits": {}})["limits"] == {}


@pytest.fixture
def stt_module(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "src/universal_userio/voice"))
    module = importlib.import_module("agentcall_recording_transcribe")
    # The configuration and transport are isolated from real provider keys/calls.
    monkeypatch.setitem(sys.modules, "agentcall_realtime_bridge", SimpleNamespace(
        BackendConfig=SimpleNamespace(from_environment=lambda: SimpleNamespace(
            language="en", request_timeout=30, stt_api_key="", stt_url="http://127.0.0.1:1/stt",
        )),
    ))
    monkeypatch.delenv("USERIO_MESH_CORE_SOCKET", raising=False)
    return module


def test_stt_http_response_larger_than_one_mib_is_not_truncated(stt_module, monkeypatch):
    text = "x" * (MiB + 100)
    raw = json.dumps({"text": text}).encode()
    monkeypatch.setattr(stt_module.urllib.request, "urlopen", lambda *a, **k: BytesIO(raw))
    result = stt_module.post_stt(b"\x00\x00" * 160, 8000, limits=Limits(stt_response_bytes=2 * MiB))
    assert result["text"] == text


@pytest.mark.parametrize("extra", [0, 1])
def test_stt_http_response_enforces_exact_configured_boundary(stt_module, monkeypatch, extra):
    raw = json.dumps({"text": "x" * (2 * MiB - len(json.dumps({"text": ""}).encode()) + extra)}).encode()
    assert len(raw) == 2 * MiB + extra
    reads = []

    class Response(BytesIO):
        def read(self, n=-1):
            reads.append(n)
            return super().read(n)

    monkeypatch.setenv("USERIO_STT_MAX_RESPONSE_BYTES", str(2 * MiB))
    monkeypatch.setattr(stt_module.urllib.request, "urlopen", lambda *a, **k: Response(raw))
    if extra:
        with pytest.raises(ValueError, match="USERIO_STT_MAX_RESPONSE_BYTES"):
            stt_module.post_stt(b"\x00\x00" * 160, 8000)
    else:
        assert stt_module.post_stt(b"\x00\x00" * 160, 8000) == json.loads(raw)
    assert reads == [2 * MiB + 1]

def test_previously_double_encoded_limits_are_read_and_repaired(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    limits = {"mcp_file_bytes": 8192, "stt_response_bytes": 32768}
    store.set_user_search_settings({"limits": limits})
    # Simulate the persisted state left by multiple partial saves on the old branch.
    encoded = json.dumps(json.dumps(json.dumps(limits)))
    with store._connection:
        store._connection.execute("UPDATE user_search_settings SET limits_json=?", (encoded,))
    assert store.user_search_settings_public()["limits"] == limits
    assert resolve_settings(store, environment={}).limits.mcp_file_bytes == 8192
    assert store.set_user_search_settings({"enabled": False})["limits"] == limits
    assert json.loads(store.user_search_settings()["limits_json"]) == limits


def test_invalid_explicit_limits_do_not_overwrite_existing_settings(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    limits = {"mcp_file_bytes": 8192}
    store.set_user_search_settings({"limits": limits})
    with pytest.raises(ValueError, match="limits must be an object"):
        store.set_user_search_settings({"limits": "not an object"})
    assert store.user_search_settings_public()["limits"] == limits
