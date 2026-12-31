"""Actual question route durable terminal receipt and owner move; temp ledger only."""
import importlib
import json
import sqlite3
import sys
import types
import pytest
import test_question_phone_route as fixture
from universal_userio.question_call_core import PROTOCOL,Talk


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_question_receipt=fn))
    try: gate=importlib.import_module("universal_userio.question_terminal_receipt")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_terminal_receipt_is_actual_durable_confirmed_result(tmp_path,monkeypatch):
    seen=[]
    def native(request,attempt,call_id,actor,state,choices,talk):
        seen.append((request,attempt,call_id,actor,state,choices,talk))
        return json.dumps({"protocol":PROTOCOL,"event":"question_answer","callId":call_id,"call_id":call_id,
            "request_id":request,"attempt_id":attempt,"actor":actor,"state":state,
            "value":"no","input_method":"dtmf","method":"dtmf","readback":True,"confirmed":True,"confirmation":True})
    install_selected(monkeypatch,native)
    clock=fixture.Clock()
    phone=fixture.FakeAsterisk(clock,[{"kind":"input","method":"dtmf","value":"2"},fixture.YES])
    route=fixture.route(tmp_path,phone,clock)
    admitted=route.admit(fixture.payload())
    final=route.dial("att-1")
    assert final==route.readback("att-1")==route.dial("att-1")
    assert final["receipt"]["value"]=="no" and final["state"]=="confirmed"
    assert seen==[("req-1","att-1",admitted["call_id"],fixture.CONFIG.actor,"confirmed",
                  [("yes","да"),("no","нет")],("done","confirmed","no","нет","dtmf"))]
    assert len(phone.originated)==phone.hangups==1


def test_missing_selected_receipt_never_claims_or_dials(tmp_path,monkeypatch):
    install_selected(monkeypatch,None)
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock,[fixture.YES,fixture.YES])
    route=fixture.route(tmp_path,phone,clock);route.admit(fixture.payload())
    with pytest.raises(ValueError):route.dial("att-1")
    assert route.readback("att-1")["state"]=="admitted"
    assert phone.originated==[] and phone.hangups==0


def test_actual_lost_durable_in_call_move_never_dialogues(tmp_path):
    clock=fixture.Clock()
    class LostOwner(fixture.FakeAsterisk):
        def originate(self,spec):
            result=super().originate(spec)
            with sqlite3.connect(tmp_path/"question-calls.sqlite") as db:
                db.execute("UPDATE question_calls SET owner=? WHERE attempt_id=?",("replaced-owner",spec["attempt_id"]))
            return result
    phone=LostOwner(clock,[fixture.YES,fixture.YES])
    route=fixture.route(tmp_path,phone,clock);route.admit(fixture.payload())
    assert route.dial("att-1")["state"]=="unknown"
    assert phone.said==[] and len(phone.originated)==phone.hangups==1
    assert route.dial("att-1")["state"]=="unknown" and len(phone.originated)==1


def test_native_exact_terminal_receipt_oracle_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_question_receipt"):pytest.skip("native receipt not built")
    from universal_userio.question_call_core import parse_intent,receipt_for
    intent=parse_intent(fixture.payload(),fixture.CONFIG);call_id="fixture-id"
    confirmed=Talk(phase="done",outcome="confirmed",value="no",label="нет",method="speech")
    for state,talk in [("confirmed",confirmed),("unknown",None),("refused",None),("no_answer",None),("not_dialled",None)]:
        row=None if talk is None else (talk.phase,talk.outcome,talk.value,talk.label,talk.method)
        assert json.loads(native.voice_question_receipt(intent.request_id,intent.attempt_id,call_id,intent.actor,state,
             list(intent.choices),row))==receipt_for(intent,call_id,state,talk)
    with pytest.raises(ValueError):native.voice_question_receipt(intent.request_id,intent.attempt_id,call_id,intent.actor,
        "confirmed",list(intent.choices),("confirm",None,"no","нет","speech"))
