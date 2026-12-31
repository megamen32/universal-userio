"""Actual manifest worker with injected PCM chunks; no real audio or provider."""
import importlib
import json
import os
import struct
import sys
import types
from unittest.mock import Mock
import pytest
import test_portable_transcription as original
from test_rust_voice_transcription_claim import CALL


SILENCE=struct.pack("<4h",100,100,100,100)
SPEECH=struct.pack("<4h",100,-100,100,-100)


def fixture(monkeypatch,tmp_path):
    folder=tmp_path/CALL;folder.mkdir()
    manifest=folder/"manifest.json"
    monkeypatch.setattr(original.transcribe,"validate_manifest",lambda value:(manifest,{"callId":CALL,
        "tracks":{"caller":"caller.wav","assistant":"assistant.wav"},"complete":True,"direction":"incoming"}))
    class Reader:
        def __init__(self,path,mode):
            self.chunks=iter((SILENCE,SPEECH,b"") if path.endswith("caller.wav") else (SPEECH,b""))
        def __enter__(self):return self
        def __exit__(self,*args):pass
        def getframerate(self):return 8000
        def readframes(self,count):
            assert count==480000
            return next(self.chunks)
    monkeypatch.setattr(original.transcribe.wave,"open",Reader)
    return manifest


def install_selected(monkeypatch,factory,silence=None):
    def evaluate(raw):
        request=json.loads(raw)
        # Both cursor fixtures return text-only or refused speech, never
        # provider-timed intervals. The timeline core receives no intervals.
        assert request["operation"]=="archive.timeline_rows"
        assert request["input"]=={"caller":[],"assistant":[]}
        return json.dumps({"version":1,"request_id":request["request_id"],
                           "ok":True,"result":{"rows":[]}}).encode()
    def recognized_segments(value,offset,duration):
        assert value=={"text":"fixture segment"}
        assert duration==4/8000 and offset in (0,4/8000)
        return [{"start":offset,"end":offset+duration,"text":"fixture segment",
                 "timingSource":"chunk"}]
    def artifact_write(stream,payload):
        # The production caller owns the synthetic archive and readback;
        # satisfy only the required native already-open stream ABI.
        assert os.fstat(stream.fileno()).st_size==0
        written=stream.write(payload)
        stream.flush()
        os.fsync(stream.fileno())
        return written
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,
        voice_transcription_cursor=factory,voice_digital_silence=silence,
        archive_artifact_write=artifact_write,voice_recognized_segments=recognized_segments))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_transcription_chunk")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)
    publication=importlib.import_module("universal_userio.voice.agentcall_transcription_publication")
    monkeypatch.setattr(publication,"configured_read_evaluator",lambda:evaluate)
    segments=importlib.import_module("universal_userio.voice.agentcall_transcription_segments")
    monkeypatch.setattr(segments,"configured_read_evaluator",lambda:evaluate)
    monkeypatch.setattr(original.transcribe,"_timeline_read_evaluator",lambda:evaluate)


def test_actual_worker_track_cursor_preserves_independent_offsets(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    states=[]
    class Cursor:
        def __init__(self,rate):self.rate=rate;self.position=0;self.chunks=[]
        def next(self,pcm,elapsed):
            self.chunks.append((pcm,elapsed))
            offset=self.position/self.rate
            self.position+=len(pcm)//2
            return offset,len(pcm)/(2*self.rate),pcm!=SILENCE
    def factory(rate):
        state=Cursor(rate);states.append(state);return state
    install_selected(monkeypatch,factory)
    provider=Mock(return_value={"text":"fixture segment"})
    result=original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    assert provider.call_count==2
    assert [entry["start"] for entry in result["tracks"]["caller"]["segments"]]==[4/8000]
    assert [entry["start"] for entry in result["tracks"]["assistant"]["segments"]]==[0]
    assert result["status"]=="COMPLETE" and result["timelineStatus"]=="UNAVAILABLE"
    assert len(states)==2 and [state.position for state in states]==[8,4]
    assert json.loads((manifest.parent/"transcript.json").read_text())==result


def test_native_cursor_refusal_precedes_provider(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    class Refused:
        def next(self,pcm,elapsed):raise ValueError("fixture chunk refusal")
    install_selected(monkeypatch,lambda rate:Refused())
    provider=Mock(return_value={"text":"fixture"})
    result=original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    assert result["status"]=="INCOMPLETE" and result["error"]=="ValueError"
    provider.assert_not_called()
    assert json.loads((manifest.parent/"transcript.json").read_text())==result


def test_shared_native_silence_predicate_used_by_actual_live_and_archive(monkeypatch):
    seen=[]
    def predicate(pcm):seen.append(pcm);return True
    install_selected(monkeypatch,None,predicate)
    from test_voice_engine_fast_agent import bridge
    assert bridge.LocalSpeechPipeline.is_digital_silence(SPEECH) is True
    assert original.transcribe.digital_silence(SPEECH) is True
    assert seen==[SPEECH,SPEECH]


def test_native_silence_audioop_oracle_and_cursor_deadline_if_built():
    import audioop
    import random
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_transcription_cursor"):pytest.skip("native cursor not built")
    rng=random.Random(42)
    for count in (1,2,3,4,11,100):
        for _ in range(50):
            baseline=rng.randrange(-32768,32768)
            samples=[max(-32768,min(32767,baseline+rng.randrange(-3,4))) for _ in range(count)]
            pcm=struct.pack("<"+"h"*count,*samples)
            expected=audioop.max(audioop.bias(pcm,2,-audioop.avg(pcm,2)),2)<=1
            assert native.voice_digital_silence(pcm) is expected
    assert native.voice_digital_silence(b"") is True
    with pytest.raises(ValueError):native.voice_digital_silence(b"x")
    cursor=native.voice_transcription_cursor(8000)
    assert cursor.next(SILENCE,0)==(0.0,4/8000,False)
    with pytest.raises(TimeoutError):cursor.next(SPEECH,1100.001)
    assert cursor.next(SPEECH,1100)==(4/8000,4/8000,True)
