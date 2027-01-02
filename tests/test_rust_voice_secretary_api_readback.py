"""Actual protected Secretary API receipt with synthetic retained rows only."""
import importlib
import json
import sys
import types
import pytest
from universal_userio.voice.agentcall_secretary_api import Config,SecretaryCallService,ApiError

CONFIG=Config(database="fixture-db",api_token="fixture-token",owner_user_id="fixture-owner",
    recipient_e164="+19990000000",consumer_token="fixture-consumer-token",consumer_id="fixture-consumer")
DATA={"requestId":"fixture-request","ownerUserId":CONFIG.owner_user_id,"sourceRef":"fixture-source",
      "recipientE164":CONFIG.recipient_e164,"message":"fixture message","context":""}


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_secretary_call_readback=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_secretary_readback")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def retained(status="sent",provider=None):
    row={"event_id":"fixture-event","incident_id":"fixture-incident",
         "payload_json":json.dumps({"secretary_call":DATA})}
    delivery={"id":"fixture-delivery","channel":"phone.call","status":status,
              "result_json":json.dumps(provider if provider is not None else {"call_id":"fixture-call"})}
    return row,[delivery]


def service(monkeypatch,rows,center=None):
    center=center or types.SimpleNamespace(create_event=lambda *_:pytest.fail("unexpected enqueue"))
    result=SecretaryCallService(CONFIG,center)
    monkeypatch.setattr(result,"_record",lambda _request:rows)
    monkeypatch.setattr(result,"_binding",lambda:pytest.fail("unexpected consumer binding"))
    return result


def test_native_actual_get_and_idempotent_post_use_retained_receipt(monkeypatch):
    seen=[]
    def native(raw):
        facts=json.loads(raw);seen.append(facts)
        result={"requestId":DATA["requestId"],"callId":"fixture-call","recipientE164":CONFIG.recipient_e164,
            "state":"INITIATED","ownerUserId":CONFIG.owner_user_id,"sourceRef":DATA["sourceRef"],
            "receipt":{"eventId":"fixture-event","incidentId":"fixture-incident","deliveryId":"fixture-delivery",
                       "deliveryState":"sent","callId":"fixture-call"}}
        return json.dumps({"ok":True,"result":result})
    install_selected(monkeypatch,native)
    owner=service(monkeypatch,retained())
    assert owner.get(DATA["requestId"])==owner.originate(DATA)
    assert len(seen)==2 and seen[0]==seen[1]
    assert set(seen[0])=={"request_id","owner","recipient","row","deliveries"}
    assert seen[0]["owner"]==CONFIG.owner_user_id and seen[0]["recipient"]==CONFIG.recipient_e164


def test_conflicting_provider_aliases_are_never_initiated(monkeypatch):
    owner=service(monkeypatch,retained(provider={"call_id":"fixture-a","callId":"fixture-b"}))
    result=owner.get(DATA["requestId"])
    assert result["state"]=="UNKNOWN" and result["callId"] is None
    assert result["receipt"]["deliveryState"]=="sent" and result["receipt"]["callId"] is None


def test_missing_selected_readback_never_enqueues(monkeypatch):
    install_selected(monkeypatch,None)
    effects=[]
    monkeypatch.setitem(sys.modules,"notification_center.core",types.SimpleNamespace(
        IdempotencyConflict=type("FixtureConflict",(Exception,),{})))
    owner=service(monkeypatch,(None,[]),types.SimpleNamespace(create_event=lambda *a:effects.append("enqueue")))
    monkeypatch.setattr(owner,"_binding",lambda:effects.append("binding"))
    with pytest.raises(ValueError):owner.originate(DATA)
    assert effects==[]


def test_native_exact_secretary_receipt_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_secretary_call_readback"):pytest.skip("native readback not built")
    from universal_userio.voice.agentcall_secretary_readback import secretary_readback_facts,legacy_secretary_readback
    for status in ("queued","claimed","sending","uncertain","sent","failed","cancelled","superseded","other"):
        for provider in ({},{"call_id":"fixture-call"},{"callId":"fixture-call"},{"call_id":"a","callId":"b"}):
            row,deliveries=retained(status,provider)
            facts=secretary_readback_facts(DATA["requestId"],CONFIG.owner_user_id,CONFIG.recipient_e164,row,deliveries)
            assert json.loads(native.voice_secretary_call_readback(json.dumps(facts)))==legacy_secretary_readback(facts)
