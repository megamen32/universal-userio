"""Actual prerecorded wait-bank loader, only synthetic local fixtures."""
import json
import sys
import types
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


@pytest.fixture
def bank(monkeypatch,tmp_path):
    root = tmp_path/"wait-prompts"
    root.mkdir()
    rows = [{"text":f"Fixture {i}", "file":f"part-{i}.wav", "ignored":i} for i in range(30)]
    for i,row in enumerate(rows):
        (root/row["file"]).write_bytes(bytes([i,0])*1600)
    manifest = json.dumps(rows,ensure_ascii=False)
    (root/"manifest.json").write_text(manifest)
    monkeypatch.setenv("AGENTCALL_ASSET_ROOT",str(tmp_path))
    return root,rows,manifest


def test_selected_existing_loader_uses_manifest_order_and_quality(bank,monkeypatch):
    bridge = fixtures.bridge
    _,rows,manifest = bank
    seen = []
    def native(text):
        seen.append(text)
        return [(row["text"],row["file"]) for row in json.loads(text)]
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(
        evaluate=lambda _: None, speech_wait_manifest=native))
    checked = []
    def quality(pcm,tag,text):
        checked.append((bytes(pcm),tag,text))
        return pcm
    with patch.object(bridge,"wav_to_native_pcm",side_effect=lambda raw: bridge.SpeechPCM(raw,12000)), \
         patch.object(bridge.CallController,"_require_real_pcm",side_effect=quality):
        assets = bridge.load_wait_prompts()
    assert [(text,bytes(pcm),pcm.sample_rate) for text,pcm in assets] == [
        (row["text"],bytes([i,0])*1600,12000) for i,row in enumerate(rows)]
    assert checked == [(bytes([i,0])*1600,"prepared-wait",row["text"]) for i,row in enumerate(rows)]
    assert seen == [manifest]


def test_missing_selected_manifest_refuses_before_wav_read(bank,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge = fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _: None))
    with patch.object(bridge,"wav_to_native_pcm",side_effect=AssertionError("unexpected asset read")):
        with pytest.raises(CoreBindingError):
            bridge.load_wait_prompts()


def test_selected_invalid_native_rows_refused_before_any_asset(bank,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge = fixtures.bridge
    _,rows,_ = bank
    broken = [(row["text"],row["file"]) for row in rows]
    broken[-1] = ("invalid",None)
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(
        evaluate=lambda _: None, speech_wait_manifest=lambda _: broken))
    with patch.object(bridge,"wav_to_native_pcm",side_effect=AssertionError("unexpected asset read")):
        with pytest.raises(CoreBindingError):
            bridge.load_wait_prompts()
