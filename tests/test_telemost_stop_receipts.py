"""Synthetic stop/readback receipts; no actual meeting or provider."""
import copy
import json

import pytest

from universal_userio.telemost import meetings as meeting_module

IDENTITY="00000000-0000-0000-0000-0000000000a2"
OWNER="fixture-owner"
BASE={"id":IDENTITY,"owner":OWNER,"request_id":"fictional-request-0002",
      "url":"https://fixture.invalid/meeting","max_seconds":60,"status":"recording","tracks":[]}

def observed(**fields):
    value=copy.deepcopy(BASE)
    value.update(fields)
    return value

def setup(tmp_path,monkeypatch,replies):
    meetings=meeting_module.Meetings(None,tmp_path)
    meetings._save(observed())
    monkeypatch.setattr(meeting_module,"configured_read_evaluator",lambda:None)
    calls=[]
    def remote(payload):
        calls.append(payload.copy())
        assert payload["id"]==IDENTITY and payload["owner"]==OWNER
        assert set(payload)=={"op","id","owner"}
        result=next(replies)
        if isinstance(result,Exception):raise result
        return copy.deepcopy(result)
    monkeypatch.setattr(meetings,"_remote",remote)
    return meetings,calls

def operations(calls):
    return [row["op"] for row in calls]

@pytest.mark.parametrize("current",[
    observed(stop_requested=True),observed(status="recorded",stop_requested=False),
    observed(status="failed"),
])
def test_authoritative_same_meeting_get_recovers_failed_ack(tmp_path,monkeypatch,current):
    meetings,calls=setup(tmp_path,monkeypatch,iter([RuntimeError("lost"),current]))
    assert meetings.stop(IDENTITY,OWNER)==current
    assert operations(calls)==["stop","get"]

def test_explicit_active_false_is_the_only_repeat_after_lost_reply(tmp_path,monkeypatch):
    first=observed(stop_requested=False)
    confirmed=observed(stop_requested=True)
    meetings,calls=setup(tmp_path,monkeypatch,iter([RuntimeError("lost"),first,confirmed,confirmed]))
    assert meetings.stop(IDENTITY,OWNER)==confirmed
    assert operations(calls)==["stop","get","stop","get"]

def test_legacy_matching_ack_and_no_marker_returns_actual_status(tmp_path,monkeypatch):
    legacy=observed()
    meetings,calls=setup(tmp_path,monkeypatch,iter([legacy,legacy]))
    assert meetings.stop(IDENTITY,OWNER)==legacy
    assert "stop_requested" not in legacy
    assert operations(calls)==["stop","get"]

@pytest.mark.parametrize("field,value",[
    ("id","00000000-0000-0000-0000-0000000000ff"),("owner","outside-owner"),
    ("request_id","fictional-request-other"),("url","https://fixture.invalid/other"),("max_seconds",90),
])
def test_get_binding_mismatch_never_retries_or_claims_success(tmp_path,monkeypatch,field,value):
    current=observed(stop_requested=True)
    current[field]=value
    meetings,calls=setup(tmp_path,monkeypatch,iter([observed(),current]))
    with pytest.raises(ValueError):meetings.stop(IDENTITY,OWNER)
    assert operations(calls)==["stop","get"]

@pytest.mark.parametrize("ack",[
    observed(owner="outside-owner"),observed(request_id="outside-request"),
    observed(status="unknown invented"),observed(stop_requested="false"),{},
])
@pytest.mark.parametrize("current",[observed(),observed(stop_requested=False)])
def test_bad_ack_cannot_authorize_legacy_fallback_or_repeat(tmp_path,monkeypatch,ack,current):
    meetings,calls=setup(tmp_path,monkeypatch,iter([ack,current]))
    with pytest.raises((ValueError,RuntimeError)):meetings.stop(IDENTITY,OWNER)
    assert operations(calls)==["stop","get"]

def test_bad_ack_can_still_recover_from_matching_durable_true(tmp_path,monkeypatch):
    current=observed(stop_requested=True)
    meetings,calls=setup(tmp_path,monkeypatch,iter([observed(owner="outside-owner"),current]))
    assert meetings.stop(IDENTITY,OWNER)==current
    assert operations(calls)==["stop","get"]

@pytest.mark.parametrize("current",[
    observed(stop_requested=None),observed(stop_requested="false"),observed(stop_requested=0),
    observed(status="outside-status",stop_requested=True),observed(status=["bad"],stop_requested=True),
    observed(status="unknown",stop_requested=False),
])
def test_malformed_or_unknown_get_does_not_repeat(tmp_path,monkeypatch,current):
    meetings,calls=setup(tmp_path,monkeypatch,iter([RuntimeError("lost"),current]))
    with pytest.raises((ValueError,RuntimeError)):meetings.stop(IDENTITY,OWNER)
    assert operations(calls)==["stop","get"]

def test_selected_native_only_receives_receipt_facts(tmp_path,monkeypatch):
    current=observed(stop_requested=False)
    confirmed=observed(stop_requested=True)
    meetings,calls=setup(tmp_path,monkeypatch,iter([RuntimeError("lost"),current,confirmed,confirmed]))
    marker=object()
    replies=iter(["retry","verified"])
    facts=[]
    monkeypatch.setattr(meeting_module,"configured_read_evaluator",lambda:marker)
    def evaluate(selected,operation,payload):
        assert selected is marker and operation=="telemost.plan_stop_receipt"
        assert set(payload)=={"acknowledged","marker","status"}
        facts.append(payload)
        return {"decision":next(replies)}
    monkeypatch.setattr(meeting_module,"evaluate_result",evaluate)
    assert meetings.stop(IDENTITY,OWNER)==confirmed
    assert facts==[{"acknowledged":False,"marker":"not_requested","status":"recording"},
                   {"acknowledged":True,"marker":"requested","status":"recording"}]
    assert operations(calls)==["stop","get","stop","get"]

@pytest.mark.parametrize("decision",["retry","verified","legacy_ack",None])
def test_invalid_selected_decision_cannot_turn_unverified_get_into_effect_or_success(tmp_path,monkeypatch,decision):
    current=observed(status="unknown",stop_requested=False)
    meetings,calls=setup(tmp_path,monkeypatch,iter([RuntimeError("lost"),current]))
    monkeypatch.setattr(meeting_module,"configured_read_evaluator",lambda:object())
    monkeypatch.setattr(meeting_module,"evaluate_result",lambda *a:{"decision":decision})
    with pytest.raises((ValueError,RuntimeError)):meetings.stop(IDENTITY,OWNER)
    assert operations(calls)==["stop","get"]

def test_local_wrong_identity_never_sends_stop(tmp_path,monkeypatch):
    meetings=meeting_module.Meetings(None,tmp_path)
    folder=tmp_path/IDENTITY
    folder.mkdir()
    (folder/"meeting.json").write_text(json.dumps(observed(id="00000000-0000-0000-0000-0000000000ff")))
    monkeypatch.setattr(meetings,"_remote",lambda *a:pytest.fail("wrong local binding issued stop"))
    with pytest.raises(ValueError):meetings.stop(IDENTITY,OWNER)
