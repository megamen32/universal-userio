"""Execute exact registered history source structural prefix on fictional rows."""
import ast
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_source_readback.json"

def reference():
    messenger=ast.parse((ROOT/"src/universal_userio/messenger.py").read_text())
    resolve=next(n for n in ast.walk(messenger) if isinstance(n,ast.FunctionDef) and n.name=="resolve")
    checks=[n for n in resolve.body if isinstance(n,ast.If) and any(
        isinstance(child,ast.Constant) and child.value in ("exact_peer_required","exact_provider_message_id_required")
        for child in ast.walk(n))]
    assert len(checks)==2
    inputs=compile(ast.Module(body=checks,type_ignores=[]),"<legacy exact target>","exec")
    tree=ast.parse((ROOT/"src/universal_userio/connector_source.py").read_text())
    fn=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="resolve_source")
    end=next(i for i,n in enumerate(fn.body) if isinstance(n,ast.Assign)
             and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="event")
    # Skip registry.execute; existing captured response is fictional.
    shape=compile(ast.Module(body=fn.body[1:end],type_ignores=[]),"<legacy first-row checks>","exec")
    row={"message_ref":"2","peer_ref":"-1","outgoing":False,"text":"fictional text"}
    page={"messages":[row]}
    cases=[]
    def evaluate(peer,message,page):
        ns=dict(peer_id=peer,provider_message_id=message,channel="telegram",page=page,re=re)
        try:
            exec(inputs,ns)
            exec(shape,ns)
        except ValueError as exc:
            expected={"error":str(exc)}
        else:
            expected={"no_refusal":True}
        cases.append(dict(peer=peer,message=message,page=page,expected=expected))
    for peer,message in [("-1","2"),("1","2"),("0","2"),("-0","2"),("+1","2"),("01","2"),
                         ("١","2"),(1,"2"),(None,"2"),("-1",2),("-1","01"),("-1","0"),
                         ("-1","-2"),("-1","٢"),("-1","2\n")]:
        evaluate(peer,message,page)
    for candidate in ({}, {"messages":None},{"messages":{}},{"messages":[]},{"messages":[None,row]},
                      {"messages":[{"message_ref":"1"},row]},
                      {"messages":[{**row,"service":True},row]},
                      {"messages":[{**row,"peer_ref":"another"},row]}):
        evaluate("-1","2",candidate)
    for change in ({"message_ref":2},{"message_ref":"1"},{"service":True},{"service":1},
                   {"service":"false"},{"service":[]},{"service":{}},{"service":False},{"service":None},
                   {"peer_ref":-1},{"peer_ref":"1"},{"outgoing":True},{"outgoing":0},{"outgoing":None},
                   {"text":None},{"text":1},{"text":""},{"text":" \u001c\u001f "},
                   {"text":"  fictional  "},{"text":"fictional","outgoing":True},
                   {"message_ref":"1","peer_ref":"wrong","text":""},
                   {"peer_ref":"wrong","text":""}):
        evaluate("-1","2",{"messages":[{**row,**change}]})
    for key in ("message_ref","peer_ref","outgoing","text"):
        evaluate("-1","2",{"messages":[{k:v for k,v in row.items() if k!=key}]})
    return cases

def test_exact_legacy_registered_history_first_row_reference():
    assert reference()==json.loads(FIXTURE.read_text())
