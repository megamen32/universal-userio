"""Actual question durable readback; temporary ledger and fake provider only."""
import importlib
import json
import sys
import types
import pytest
import test_question_phone_route as fixture
from universal_userio.question_call_core import PROTOCOL,receipt_for,Talk,parse_intent


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_question_readback=fn))
    try: gate=importlib.import_module("universal_userio.question_readback")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_readback_projects_existing_durable_result(tmp_path,monkeypatch):
    seen=[]
    def native(raw):
        facts=json.loads(raw);seen.append(facts)
        state=facts["status"]
        result={"protocol":PROTOCOL,"attempt_id":facts["attempt_id"],"request_id":facts["request_id"],
            "call_id":facts["call_id"],"state":state,"status":"sent","not_after":facts["not_after"]}
        if facts["receipt"]:result["receipt"]=json.loads(facts["receipt"])
        return json.dumps(result)
    install_selected(monkeypatch,native)
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock,[fixture.YES,fixture.YES])
    route=fixture.route(tmp_path,phone,clock);admitted=route.admit(fixture.payload())
    result=route.dial("att-1");assert result==route.readback("att-1")
    assert result["state"]=="confirmed" and result["receipt"]["value"]=="yes"
    assert seen and seen[-1]["intent_valid"] is True and seen[-1]["actor"]==fixture.CONFIG.actor
    assert seen[-1]["choices"]==[["yes","да"],["no","нет"]]
    assert seen[-1]["call_id"]==admitted["call_id"] and seen[-1]["owned"] is True
    assert len(phone.originated)==1


@pytest.mark.parametrize("defect",["missing","actor","call","choice","flags"])
def test_wrong_retained_terminal_receipt_never_confirms_or_redials(tmp_path,defect):
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock)
    route=fixture.route(tmp_path,phone,clock);admitted=route.admit(fixture.payload())
    assert route.store.claim("att-1",route.owner,clock(),fixture.CONFIG.store_generation)
    assert route.store.move("att-1",route.owner,"dialling","in_call")
    intent=parse_intent(fixture.payload(),fixture.CONFIG)
    answer=receipt_for(intent,admitted["call_id"],"confirmed",Talk(phase="done",outcome="confirmed",value="yes",label="да",method="speech"))
    if defect=="missing":answer=None
    elif defect=="actor":answer["actor"]="foreign"
    elif defect=="call":answer["callId"]="foreign"
    elif defect=="choice":answer["value"]="third"
    elif defect=="flags":answer["confirmed"]=False
    assert route.store.finish("att-1","confirmed",answer,owner=route.owner,frm=("in_call",))
    result=route.readback("att-1")
    assert result["state"]=="unknown" and "receipt" not in result and result["reason"]=="terminal_receipt_invalid"
    assert route.dial("att-1")==result and phone.originated==[]


def test_native_missing_readback_does_not_admit(tmp_path,monkeypatch):
    install_selected(monkeypatch,None)
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock)
    route=fixture.route(tmp_path,phone,clock)
    with pytest.raises(ValueError):route.admit(fixture.payload())
    assert route.store.get("att-1") is None and phone.originated==[]


def test_native_readback_oracle_if_built(tmp_path,monkeypatch):
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_question_readback"):pytest.skip("native readback not built")
    from universal_userio.question_readback import readback_facts,legacy_question_readback
    clock=fixture.Clock();phone=fixture.FakeAsterisk(clock,[fixture.YES,fixture.YES])
    route=fixture.route(tmp_path,phone,clock);route.admit(fixture.payload());route.dial("att-1")
    facts=readback_facts(route.store.get("att-1"),owned=True)
    for mutation in (None,"actor","missing","not_after","unowned"):
        row=dict(facts)
        if mutation=="actor":
            receipt=json.loads(row["receipt"]);receipt["actor"]="foreign";row["receipt"]=json.dumps(receipt)
        elif mutation=="missing":row["receipt"]=None
        elif mutation=="not_after":row["intent_valid"]=False
        elif mutation=="unowned":row["owned"]=False;row["status"]="in_call";row["receipt"]=None
        assert json.loads(native.voice_question_readback(json.dumps(row)))==legacy_question_readback(row)
