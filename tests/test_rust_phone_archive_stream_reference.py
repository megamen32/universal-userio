"""Existing HTTP byte-range and actual held native file-stream source boundary."""
from pathlib import Path
import ast
import re
import pytest

ROOT = Path(__file__).resolve().parents[1]


def test_actual_legacy_range_and_held_stream_contract():
    module = ast.parse((ROOT / "src/universal_userio/call_audio.py").read_text())
    legacy = next(n for n in module.body if isinstance(n, ast.FunctionDef) and n.name == "byte_range")
    ns = {"re": re}
    exec(compile(ast.Module(body=[legacy], type_ignores=[]), "legacy", "exec"), ns)
    for raw, expected in [(None, (0, 45, 200)), ("bytes=1-3", (1, 3, 206)),
                          ("bytes=-2", (44, 45, 206)), ("bytes=44-100", (44, 45, 206)),
                          ("bytes=0-", (0, 45, 206)), ("bytes=-100", (0, 45, 206))]:
        assert ns["byte_range"](raw, 46) == expected
    for raw in ["bytes=46-", "bytes=-0", "bytes=4-1", "bytes=1-2,3-4", "bytes=-", "items=1-2"]:
        with pytest.raises(ValueError):
            ns["byte_range"](raw, 46)
    native = (ROOT / "rust/userio-read-store/src/phone_archive_stream.rs").read_text()
    assert "read_exact(&mut buffer[..length])" in native
    assert "65536" in native
    assert "self.recheck_all()" in native
    assert "open(" not in native
    listener = (ROOT / "rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    assert "serve_phone_audio_received(request)" in listener
    assert "audio.verify_before_response()" in listener
    assert "audio.read_next(&mut chunk)" in listener
    assert "Content-Range: bytes */{size}" in listener
