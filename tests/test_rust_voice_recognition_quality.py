"""Actual live recognition arbitration on numerical synthetic samples only."""
import asyncio
import importlib
import struct
import sys
import types
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


def pcm(amplitude,frames=12):
    return struct.pack("<hh",amplitude,-amplitude)*80*frames


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_recognition_quality=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_recognition_quality")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


async def scenario(monkeypatch, inputs, error=None):
    events=[]
    class Broker:
        async def emit(self,event):events.append(event)
    utterances,recognized,stop=asyncio.Queue(),asyncio.Queue(),asyncio.Event()
    monkeypatch.setattr(bridge,"retain_unrecognized_audio",lambda *_:"fixture-evidence")
    texts=iter(text for text,_ in inputs)
    pipeline=types.SimpleNamespace(transcribe=lambda _:next(texts))
    for _,samples in inputs:await utterances.put(samples)
    await utterances.put(None)
    if error is not None:
        with pytest.raises(error):
            await bridge.recognize_remote_audio(utterances,recognized,pipeline,Broker(),"fixture",{},stop)
    else:
        await bridge.recognize_remote_audio(utterances,recognized,pipeline,Broker(),"fixture",{},stop)
    turns=[]
    while not recognized.empty():
        item=recognized.get_nowait()
        if item is not None:turns.append(str(item))
    return turns,[e["text"] for e in events if e.get("speaker")=="remote"],stop.is_set()


def test_actual_native_quality_arbitrates_before_remote_turn(monkeypatch):
    inputs=[("Спасибо.",pcm(100)),("Спасибо.",pcm(900)),("Обычная тихая речь.",pcm(100))]
    calls=[]
    def native(text,samples):
        calls.append((text,samples))
        return (text,samples)!=inputs[0]
    install_selected(monkeypatch,native)
    assert asyncio.run(scenario(monkeypatch,inputs))==(["Спасибо.","Обычная тихая речь."],["Спасибо.","Обычная тихая речь."],True)
    assert calls==inputs


def test_missing_selected_quality_never_emits_or_interrupts(monkeypatch):
    install_selected(monkeypatch,None)
    assert asyncio.run(scenario(monkeypatch,[("Обычная речь.",pcm(900))],ValueError))==([],[],False)


def test_native_exact_legacy_measure_and_phrase_oracle_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_recognition_quality"):pytest.skip("native quality not built")
    from universal_userio.voice.agentcall_call_quality import is_speech_for_us,audio_measure
    for samples in (b"",b"\xff",pcm(79),pcm(80),pcm(299),pcm(300,9),pcm(300,10),
        pcm(799),pcm(800),pcm(60,9)+pcm(900,1),pcm(60,10)+pcm(900,1),pcm(800)+b"\x01"):
        for phrase in ("Спасибо.","Спасибо большое","Спасибо, всё понятно","Продолжение следует",
            "редактор субтитров создал","корректор субтитров подготовила", "субтитры автор сделал",
            "субтитры автор_42 сделала","Субтитры изменил", "спасибо за просмотр_2",
            "подписывайтесь на наш каналчик", "dimatorzok", "Диматорзок", "обычная речь"):
            assert native.voice_recognition_quality(phrase,samples)==is_speech_for_us(phrase,audio_measure(samples)), (phrase,len(samples))
