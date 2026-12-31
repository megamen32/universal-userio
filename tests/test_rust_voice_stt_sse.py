"""Selected direct streaming STT, synthetic audio/callbacks only, no sockets."""
import asyncio
import audioop
from dataclasses import replace
import io
import sys
import types
import urllib.error
import urllib.request
from unittest.mock import patch
import wave
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_stt_http import config,PCM,fixture_digital_silence


class Stream:
    def __init__(self,events):
        self.events=iter(events)
        self.reads=[]
        self.closed=0
    def next_event(self):
        value=next(self.events,None)
        self.reads.append(value)
        if isinstance(value,Exception):raise value
        return value
    def close(self):
        self.closed+=1


def select(monkeypatch,transport=None):
    module=types.SimpleNamespace(evaluate=lambda _:None,
        voice_digital_silence=fixture_digital_silence,
        speech_pcm_resample=lambda data,source,target,state:audioop.ratecv(data,2,1,source,target,state))
    if transport is not None:module.speech_stt_http_stream=transport
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",module)


def test_actual_selected_stream_callbacks_received_before_next_read_and_done(config,monkeypatch):
    bridge=fixtures.bridge
    config=replace(config,stt_stream=True)
    stream=Stream([("transcript.text.delta","first "),("transcript.text.delta","second"),
                   ("transcript.text.done","  first second  "),AssertionError("read after terminal")])
    seen=[];deltas=[]
    def native(*args):
        seen.append(args)
        return 200,stream
    def on_delta(value):
        assert len(stream.reads)==len(deltas)+1
        deltas.append(value)
    select(monkeypatch,native)
    with patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")), \
         patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        result=bridge.LocalSpeechPipeline(config).transcribe(PCM,on_delta=on_delta)
    assert type(result) is str and result=="first second"
    assert deltas==["first ","second"] and stream.closed==1 and len(stream.reads)==3
    assert len(seen)==1
    url,key,model,language,boundary,wav,timeout=seen[0]
    assert (url,key,model,language,timeout)==(config.stt_url,config.stt_api_key,config.stt_model,"ru",12.5)
    assert boundary.startswith("agentcall-") and len(boundary)==42
    with wave.open(io.BytesIO(wav),"rb") as reader:
        assert reader.getframerate()==48000
        assert reader.readframes(reader.getnframes())==audioop.ratecv(PCM,2,1,8000,48000,None)[0]


@pytest.mark.parametrize("event",["callback","cancel","incomplete","malformed"])
def test_selected_stream_closes_on_callback_cancel_or_invalid_terminal(config,monkeypatch,event):
    bridge=fixtures.bridge
    config=replace(config,stt_stream=True)
    events=[("transcript.text.delta","synthetic")]
    if event=="malformed":events.append(ValueError("invalid transcription stream event"))
    stream=Stream(events)
    select(monkeypatch,lambda *_:(200,stream))
    def on_delta(_):
        if event=="callback":raise RuntimeError("fixture callback failed")
        if event=="cancel":raise asyncio.CancelledError()
    with patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(RuntimeError if event=="callback" else (asyncio.CancelledError if event=="cancel" else ValueError)):
            bridge.LocalSpeechPipeline(config).transcribe(PCM,on_delta=on_delta)
    assert stream.closed==1


def test_selected_stream_missing_binding_http_refusal_without_retry(config,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    config=replace(config,stt_stream=True)
    select(monkeypatch)
    with patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).transcribe(PCM)
    seen=[]
    select(monkeypatch,lambda *args:seen.append(args) or (503,None))
    with patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(urllib.error.HTTPError) as error:
            bridge.LocalSpeechPipeline(config).transcribe(PCM)
    assert error.value.code==503 and len(seen)==1


def test_explicit_rollback_https_stream_keeps_original_callback(config,monkeypatch):
    bridge=fixtures.bridge
    config=replace(config,stt_url=config.stt_url.replace("http:","https:"),stt_stream=True)
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    response=[b'data: {"type":"transcript.text.delta","delta":"fixture"}\n',b"\n",
              b'data: {"type":"transcript.text.done","text":" fixture done "}\n',b"\n"]
    class Context:
        def __enter__(self):return response
        def __exit__(self,*args):pass
    deltas=[]
    with patch.object(urllib.request,"urlopen",return_value=Context()) as legacy:
        result=bridge.LocalSpeechPipeline(config).transcribe(PCM,on_delta=deltas.append)
    assert result=="fixture done" and deltas==["fixture"]
    assert legacy.call_args.kwargs["timeout"]==12.5


@pytest.mark.parametrize("route",["https","proxy"])
def test_selected_stream_unported_routes_fail_closed(config,monkeypatch,route):
    bridge=fixtures.bridge
    config=replace(config,stt_stream=True)
    if route=="https":
        config=replace(config,stt_url=config.stt_url.replace("http:","https:"))
    else:
        monkeypatch.setattr(urllib.request,"getproxies",lambda:{"http":"http://fixture-proxy.invalid:80"})
        monkeypatch.setattr(urllib.request,"proxy_bypass",lambda _:False)
    select(monkeypatch,lambda *_:pytest.fail("unproven route cannot dispatch"))
    with patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(ValueError,match="native STT"):
            bridge.LocalSpeechPipeline(config).transcribe(PCM)
