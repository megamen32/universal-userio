"""Actual host media pump, synthetic frames and nonsecret PCM only."""
import asyncio
import audioop
import struct
import sys
import types
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


def resample(data,source,target,state):
    return audioop.ratecv(data,2,1,source,target,state)


class Media:
    def __init__(self,seen):
        self.seen=seen
        self.archive_state=self.input_state=None
    def classify(self,kind):
        self.seen.append(("classify",kind))
        return {0:0,0x10:8000,0x16:48000}.get(kind)
    def redact(self,pcm,rate,active):
        self.seen.append(("redact",pcm,rate,active))
        return (bytes(len(pcm)),pcm if rate==8000 else resample(pcm,rate,8000,None)[0]) if active else (pcm,None)
    def archive(self,pcm,rate,target):
        self.seen.append(("archive",pcm,rate,target))
        if rate==target:
            return pcm
        data,self.archive_state=resample(pcm,rate,target,self.archive_state)
        return data
    def recognition(self,pcm,rate):
        self.seen.append(("recognition",pcm,rate))
        if rate==8000:
            return pcm
        data,self.input_state=resample(pcm,rate,8000,self.input_state)
        return data
    def partial(self,pcm,active):
        self.seen.append(("partial",pcm,active))
        size=len(pcm)//2*2
        return bytes(size) if active else pcm[:size]


@pytest.fixture
def selected(monkeypatch):
    seen=[]
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _:None,
        voice_incoming_media=lambda:Media(seen),speech_pcm_resample=resample))
    return seen


def frame(kind,data):
    return struct.pack("!BH",kind,len(data))+data


class Recorder:
    sample_rate=16000
    def __init__(self,events):
        self.events=events
    def incoming(self,pcm):
        self.events.append(("record",pcm))
    def fail(self,error):
        self.events.append(("fail",error))


class Entry:
    active=False
    def __init__(self,events):
        self.events=events
    def hear(self,pcm):
        self.events.append(("monitor",pcm))


def test_actual_incoming_pump_independent_stream_states_and_redaction(selected):
    bridge=fixtures.bridge
    one=struct.pack("<960h",*range(960))
    two=struct.pack("<960h",*range(-480,480))
    three=struct.pack("<960h",*range(480,1440))
    events=[]
    recorder=Recorder(events)
    entry=Entry(events)
    class Reader:
        def __init__(self):
            self.i=0
            self.frames=iter([(0x16,one,False),(0x05,b"ignored",False),
                              (0x16,two,True),(0x16,three,False),(0,b"",False)])
            self.pending=b""
        async def readexactly(self,n):
            if n==0:return b""
            if not self.pending:
                kind,data,entry.active=next(self.frames)
                self.pending=frame(kind,data)
            result,self.pending=self.pending[:n],self.pending[n:]
            return result
    async def run():
        q=asyncio.Queue();closed=asyncio.Event()
        await bridge.pump_audio(Reader(),q,closed,recorder=recorder,code_entry=entry,
                                on_recording_failure=lambda:events.append(("record-check",)))
        assert closed.is_set()
        return [q.get_nowait() for _ in range(q.qsize())]
    actual=asyncio.run(run())
    cleaned=[one,bytes(len(two)),three]
    stt_state=archive_state=None
    expected_events=[];expected_queue=[]
    for i,chunk in enumerate(cleaned):
        if i==1:
            expected_events.append(("monitor",resample(two,48000,8000,None)[0]))
        archived,archive_state=resample(chunk,48000,16000,archive_state)
        recognized,stt_state=resample(chunk,48000,8000,stt_state)
        expected_events.extend([("record",archived),("record-check",)])
        expected_queue.append(recognized)
    assert events==expected_events
    assert actual==expected_queue+[None]
    assert selected==[
        ("classify",0x16),("redact",one,48000,False),("archive",one,48000,16000),("recognition",one,48000),
        ("classify",0x05),("classify",0x16),("redact",two,48000,True),
        ("archive",cleaned[1],48000,16000),("recognition",cleaned[1],48000),
        ("classify",0x16),("redact",three,48000,False),("archive",three,48000,16000),
        ("recognition",three,48000),("classify",0)]


@pytest.mark.parametrize("backend",["rust","python"])
def test_partial_private_pcm_never_reaches_recorder(backend,selected,monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION",backend)
    bridge=fixtures.bridge
    events=[];entry=Entry(events);entry.active=True
    async def run():
        reader=asyncio.StreamReader();queue=asyncio.Queue();closed=asyncio.Event()
        reader.feed_data(frame(0x10,b"\x05\x00"*160)[:104]);reader.feed_eof()
        await bridge.pump_audio(reader,queue,closed,recorder=Recorder(events),code_entry=entry)
        assert closed.is_set()
        assert queue.get_nowait() is None
    asyncio.run(run())
    assert events==[("record",bytes(100)),("fail","received_frame_incomplete")]
    if backend=="rust":
        assert selected==[("partial",b"\x05\x00"*50+b"\x05",True)]


def test_cancelled_private_pcm_marks_incomplete_without_any_recording(selected):
    bridge=fixtures.bridge
    events=[];entry=Entry(events);entry.active=True
    async def run():
        ready=asyncio.Event()
        class Reader:
            async def readexactly(self,n):
                if n==3:return frame(0x10,bytes(320))[:3]
                ready.set()
                await asyncio.Future()
        queue=asyncio.Queue();closed=asyncio.Event()
        task=asyncio.create_task(bridge.pump_audio(Reader(),queue,closed,recorder=Recorder(events),code_entry=entry))
        await ready.wait()
        task.cancel()
        with pytest.raises(asyncio.CancelledError):await task
        assert closed.is_set()
        assert queue.get_nowait() is None
    asyncio.run(run())
    assert events==[("fail","received_frame_incomplete")]
    assert selected==[("partial",b"",True)]


def test_missing_selected_media_refuses_and_closes_queue(monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _:None))
    async def run():
        reader=asyncio.StreamReader();queue=asyncio.Queue();closed=asyncio.Event()
        reader.feed_data(frame(0x10,bytes(320)));reader.feed_eof()
        with pytest.raises(CoreBindingError):
            await bridge.pump_audio(reader,queue,closed)
        assert closed.is_set() and queue.get_nowait() is None
    asyncio.run(run())
