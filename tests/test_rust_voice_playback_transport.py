"""Actual playback writer lifecycle with synthetic PCM and no network."""
import asyncio
import struct
import sys
import types
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class Packetizer:
    def __init__(self,rate,seen):
        self.rate = rate
        self.seen = seen
        self.pending = bytearray()
        self.frame_size = rate*2//50
        self.seen.append(("new",rate))
    def push(self,chunk):
        self.seen.append(("push",chunk))
        self.pending.extend(chunk)
    def packet(self,payload):
        kind = {8000:0x10,48000:0x16}[self.rate]
        return struct.pack("!BH",kind,len(payload))+payload
    def next_packet(self):
        if len(self.pending)<self.frame_size:
            return None
        payload = bytes(self.pending[:self.frame_size])
        del self.pending[:self.frame_size]
        self.seen.append(("next",payload))
        return self.packet(payload)
    def finish_packet(self):
        self.seen.append(("finish",bytes(self.pending)))
        if not self.pending:
            return None
        return self.packet(bytes(self.pending).ljust(self.frame_size,b"\x00"))


@pytest.fixture
def selected(monkeypatch):
    seen = []
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(
        evaluate=lambda _: None,voice_playback_packetizer=lambda rate:Packetizer(rate,seen)))
    return seen


class Writer:
    paces_audio = True
    def __init__(self,rate,stop=None):
        self.sample_rate = rate
        self.events = []
        self.stop = stop
    def write(self,packet):
        self.events.append(("write",packet))
    async def drain(self):
        self.events.append(("drain",))
        if self.stop is not None:
            self.stop.set()
    async def finish_audio(self,should_stop):
        self.events.append(("finish_audio",should_stop()))


@pytest.mark.parametrize("rate,kind",[(8000,0x10),(48000,0x16)])
def test_actual_pcm_stream_fragmentation_padding_and_finish(selected,rate,kind):
    bridge = fixtures.bridge
    size = rate*2//50
    blocks = [b"\x01\x00"*(size//4),b"\x02\x00"*(size//2),b"\x03\x00"*10]
    payload = b"".join(blocks)
    writer = Writer(rate)
    closed = []
    def chunks():
        try:
            for part in blocks:
                yield bridge.SpeechPCM(part,rate,1.0)
        finally:
            closed.append(True)
    asyncio.run(bridge.send_pcm_stream(writer,chunks(),asyncio.Event(),speed=1.0,
                                      on_first_pcm=lambda:writer.events.append(("first",))))
    frame1 = struct.pack("!BH",kind,size)+payload[:size]
    frame2 = struct.pack("!BH",kind,size)+payload[size:].ljust(size,b"\x00")
    assert writer.events == [("write",frame1),("first",),("drain",),
                             ("write",frame2),("drain",),("finish_audio",False)]
    assert closed == [True]
    assert selected == [("new",rate),("push",blocks[0]),("push",blocks[1]),
                        ("next",payload[:size]),("push",blocks[2]),("finish",payload[size:])]


def test_actual_playback_stop_does_not_send_or_pad_pending(selected):
    bridge = fixtures.bridge
    stop = asyncio.Event()
    writer = Writer(8000,stop)
    closed = []
    chunk = bridge.SpeechPCM(b"\x01\x00"*400,8000,1.0)
    def chunks():
        try:
            yield chunk
            pytest.fail("stopped stream consumed another chunk")
        finally:
            closed.append(True)
    asyncio.run(bridge.send_pcm_stream(writer,chunks(),asyncio.Event(),stop,speed=1.0))
    assert writer.events == [("write",struct.pack("!BH",0x10,320)+chunk[:320]),
                             ("drain",),("finish_audio",True)]
    assert closed == [True]
    assert selected == [("new",8000),("push",chunk),("next",chunk[:320])]


def test_missing_selected_packetizer_never_writes(monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge = fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _: None))
    writer = Writer(8000)
    with pytest.raises(CoreBindingError):
        asyncio.run(bridge.send_pcm_stream(writer,[bridge.SpeechPCM(b"\x01\x00"*160,8000,1.0)],asyncio.Event()))
    assert not any(event[0]=="write" for event in writer.events)
