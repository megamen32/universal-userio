"""Selected registered event date path; only fictional account/row effects."""
import json
from datetime import datetime
from types import SimpleNamespace
import pytest

from universal_userio import inbound_connector

OWNER, ACCOUNT = "fixture-owner", "telegram:fixture"
DATE = "2026-12-25T16:14:36Z"
EXPECTED = datetime.fromisoformat("2026-12-25T16:14:36+00:00").timestamp()


def invoke(monkeypatch, date=DATE, *, selected=True, reply=None, account=ACCOUNT,
           route_allowed=True, enabled=True):
    native_calls, ingested = [], []

    def evaluator(raw):
        request = json.loads(raw)
        native_calls.append((request["operation"], request["input"]))
        assert request["operation"] == "telegram_event.parse_timestamp"
        data = request["input"]["date"]
        selected_date = data[:-1] + "+00:00" if data.endswith("Z") else data
        result = {"timestamp": datetime.fromisoformat(selected_date).timestamp()} if reply is None else reply
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,"result":result}).encode()

    def ingest(service, entry, payload, now, *, direction):
        ingested.append((entry,payload,now,direction))
        return {"conversation_id":"fixture", "message_id":"fixture-message"}

    monkeypatch.setattr(inbound_connector, "_ingest_locked", ingest)
    store = SimpleNamespace(_connection=None, _core_read_evaluator=evaluator if selected else None,
                            route_allowed=lambda **kw: route_allowed,
                            accounts=lambda **kw:[{"id":ACCOUNT,"provider":"telegram","enabled":enabled,
                                                   "capabilities":["read"]}])
    service = SimpleNamespace(_store=store)
    entry={"user_id":OWNER,"account_ref":ACCOUNT}
    payload={"route_id":"telegram","account_id":account,
        "event":{"cursor":"17","event_type":"new_message","message":{"id":42,"peer_id":-604,
            "sender_id":330,"date":date,"outgoing":False,"message":"fictional text","reply_to_msg_id":7}}}
    try:
        value=inbound_connector._event(service,entry,payload,123.0)
        error=None
    except (ValueError,TypeError,PermissionError) as exc:
        value,error=None,str(exc)
    return value,error,native_calls,ingested


def test_selected_ordinary_explicit_provider_date_uses_real_native_binding_and_preserves_reply(monkeypatch):
    for date, expected in [(DATE,EXPECTED),("2026-12-25T18:14:36+02:00",EXPECTED),
                           ("2026-12-25T16:14:36.123456Z",EXPECTED+0.123456)]:
        value,error,calls,ingested=invoke(monkeypatch,date)
        assert error is None and value["conversation_id"]=="fixture"
        assert calls==[("telegram_event.parse_timestamp",{"date":date})]
        assert len(ingested)==1
        entry,payload,now,direction=ingested[0]
        assert entry=={"user_id":OWNER,"account_ref":ACCOUNT}
        assert payload["account_id"]==ACCOUNT and now==123.0 and direction=="incoming"
        msg=payload["message"]
        assert msg["received_at"]==expected and msg["provider_reply_to"]==7
        assert msg["message_id"]=="telegram:fixture|-604:42" and msg["sender"]=="330"
        assert msg["body"]=="fictional text"
        assert "fictional text" not in json.dumps(calls)


def test_python_rollback_supports_actual_rfc3339_z_on_supported_python310(monkeypatch):
    value,error,calls,ingested=invoke(monkeypatch,selected=False)
    assert error is None and value and not calls
    assert ingested[0][1]["message"]["received_at"]==EXPECTED
    assert ingested[0][1]["message"]["provider_reply_to"]==7


def test_malformed_native_timestamp_never_uses_python_fallback_or_ingestion(monkeypatch):
    for reply in ({"timestamp":True},{"timestamp":"7"},{"timestamp":1,"extra":True},
                  {"timestamp":None},{"timestamp":float("inf")},{}):
        value,error,calls,ingested=invoke(monkeypatch,reply=reply)
        assert value is None and error=="invalid event date" and not ingested
        assert calls==[("telegram_event.parse_timestamp",{"date":DATE})]


def test_scope_refuses_before_native_event_or_store(monkeypatch):
    for scope in ({"account":"foreign"},{"route_allowed":False},{"enabled":False}):
        value,error,calls,ingested=invoke(monkeypatch,**scope)
        assert value is None and error=="inbound_scope_denied" and calls==ingested==[]


def test_nonordinary_legacy_date_remains_legacy_not_native_fallback(monkeypatch):
    raw="2026-12-25T16:14:36"
    value,error,calls,ingested=invoke(monkeypatch,date=raw)
    assert value and error is None and not calls
    assert ingested[0][1]["message"]["received_at"]==datetime.fromisoformat(raw).timestamp()
