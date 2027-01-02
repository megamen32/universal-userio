"""Execute exact original connector dispatch and pre-store structural checks."""
import ast
import json
import math
import re
from collections.abc import Mapping
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_direct_frame.json"


def reference():
    adapters = ast.parse((ROOT / "src/universal_userio/adapters.py").read_text())
    envelope = next(n for n in adapters.body if isinstance(n,ast.FunctionDef)
                    and n.name == "inbox_message_from_envelope")
    def message(source,message_id,sender,body,received_at,**kwargs):
        return SimpleNamespace(source=source,message_id=message_id,sender=sender,
                               body=body,received_at=received_at,**kwargs)
    scope = dict(Mapping=Mapping,Any=object,InboxMessage=message,math=math,re=re)
    exec(compile(ast.Module(body=[envelope],type_ignores=[]),"<legacy decoder>","exec"),scope)
    tree = ast.parse((ROOT / "src/universal_userio/inbound_connector.py").read_text())
    dispatch = next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name == "ingest")
    direct = next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name == "_ingest_locked")
    stop = next(i for i,n in enumerate(direct.body) if isinstance(n,ast.Assign)
                and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="owned")
    direct.body = direct.body[:stop] + ast.parse("""return dict(
        frame="direct", account=account, route=payload["route_id"], peer=message.peer_id,
        message_id=message.message_id, suffix=message.message_id[len(account)+1:])""").body
    scope["_event"] = lambda *_: {"frame":"event"}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[direct,dispatch],type_ignores=[])),
                 "<legacy pre-store dispatch>", "exec"),scope)
    standard = {"schema":"universal.inbox.message.v1","source":"telegram",
                "sender":"fictional-sender","peer_id":"-001","message_id":"account|-001:1"}
    frame = {"route_id":"telegram","account_id":"account","message":standard}
    variants = [frame, None, [], {}, {"route_id":"telegram","account_id":"account","event":{}},
                {"route_id":None,"account_id":None,"event":None},
                {**frame,"event":{}}, {**frame,"extra":1},
                {k:v for k,v in frame.items() if k!="route_id"},
                {**frame,"route_id":"fictional-other"}, {**frame,"route_id":1},
                {**frame,"account_id":1}, {**frame,"account_id":""},
                {**frame,"account_id":"other"},
                {**frame,"account_id":"проба","message":{**standard,"message_id":"проба|-001:7"}},
                {**frame,"account_id":"a|b:","message":{**standard,"message_id":"a|b:|-001:7"}},
                {**frame,"message":{}}, {**frame,"account_id":None,"message":{}}]
    variants += [{**frame,"message":{**standard,**change}} for change in (
        {"source":" TELEGRAM "},{"source":"matrix"},{"direction":"outgoing"},{"direction":"system"},
        {"direction":" INCOMING "},{"peer_id":"","message_id":"account|:1"},
        {"peer_id":"١","message_id":"account|١:1"},{"peer_id":"+1","message_id":"account|+1:1"},
        {"peer_id":"--1","message_id":"account|--1:1"},{"peer_id":"0","message_id":"account|0:1"},
        {"peer_id":"  -001  ","message_id":" account|-001:1 "},
        {"peer_id":"1","message_id":"account|1:999999999999999999999999999999"},
        {"message_id":"account|-001:0"},{"message_id":"account|-001:01"},
        {"message_id":"account|-001:+1"},{"message_id":"account|-001:١"},
        {"message_id":"account|-001:1:2"},{"message_id":"account|-001:1\n2"},
        {"received_at":0,"direction":"outgoing"},{"provider_read":1},
        {"schema":"bad"},{"message_id":None})]
    result = []
    service = SimpleNamespace(_store=SimpleNamespace(_lock=nullcontext()))
    for payload in variants:
        claim = payload.get("account_id") if isinstance(payload,dict) else None
        # Independently supplied legacy registration is fictional and equals
        # the claim only for comparing lexical self-consistency. This is not
        # proof of actual account/owner matching; no store checks are run.
        account = claim if isinstance(claim,str) and claim else "fictional-registered"
        try:
            expected = scope["ingest"](service,{"user_id":"fictional-owner","account_ref":account},payload,100.0)
        except (ValueError,PermissionError) as err:
            expected = {"error":str(err)}
        result.append(dict(payload=payload,expected=expected))
    return result


def test_exact_legacy_direct_message_frame_reference():
    assert reference() == json.loads(FIXTURE.read_text())
