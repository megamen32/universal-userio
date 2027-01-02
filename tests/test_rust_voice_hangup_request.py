"""Actual remote close acknowledgement after exact admitted caller speech."""
import asyncio
import importlib
import sys
import types
import pytest
import test_voice_incoming_host_contract as host_fixture
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_hangup_request=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_hangup_request")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def scenario(monkeypatch, mode):
    delivered=[]
    async def run():
        first_delivered=asyncio.Event()
        async def recognize(_,recognized,*args,**kwargs):
            await recognized.put("Не сбрасывай звонок.")
            try: await asyncio.wait_for(first_delivered.wait(), 2)
            except asyncio.TimeoutError:
                await recognized.put(None)
                return
            await recognized.put("Заверши звонок.")
            await recognized.put(None)
        async def turn(*args,**kwargs):
            delivered.append((args[3],kwargs["fixed_answer"]))
            first_delivered.set()
            return "Ответ."
        monkeypatch.setattr(bridge,"recognize_remote_audio",recognize)
        monkeypatch.setattr(bridge,"stream_voice_turn",turn)
        fixture=host_fixture.IncomingHostContract()
        try:
            events,*_,closed=await asyncio.wait_for(fixture.scenario(mode,host_prepared=True), 5)
            assert closed and events[-1]["event"]=="ended"
        finally:
            for fn,args,kwargs in reversed(fixture._cleanups):fn(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
    return delivered


@pytest.mark.parametrize("mode",["incoming","incoming_guest"])
def test_selected_remote_close_preserves_negative_and_goodbye(monkeypatch,mode):
    seen=[]
    def native(text):
        seen.append(text)
        return text=="Заверши звонок."
    install_selected(monkeypatch,native)
    assert scenario(monkeypatch,mode)==[("Не сбрасывай звонок.",""),("Заверши звонок.","Хорошо, завершаю звонок.")]
    assert seen==["Не сбрасывай звонок.","Заверши звонок."]


def test_missing_selected_hangup_refuses_before_turn(monkeypatch):
    install_selected(monkeypatch,None)
    assert scenario(monkeypatch,"incoming")==[]


def test_native_exact_legacy_hangup_oracle_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_hangup_request"):pytest.skip("native hangup not built")
    from universal_userio.voice.agentcall_hangup_request import legacy_remote_requests_hangup
    phrases=["сбрось", "сбросьте вызов сама", "Спасибо, давай пока!", "Ты не сбросишь звонок сам?",
        "вы не сбросите вызов сами", "не сбрасывай", "пока не сбрось", "не нужно завершать разговор",
        "не надо завершай звонок", "не заверши звонок", "почему сбросил?","зачем ты завершил звонок",
        "зачем ты завершил звонок и сбрось", "не сбрасывай звонок. До свидания!",
        "Ты можешь сам сбросить вызов", "Ты можешь сбросить разговор", "мы должны сами закончить разговор",
        "ты не сбрасываешь звонок", "вы не завершаете разговор", "вы не завершаете разговор сейчас",
        "так что спасибо пока пожалуйста", "расскажи почему мы завершаем звонок", "сбросьABCвызов",
        "ᲀы не сбросите звонок", "а"*512+" сбрось", "😀"*508+"пока", "😀"*509+"пока",
        "почему "+ "а"*46+" сбросил сбрось", "почему "+"а"*47+" сбросил сбрось", ""]
    for phrase in phrases:
        assert native.voice_hangup_request(phrase)==legacy_remote_requests_hangup(phrase), phrase
