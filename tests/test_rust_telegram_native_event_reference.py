"""Execute legacy event control/shape with inert effects and deferred date conversion."""
import ast
import json
import re
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_native_event.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/inbound_connector.py").read_text())
    dispatch = next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name == "ingest")
    event = next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name == "_event")
    # Keep real control flow but substitute exact date conversion with a
    # type-only observation. Raw ISO conversion is outside structural decode.
    event.body = [n for n in event.body if not isinstance(n,ast.ImportFrom)]
    class RawDate:
        @staticmethod
        def fromisoformat(value):
            if not isinstance(value,str):
                raise TypeError("date type")
            return SimpleNamespace(timestamp=lambda:100.0)
    helper = next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name == "_event_timestamp")
    scope = dict(re=re,datetime=RawDate,store_read_evaluator=lambda _:None)
    exec(compile(ast.Module(body=[dispatch,event,helper],type_ignores=[]),"<legacy event shape>","exec"),scope)

    standard = {"route_id":"telegram","account_id":"fictional-account",
                "event":{"cursor":"001","event_type":"gap_detected"}}
    read = {"cursor":"1","event_type":"message_read","inbox":False,"peer_id":"fictional","max_id":7}
    msg = {"peer_id":"fictional-peer","id":9,"message":"fictional text","date":"2000-01-01",
           "outgoing":False}
    new = {"cursor":"12","event_type":"new_message","message":msg}
    variants = [standard,None,[],{},{"route_id":"telegram","account_id":"fictional-account","message":{}},
                {**standard,"extra":1},{**standard,"route_id":"other"},
                {**standard,"account_id":""},{**standard,"account_id":1},{**standard,"event":None}]
    events = [{"cursor":c,"event_type":"gap_detected"} for c in
              ("","1","0","0"*20,"0"*21,"١","-1","+1",1,None,"1\n")]
    events += [{"cursor":"1","event_type":kind} for kind in ("other",None,False,7)]
    events += [{"cursor":"1"}]
    events += [read,{**read,"inbox":True},{**read,"inbox":0},{**read,"inbox":None},
               {k:v for k,v in read.items() if k!="inbox"},
               {k:v for k,v in read.items() if k!="peer_id"},
               {k:v for k,v in read.items() if k!="max_id"},
               {**read,"max_id":"fictional","peer_id":None}]
    events += [new,{**new,"origin":"ignored"},{**new,"message":None},
               {**new,"message":{**msg,"outgoing":0}},
               {**new,"message":{**msg,"outgoing":None}},
               {**new,"message":{**msg,"sender_id":None,"reply_to_msg_id":0}},
               {**new,"message":{**msg,"date":"raw-date-remaining-verification"}},
               {**new,"message":{**msg,"date":1}}]
    events += [{**new,"message":{k:v for k,v in msg.items() if k!=key}}
               for key in ("peer_id","id","message","date","outgoing")]
    events += [{**new,"message":{**msg,"outgoing":True},"origin":origin}
               for origin in ("connector","unattributed","invalid",None)]
    events += [{**new,"message":{**msg,"outgoing":True}}]
    variants += [{**standard,"event":e} for e in events]

    class NotEvent(Exception):
        pass
    class InertDB:
        def execute(self,*_):
            return []
        def __enter__(self):
            return self
        def __exit__(self,*_):
            return False

    cases = []
    for payload in variants:
        claim = payload.get("account_id") if isinstance(payload,dict) else None
        account = claim if isinstance(claim,str) and claim else "fictional-registered"
        observations = []
        def receive(*_,**kwargs):
            if "direction" not in kwargs:
                raise NotEvent()
            observations.append("new_message")
            return {}
        def outbox_read(**_):
            observations.append("outbox_read")
        scope["_ingest_locked"] = receive
        store = SimpleNamespace(_lock=nullcontext(),_connection=InertDB(),
            route_allowed=lambda **_:True,accounts=lambda **_:[{"id":account,"provider":"telegram",
                "enabled":True,"capabilities":["read"]}],telegram_mirror_state=outbox_read)
        try:
            scope["ingest"](SimpleNamespace(_store=store),{"user_id":"fictional-owner","account_ref":account},payload,100.0)
        except NotEvent:
            error = "not_event"
        except PermissionError:
            error = "scope"
        except (KeyError,TypeError):
            error = "" if observations==["new_message"] else "malformed"
        except ValueError as exc:
            error = ("unsupported" if str(exc)=="unsupported event" else
                     "" if observations==["new_message"] else "malformed")
        else:
            error = ""
        if error:
            expected = {"error":error}
        else:
            raw = payload["event"]
            if observations==["outbox_read"]:
                shape = dict(kind="outbox_read",peer_id=raw["peer_id"],max_id=raw["max_id"])
            elif observations==["new_message"]:
                m = raw["message"]
                shape = dict(kind="new_message",outgoing=m["outgoing"],peer_id=m["peer_id"],
                             id=m["id"],body=m["message"],raw_date=m["date"],sender_id=m.get("sender_id"),
                             reply_to_msg_id=m.get("reply_to_msg_id"),
                             origin_present=m["outgoing"] and "origin" in raw,
                             outgoing_origin_claim=raw.get("origin") if m["outgoing"] else None)
            else:
                assert raw["event_type"]=="gap_detected"
                shape = dict(kind="gap")
            expected = dict(account=account,route=payload["route_id"],cursor=raw["cursor"],event=shape)
        cases.append(dict(payload=payload,expected=expected))
    return cases


def test_exact_legacy_event_structure_reference():
    assert reference() == json.loads(FIXTURE.read_text())
