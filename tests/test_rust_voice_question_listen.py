"""Actual question gateway input endpoint using numeric synthetic samples only."""
import asyncio
import importlib
import struct
import sys
import types
from dataclasses import replace
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine
from universal_userio.voice import agentcall_question_call as gateway


def frame(level):return struct.pack("<hh",level,-level)*80


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_question_utterance=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_question_listen")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def make_calls(transcribe, **settings):
    deps=gateway.Deps(originate=lambda _:pytest.fail("unexpected originate"),
        synthesize=lambda _:pytest.fail("unexpected synthesis"),transcribe=transcribe,line_ready=lambda:True)
    return gateway.QuestionCalls(replace(gateway.Settings(),**settings),deps,audio_port_of=lambda:9000)


@pytest.mark.parametrize("endpoint", [True,False])
def test_actual_native_question_endpoint_and_partial_timeout(monkeypatch,endpoint):
    calls=[];transcribed=[];created=[]
    settings=gateway.Settings(end_silence=.04,listen_seconds=.02)
    class Tracking:
        def __init__(self):self.said=gateway.Utterance()
        def push(self,pcm):
            calls.append(("push",pcm));self.said,ended=gateway.endpoint(self.said,pcm,settings)
            if ended:
                result=self.said.pcm;self.said=gateway.Utterance();return result
            return None
        def pending_pcm(self):
            calls.append(("pending",));return self.said.pcm
    def native(*args):created.append(args);return Tracking()
    install_selected(monkeypatch,native)
    def transcribe(pcm):transcribed.append(pcm);return "  Ответ. "
    silence,voice=frame(0),frame(1000)
    chunks=[silence,voice]+([silence,silence] if endpoint else [])
    async def run():
        inbox,hung=asyncio.Queue(),asyncio.Event()
        for pcm in chunks:await inbox.put(("audio",pcm))
        owner=make_calls(transcribe,end_silence=.04,listen_seconds=.02)
        assert await owner.listen(inbox,hung)=={"event":"input","method":"speech","value":"Ответ."}
    asyncio.run(run())
    assert created==[(200.,.04,12.)]
    assert calls==[("push",pcm) for pcm in chunks]+([] if endpoint else [("pending",)])
    assert transcribed==[voice+silence*2 if endpoint else voice]


def test_empty_dtmf_keeps_next_valid_digit_without_recognition():
    async def run():
        inbox,hung=asyncio.Queue(),asyncio.Event()
        await inbox.put(("dtmf",""));await inbox.put(("dtmf","2"))
        owner=make_calls(lambda _:pytest.fail("numeric key must not launch recognizer"),listen_seconds=.02)
        assert await owner.listen(inbox,hung)=={"event":"input","method":"dtmf","value":"2"}
    asyncio.run(run())


def test_missing_selected_listen_refuses_before_recognition(monkeypatch):
    install_selected(monkeypatch,None)
    async def run():
        inbox,hung=asyncio.Queue(),asyncio.Event()
        await inbox.put(("audio",frame(1000)))
        owner=make_calls(lambda _:pytest.fail("missing native must not recognize"))
        with pytest.raises(ValueError):await owner.listen(inbox,hung)
        assert inbox.qsize()==1
    asyncio.run(run())


def test_native_exact_question_endpoint_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_question_utterance"):pytest.skip("native question endpoint not built")
    for settings in (gateway.Settings(end_silence=.04),gateway.Settings(max_utterance=.06)):
        actual=native.voice_question_utterance(settings.voiced_rms,settings.end_silence,settings.max_utterance)
        ref=gateway.Utterance()
        for pcm in [frame(0),frame(199),frame(200),frame(1000),frame(0),frame(0),frame(1000)+b"\x01"]:
            ref,ended=gateway.endpoint(ref,pcm,settings)
            result=actual.push(pcm)
            assert result==(ref.pcm if ended else None)
            if ended:ref=gateway.Utterance()
            assert actual.pending_pcm()==ref.pcm
