"""Actual question say writer; numeric PCM and fake synthesis only."""
import asyncio
import sys
import types
import pytest
from dataclasses import replace
from test_voice_engine_fast_agent import isolate_voice_engine
from universal_userio.voice import agentcall_question_call as gateway
from universal_userio.voice import agentcall_playback_transport as transport


class Packetizer:
    def __init__(self,rate,seen):
        self.seen=seen;self.pending=b"";seen.append(("new",rate))
    def push(self,pcm):self.pending+=pcm;self.seen.append(("push",pcm))
    def next_packet(self):
        if len(self.pending)<320:return None
        payload,self.pending=self.pending[:320],self.pending[320:]
        self.seen.append(("full",payload));return gateway.frame(gateway.AUDIO,payload)
    def finish_packet(self):pytest.fail("question endpoint never pads its final packet")
    def finish_unpadded_packet(self):
        self.seen.append(("partial",self.pending))
        return gateway.frame(gateway.AUDIO,self.pending) if self.pending else None


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_playback_packetizer=fn))
    monkeypatch.setattr(transport,"configured_read_evaluator",lambda:evaluate)


async def scenario(monkeypatch, *, stop=False, missing=False, missing_mode=False):
    seen=[];events=[];synth=[]
    pcm=b"\x01\x00"*160+b"\x02\x00"
    def factory(rate):
        packetizer=Packetizer(rate,seen)
        if missing_mode:
            return types.SimpleNamespace(push=packetizer.push,next_packet=packetizer.next_packet,
                                         finish_packet=packetizer.finish_packet)
        return packetizer
    install_selected(monkeypatch,None if missing else factory)
    hung=asyncio.Event()
    class Writer:
        def write(self,packet):events.append(("write",packet))
        async def drain(self):
            events.append(("drain",))
            if stop:hung.set()
    async def synthesize(text):synth.append(text);return pcm
    settings=replace(gateway.Settings(),frame_seconds=0.)
    deps=gateway.Deps(originate=lambda _:pytest.fail("unexpected originate"),synthesize=synthesize,
        transcribe=lambda _:pytest.fail("unexpected transcription"),line_ready=lambda:True)
    owner=gateway.QuestionCalls(settings,deps,audio_port_of=lambda:9000)
    result=await owner.say("Синтетический текст",Writer(),hung)
    return result,events,seen,synth,pcm


def test_actual_question_selected_short_final_packet_is_not_padded(monkeypatch):
    result,events,seen,synth,pcm=asyncio.run(scenario(monkeypatch))
    assert result=={"event":"said"} and synth==["Синтетический текст"]
    assert events==[("write",gateway.frame(gateway.AUDIO,pcm[:320])),("drain",),
                    ("write",gateway.frame(gateway.AUDIO,pcm[320:])),("drain",)]
    assert seen==[("new",8000),("push",pcm),("full",pcm[:320]),("partial",pcm[320:])]


def test_question_stop_does_not_emit_or_consume_partial(monkeypatch):
    result,events,seen,synth,pcm=asyncio.run(scenario(monkeypatch,stop=True))
    assert result=={"event":"hangup"}
    assert events==[("write",gateway.frame(gateway.AUDIO,pcm[:320])),("drain",)]
    assert seen==[("new",8000),("push",pcm),("full",pcm[:320])]


def test_missing_selected_question_packetizer_refuses_before_synthesis(monkeypatch):
    result,events,seen,synth,pcm=asyncio.run(scenario(monkeypatch,missing=True))
    assert result=={"event":"error","reason":"speech_output_failed"} and events==seen==synth==[]


def test_old_native_without_unpadded_mode_refuses_before_synthesis(monkeypatch):
    result,events,seen,synth,pcm=asyncio.run(scenario(monkeypatch,missing_mode=True))
    assert result=={"event":"error","reason":"speech_output_failed"} and events==synth==[]


def test_native_question_final_and_ordinary_padding_if_built():
    native=pytest.importorskip("_userio_core")
    packetizer=getattr(native,"voice_playback_packetizer",None)
    if packetizer is None:pytest.skip("native playback not built")
    pcm=b"\x01\x00"*161
    question=packetizer(8000)
    if not hasattr(question,"finish_unpadded_packet"):pytest.skip("native question mode not built")
    question.push(pcm)
    assert question.next_packet()==gateway.frame(gateway.AUDIO,pcm[:320])
    assert question.finish_unpadded_packet()==gateway.frame(gateway.AUDIO,pcm[320:])
    ordinary=packetizer(8000);ordinary.push(pcm);assert ordinary.next_packet()==gateway.frame(gateway.AUDIO,pcm[:320])
    assert ordinary.finish_packet()==gateway.frame(gateway.AUDIO,pcm[320:].ljust(320,b"\x00"))
