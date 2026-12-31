"""Actual MAX legacy ingress metadata expressions, no body/attachment/provider."""
import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-max-adapter/tests/fixtures/max_ingress_metadata.json"


def snippets():
    ingress = ast.parse((ROOT / "src/universal_userio/max_ingress.py").read_text())
    envelope = next(n for n in ingress.body if isinstance(n, ast.FunctionDef) and n.name == "message_envelope")
    # Keep id refusal and the actual metadata statements from timestamp on.
    # Body presence and attachment/ref handling are separate, not executed.
    begin = next(i for i,n in enumerate(envelope.body) if isinstance(n, ast.Assign)
                 and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="timestamp")
    prefix = ast.parse("attachments=[]\ntext=''").body
    envelope.body=[envelope.body[1],*prefix,*envelope.body[begin:]]
    account = ast.parse((ROOT / "src/universal_userio/max_accounts.py").read_text())
    wrapper = next(n for n in account.body if isinstance(n,ast.FunctionDef) and n.name=="envelope_for")
    worker = next(n for n in account.body if isinstance(n,ast.FunctionDef) and n.name=="poll_personal_max")
    call = next(n for n in ast.walk(worker) if isinstance(n,ast.Call)
                and isinstance(n.func,ast.Name) and n.func.id=="envelope_for")
    kind = next(k.value for k in call.keywords if k.arg=="kind")
    reconc = next(n for n in ast.walk(worker) if isinstance(n,ast.Assign)
                  and isinstance(n.targets[0],ast.Subscript) and isinstance(n.targets[0].slice,ast.Constant)
                  and n.targets[0].slice.value=="reconciliation")
    namespace={}
    exec(compile(ast.Module(body=[envelope,wrapper],type_ignores=[]),"<legacy>","exec"),namespace)
    return namespace,compile(ast.Expression(kind),"<legacy>","eval"),compile(ast.Expression(reconc.value),"<legacy>","eval")


def reference():
    namespace,kind,reconciliation=snippets()
    cases=[]
    basic={"id":"fixture-id","time":1000}
    vectors=[
        ("max",None,{},True,False,False),
        ("max:fixture","CHAT",{"id":42,"sender":"fixture-own"},False,False,False),
        ("max:fixture","GROUP",{"out":True},False,True,False),
        ("max","chat",{"sender":""},False,False,True),
        ("max","CHAT",{"sender":None,"updateTime":1250.5},False,False,False),
        ("max:fixture","GROUP",{"out":"false","time":1000.25},False,False,False),
        ("max",None,{"sender":False,"updateTime":True},False,False,False),
        ("max",None,{"link":{"type":"REPLY","messageId":"fixture-alias","message":{"id":"fixture-nested"}}},False,False,False),
        ("max",None,{"link":{"type":"REPLY","messageId":0,"message":{"id":8}}},False,False,False),
        ("max",None,{"link":{"type":"FORWARD","messageId":"fixture-no"}},False,False,False),
        ("max",None,{"link":{"type":"REPLY","message":{"id":False}}},False,False,False),
        ("max",None,{"updateTime":-2},False,False,False),
        ("max",None,{"time":True},False,False,False),
        ("max",None,{"time":False},False,False,False),
        ("max",None,{"time":None},False,False,False),
        ("max",None,{"time":"1000"},False,False,False),
        ("max",None,{"time":0},False,False,False),
        ("max",None,{"updateTime":"1"},False,False,False),
        ("max",None,{"id":None},False,False,False),
        ("max",None,{"id":False},False,False,False),
    ]
    fields=("message_id","sender","peer_id","received_at","edited_at","direction","conversation_kind","provider_reply_to","reconciliation")
    for account,chat_type,changes,missing,stored,before in vectors:
        row={**basic,**changes}
        peer,own="fixture-peer","fixture-own"
        error=False
        result=None
        try:
            result=namespace["envelope_for"](account,row,peer,own,kind=eval(kind,{"chat":{"type":chat_type}}))
            if result is not None:
                # The relation is fictional; no cursor bytes or stored record.
                cursor=int(row.get("time") or 0)+(1 if before else 0)
                result["reconciliation"]=eval(reconciliation,{"previous":None if missing else "",
                  "stored":{} if stored else None,"item":row,"cursor":cursor})
                result={k:result[k] for k in fields}
        except (ValueError,TypeError):
            error=True
        cases.append({"account":account,"peer":peer,"own":own,"chat_type":chat_type,"row":row,
                      "history":{"missing":missing,"stored":stored,"before":before},"error":error,"expected":result})
    return cases


def test_exact_legacy_max_ingress_metadata():
    assert reference() == json.loads(FIXTURE.read_text())
