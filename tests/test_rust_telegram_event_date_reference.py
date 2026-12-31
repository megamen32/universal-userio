"""Actual Python datetime and legacy event metadata source; fictional inputs only."""
import ast
import json
import math
import re
import sys
from collections.abc import Mapping
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
DATE_FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_event_date.json"
MESSAGE_FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_event_message_metadata.json"

def date_reference():
    common = [
        "1970-01-01T00:00:00+00:00","1969-12-31T23:59:59.999999+00:00",
        "1970-01-01T00:00:00.000001+00:00","2000-02-29T12:34:56.123456+05:30",
        "2020-01-02T03:04:05.123+00:00","2020-01-02 03:04:05-03:30",
        "2020-01-02T03:04:05+00:60","2020-01-02T03:04:05+01:60:60",
        "0001-01-01T00:00:00+23:59","9999-12-31T23:59:59.999999-23:59",
        "1900-02-29T00:00:00+00:00","2000-02-30T00:00:00+00:00",
        "2020-01-02T24:00:00+00:00","2020-01-02T23:60:00+00:00",
        "2020-01-02T23:59:60+00:00","2020-01-02T03:04:05+24:00",
        "2020-01-02T03:04:05+23:60","0000-01-01T00:00:00+00:00",
        "2020-13-01T00:00:00+00:00","2020-01-00T00:00:00+00:00",
        "2020-01-02","2020-01-02T03:04:05","2020-01-02T03:04:05+01:02:03.123456",
        "","not-a-date","2020-01-02T03:04:05+XX:00",
    ]
    modern = [
        "2020-01-02T03:04:05Z","20200102T030405+0230",
        "2020-01-02 03:04:05,123+02:30","2020-01-02T03:04:05.1234567+00:00",
        "2020-01-02T03+00","2020-01-02T03:04+00:00","2020-01-02T03.5+00",
        "2020-01-02T03:04.5+00","2020-01-02T03:04:05+00:00:00.5",
        "2020-01-02T03:04:05+01:02:03.1234567","2020-01-02T03:04:05-00:00:00.5",
        "2020-01-02🍎03:04:05Z","2020-01-02T030405.123Z",
        "2020-01-02T03:0405Z","2020-01-02T0304:05Z",
        "2020-01-02T03:04:05+01.5","2020-01-02T03:04:05+01:02.5",
        "2020-01-02T03:04:05+00.5","2020-01-02T03:04:05+000001.5",
        "2020-01-02T03:04:05+01:99:99","2020-01-02T03:04:05+01:0203",
        "2020-01-02T03:04:05z","2020-01-02T03:04:05Z ",
    ]
    cases=[]
    for raw, newer in [(r,False) for r in common]+[(r,True) for r in modern]:
        if newer and sys.version_info < (3,11):
            continue
        try:
            value=datetime.fromisoformat(raw)
        except ValueError:
            expected={"error":"invalid"}
        else:
            expected={"error":"timezone_unavailable"} if value.tzinfo is None else {"timestamp":value.timestamp()}
        cases.append(dict(raw=raw,modern=newer,**expected))
    if sys.version_info >= (3,11):
        # Explicit subset: valid exotic week date must never be guessed.
        assert datetime.fromisoformat("2020-W01-1T00:00:00Z").tzinfo is not None
        cases.append(dict(raw="2020-W01-1T00:00:00Z",modern=True,error="unsupported"))
    return cases

