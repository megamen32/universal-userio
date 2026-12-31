"""Actual v1 question admission on temporary ledger; fake provider only."""
import importlib
import json
import sys
import types
from dataclasses import asdict
import pytest
import test_question_phone_route as fixture
from universal_userio.question_call_core import Config,Refused,parse_intent,digest


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_question_admission=fn))
    try: gate=importlib.import_module("universal_userio.question_admission")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_actual_admit_retains_exact_config_and_unicode_intent(tmp_path,monkeypatch):
    seen=[]
    def native(raw,configuration):
        body,config=json.loads(raw),json.loads(configuration);seen.append((body,config))
        intent=parse_intent(body,Config(**config))
        return json.dumps({"ok":True,"intent":asdict(intent)},ensure_ascii=False)
    install_selected(monkeypatch,native)
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock)
    route=fixture.route(tmp_path,phone,clock)
    body=fixture.payload(question="  Вопрос\u200d  с\u001c паузой  ",choices=[{"value":" A ","label":"  Ａ  "},{"value":"Б","label":"Ёж"}])
    expected=parse_intent(body,fixture.CONFIG);view=route.admit(body)
    assert view["state"]=="admitted" and phone.originated==[]
    assert seen==[(body,asdict(fixture.CONFIG))]
    row=route.store.get("att-1")
    assert row["digest"]==digest(expected) and json.loads(row["intent"])==json.loads(json.dumps(asdict(expected)))


def test_missing_selected_admission_never_writes(tmp_path,monkeypatch):
    install_selected(monkeypatch,None)
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock);route=fixture.route(tmp_path,phone,clock)
    with pytest.raises(ValueError):route.admit(fixture.payload())
    assert route.store.get("att-1") is None and phone.originated==[]


def test_native_binding_refusal_never_writes(tmp_path,monkeypatch):
    install_selected(monkeypatch,lambda *_:json.dumps({"ok":False,"kind":"permission","reason":"Notice Place expected binding mismatch"}))
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock);route=fixture.route(tmp_path,phone,clock)
    with pytest.raises(PermissionError):route.admit(fixture.payload())
    assert route.store.get("att-1") is None and phone.originated==[]


def test_native_admission_matches_legacy_unicode_and_refusal_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_question_admission"):pytest.skip("native admission not built")
    config=asdict(fixture.CONFIG)
    bodies=[fixture.payload(),fixture.payload(question=" x\u200d\u001c y ",choices=[{"value":" A ","label":"  Ａ "},{"value":"б","label":"Ёж"}]),
       fixture.payload(question="я"*601,choices=[{"value":"one","label":"ё"*121},"two"]),
       fixture.payload(choices=[{"value":"x","label":"ＦＯＯ"},{"value":"y","label":"foo"}]),
       fixture.payload(choices=[{"value":"x","label":False},"y"]),fixture.payload(choices=[{"value":"x","label":5},"y"]),
       fixture.payload(not_after=True),fixture.payload(not_after=0),fixture.payload(request_id="bad id"),
       fixture.payload(attempt_id="а"),fixture.payload(question="  "),fixture.payload(choices=[])]
    wrong=fixture.payload();wrong["expected_binding"]["actor_id"]="foreign";bodies.append(wrong)
    for body in bodies:
        result=json.loads(native.voice_question_admission(json.dumps(body,ensure_ascii=False),json.dumps(config)))
        try:expected=parse_intent(body,fixture.CONFIG)
        except PermissionError as error:
            assert result=={"ok":False,"kind":"permission","reason":str(error)}
        except Refused as error:
            assert result=={"ok":False,"kind":"refused","reason":str(error)}
        else:
            assert result=={"ok":True,"intent":json.loads(json.dumps(asdict(expected)))}
