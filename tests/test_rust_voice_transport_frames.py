"""Actual private worker stream relay with synthetic in-memory pipes."""
import asyncio
import importlib
import json
import sys
import types
from unittest.mock import AsyncMock, Mock, patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_transport_frame=fn))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_transport_frames")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


async def relay(kind,incoming,outgoing,expect_refusal=False):
    controller=fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(),{})
    reader=asyncio.StreamReader();reader.feed_data(incoming);reader.feed_eof()
    stdout=asyncio.StreamReader();stdout.feed_data(outgoing);stdout.feed_eof()
    stdin=AsyncMock();stdin.write=Mock();stdin.close=Mock()
    writer=AsyncMock();writer.write=Mock();writer.close=Mock()
    process=types.SimpleNamespace(stdin=stdin,stdout=stdout,returncode=0,wait=AsyncMock())
    request={"call":{"max_seconds":30,"admission_id":"fixture","history_account_ref":"fixture"},"rtc_auth_url":"fixture"}
    with patch.object(fixtures.bridge.asyncio,"create_subprocess_exec",new=AsyncMock(return_value=process)):
        invoke=(controller.stream_matrix_transport if kind=="matrix" else controller.stream_telegram_transport)
        if expect_refusal and kind=="telegram":
            with pytest.raises(ValueError):await invoke(request,reader,writer)
        else:
            await invoke(request,reader,writer)
    return [call.args[0] for call in stdin.write.call_args_list][1:], [call.args[0] for call in writer.write.call_args_list]


@pytest.mark.parametrize("kind,input_kind",[("matrix","matrix_crypto_result"),("telegram","rpc_result")])
def test_actual_native_frame_gate_preserves_raw_bytes(monkeypatch,kind,input_kind):
    seen=[]
    def validate(mode,line):seen.append((mode,line));return True
    install_selected(monkeypatch,validate)
    incoming=('{ "type" : "'+input_kind+'", "fixture" : true }\r\n').encode()
    outgoing=b'{ "event":"fixture","value":2 }\n'
    received,relayed=asyncio.run(relay(kind,incoming,outgoing))
    assert received==[incoming] and relayed==[outgoing]
    assert set(seen)=={(kind+"_control",incoming),(kind+"_event",outgoing)}


@pytest.mark.parametrize("kind,input_kind",[("matrix","matrix_crypto_result"),("telegram","rpc_result")])
def test_native_frame_refusal_happens_before_worker_write(monkeypatch,kind,input_kind):
    install_selected(monkeypatch,lambda mode,line: mode.endswith("_event"))
    incoming=('{ "type":"'+input_kind+'" }\n').encode()
    received,_=asyncio.run(relay(kind,incoming,b"",expect_refusal=True))
    assert received==[]
