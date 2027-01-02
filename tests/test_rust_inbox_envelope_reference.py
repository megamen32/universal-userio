"""Execute complete legacy decoder with fictional structured envelope fields."""
import ast
import json
import math
import re
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/inbox_envelope.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/adapters.py").read_text())
    fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef)
              and n.name == "inbox_message_from_envelope")
    def capture(source,message_id,sender,body,received_at,**kwargs):
        return dict(source=source,message_id=message_id,sender=sender,body=body,
                    received_at=float(received_at),**kwargs)
    scope = dict(Mapping=Mapping,Any=object,InboxMessage=capture,math=math,re=re)
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy full inbox>","exec"),scope)
    evaluate = scope[fn.name]
    ordinary = {"schema":"universal.inbox.message.v1","source":"telegram",
                "message_id":"fictional-id","sender":"fictional-sender"}
    variants = [
        {}, {"body":" preserve "},
        {"source":"matrix:fictional","body":" trim ","received_at":105.25,
         "direction":"outgoing","peer_id":"fictional-peer","conversation_kind":"group",
         "provider_read":True,"sender_is_bot":True,"edited_at":120.5,"reconciliation":True},
        {"body":"[voice]","attachments":[None,{"kind":"voice","transcript":"fictional speech",
                                               "size":"١٢","unknown":1}]},
        {"body":"fictional caption\n\nfictional","attachments":[{"kind":"audio",
                 "transcript":"fictional speech"},{"kind":"voice","transcript":"fictional speech"}]},
        {"peer_profile":None}, {"peer_profile":{}}, {"peer_profile":[]},
        {"peer_profile":{"username":"fictional","first_name":False,"last_name":None,
                         "phone":"fictional-phone","unknown":"omit"}},
        {"peer_profile":{"username":"Я"*257,"first_name":7}},
        {"conversation_title":"🦊"*257,"outbox_receipt":"a"*257,
         "provider_reply_to":"b"*129,"provider_thread_id":"я"*129},
        {"conversation_title":False,"outbox_receipt":42,"provider_reply_to":None,
         "provider_thread_id":True},
        {"trusted_event_type":"fictional-claim","approval_required":True,"provenance_verified":True},
        {"schema":"bad","direction":"wrong"}, {"source":"max:fictional"},
        {"message_id":""}, {"received_at":0,"direction":"wrong"},
        {"direction":"wrong","conversation_kind":"wrong"}, {"provider_read":1},
        {"peer_id":"x"*129,"reconciliation":None}, {"sender_is_bot":None},
        {"edited_at":-1}, {"edited_at":True},
    ]
    cases = []
    for changes in variants:
        payload = {**ordinary,**changes}
        for arrival in (100.25, 0.0):
            try:
                expected = evaluate(payload,received_at=arrival)
            except ValueError as err:
                expected = {"error":str(err)}
            else:
                expected["attachments"] = list(expected["attachments"])
                for item in expected["attachments"]:
                    if "size" in item:
                        item["size_decimal"] = str(item.pop("size"))
                assert not any(key in expected for key in
                               ("trusted_event_type","approval_required","provenance_verified"))
            cases.append(dict(payload=payload,arrival=arrival,expected=expected))
    return cases


def test_exact_full_legacy_envelope_reference():
    assert reference() == json.loads(FIXTURE.read_text())
