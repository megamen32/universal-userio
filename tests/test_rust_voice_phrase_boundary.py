"""Actual streaming SpeechPhrases boundary; synthetic text only."""
import importlib
import sys
import types
import pytest
import test_voice_engine_fast_agent as fixtures


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_phrase_cut=fn))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_phrase_boundary")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_boundary_controls_actual_first_spoken_fragment(monkeypatch):
    seen=[]
    def defer(text,first,final,protected):
        seen.append((text,first,final,protected));return 0
    install_selected(monkeypatch,defer)
    phrase=fixtures.bridge.SpeechPhrases()
    text="Проверены первые данные пользователя "
    assert phrase.push(text)==[]
    assert phrase.push("",final=True)==[fixtures.bridge.text_for_speech(text)]
    assert seen==[(text,True,False,[]),(text,True,True,[])]


def test_native_cut_receives_complete_markup_spans_only(monkeypatch):
    seen=[]
    def choose(text,first,final,protected):
        seen.append((text,first,final,protected));return len(text)
    install_selected(monkeypatch,choose)
    phrase=fixtures.bridge.SpeechPhrases()
    assert phrase.push("Проверены **первые")==[]
    assert not seen
    text="Проверены **первые данные** пользователя "
    assert phrase.push(" данные** пользователя ")==[fixtures.bridge.text_for_speech(text)]
    assert seen==[(text,True,False,[(10,27)])]


def test_native_unicode_cut_oracle_if_built():
    from universal_userio.voice.agentcall_phrase_boundary import _legacy_cut
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_phrase_cut"):pytest.skip("native boundary not built")
    cases=[
        "Проверены первые данные пользователя ",
        "Проверены **первые данные** пользователя ",
        "Проверены\x1cпервые\x1dданные\xa0пользователя ",
        "Слово. Другое ещё предложение.",
        "Заявка "*19+", проверено "+("ещё "*20),
        "x"*140,
        "длинное "*24+"конец",
        "🙂 проверка текста из нескольких слов ",
        "ок. "+("слово "*70),
    ]
    for text in cases:
        state=fixtures.bridge.SpeechPhrases()
        state.pending=text
        for first in (False,True):
            for final in (False,True):
                spans=state._protected_spans() if first and not final else []
                assert native.voice_phrase_cut(text,first,final,spans)==_legacy_cut(text,first,final,spans)