def message_reference():
    adapters=ast.parse((ROOT/"src/universal_userio/adapters.py").read_text())
    envelope=next(n for n in adapters.body if isinstance(n,ast.FunctionDef) and n.name=="inbox_message_from_envelope")
    def capture(source,message_id,sender,body,received_at,**kwargs):
        return SimpleNamespace(source=source,message_id=message_id,sender=sender,body=body,
                               received_at=received_at,**kwargs)
    scope=dict(Mapping=Mapping,Any=object,InboxMessage=capture,math=math,re=re,datetime=datetime)
    exec(compile(ast.Module(body=[envelope],type_ignores=[]),"<legacy decoder>","exec"),scope)
    tree=ast.parse((ROOT/"src/universal_userio/inbound_connector.py").read_text())
    event=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="_event")
    helper=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="_event_timestamp")
    exec(compile(ast.Module(body=[helper],type_ignores=[]),"<legacy date fallback>","exec"),scope)
    scope.update(store=None,store_read_evaluator=lambda _:None)
    branch=next(n for n in event.body if isinstance(n,ast.If) and isinstance(n.test,ast.Compare)
                and isinstance(n.test.left,ast.Name) and n.test.left.id=="kind"
                and isinstance(n.test.comparators[0],ast.Constant) and n.test.comparators[0].value=="new_message")
    # Capture the completed metadata envelope before any store interaction.
    # Incoming voice events now branch before ingestion, so result.update is
    # no longer the boundary of this pure legacy reference.
    end=next(i for i,n in enumerate(branch.body) if isinstance(n,ast.Assign)
             and any(isinstance(t,ast.Name) and t.id=="envelope" for t in n.targets))
    code=compile(ast.Module(body=branch.body[:end+1],type_ignores=[]),"<legacy new-message metadata>","exec")
    prefix=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="_ingest_locked")
    stop=next(i for i,n in enumerate(prefix.body) if isinstance(n,ast.Assign)
              and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="owned")
    prefix.body=prefix.body[:stop]+ast.parse("return message").body
    exec(compile(ast.fix_missing_locations(ast.Module(body=[prefix],type_ignores=[])),
                 "<legacy pre-store validation>","exec"),scope)
    ordinary={"peer_id":-101,"id":2,"date":"2020-01-02T03:04:05.123456+00:00",
              "outgoing":False,"message":"fictional text"}
    variants=[{},{"outgoing":True,"sender_id":"ignored"},{"sender_id":123},
        {"sender_id":0},{"sender_id":None},{"reply_to_msg_id":7},{"reply_to_msg_id":"я"*129},
        {"date":"2020-01-02T03:04:05-03:30"},{"date":"1970-01-01T00:00:00+00:00"},
        {"date":"1969-12-31T23:59:59+00:00"},{"date":"not-date"},
        {"peer_id":"-001"},{"peer_id":"+1"},{"peer_id":False},{"id":0},{"id":"01"},
        {"id":"١"},{"id":-1},{"id":"999999999999999999999999"},
        {"sender_id":"  fictional  "},{"peer_id":" 1 "}]
    cases=[]
    for change in variants:
        event={"cursor":"1","event_type":"new_message","message":{**ordinary,**change}}
        payload={"route_id":"telegram","account_id":"fictional-account","event":event}
        ns=dict(scope,event=event,account=payload["account_id"])
        try:
            exec(code,ns)
        except ValueError:
            expected={"error":"date"}
        else:
            try:
                m=scope["_ingest_locked"](None,{"user_id":"fictional-owner","account_ref":payload["account_id"]},
                    {"route_id":"telegram","account_id":payload["account_id"],"message":ns["envelope"]},100.0,
                    direction=ns["direction"])
            except (ValueError,PermissionError) as err:
                expected={"error":str(err)}
            else:
                expected={key:getattr(m,key) for key in ("source","message_id","sender","peer_id","received_at",
                          "direction","reconciliation","provider_reply_to")}
        cases.append(dict(payload=payload,expected=expected))
    return cases

def test_exact_ordinary_python_iso_timestamp_reference():
    stored=json.loads(DATE_FIXTURE.read_text())
    assert date_reference()==[c for c in stored if not c["modern"] or sys.version_info >= (3,11)]

def test_exact_legacy_event_message_metadata_reference():
    assert message_reference()==json.loads(MESSAGE_FIXTURE.read_text())
