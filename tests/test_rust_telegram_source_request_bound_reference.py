"""Execute exact registered history selection and request shape with inert registry."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_source_request_bound.json"

def reference():
    messenger=ast.parse((ROOT/"src/universal_userio/messenger.py").read_text())
    resolve=next(n for n in ast.walk(messenger) if isinstance(n,ast.FunctionDef) and n.name=="resolve")
    selector=next(n for n in resolve.body if isinstance(n,ast.If) and any(
        isinstance(child,ast.Constant) and child.value=="history_page" for child in ast.walk(n.test)))
    selector.body=ast.parse("selected=True").body
    selection=compile(ast.fix_missing_locations(ast.Module(body=[selector],type_ignores=[])),
                      "<legacy registered history selection>","exec")
    tree=ast.parse((ROOT/"src/universal_userio/connector_source.py").read_text())
    fn=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="resolve_source")
    request=compile(ast.Module(body=fn.body[:1],type_ignores=[]),"<legacy request metadata>","exec")
    cases=[]
    for peer,message in [("-1","1"),("1","9"),("-99","10"),("123","99"),("-123","999"),
                         ("7","1099"),("9","9007199254740991"),("-8","9"*80),
                         ("6","123456789012345678901234567890")]:
        for registered in (False,True):
            for count in (0,1,2):
                calls=[]
                def execute(user,account,operation,payload):
                    assert user=="fictional-owner" and account=="fictional-account"
                    calls.append(dict(operation=operation,**payload))
                    return {}
                registry=SimpleNamespace(has_account=lambda *_:registered,
                    advertised=lambda *_:[(str(i),["history_page"]) for i in range(count)]+
                                         [("unrelated",["profile"])],execute=execute)
                ns=dict(registry=registry,self=SimpleNamespace(user="fictional-owner"),
                        api=SimpleNamespace(user="fictional-owner"),account_ref="fictional-account",
                        channel="telegram",peer_id=peer,provider_message_id=message,selected=False)
                exec(selection,ns)
                if ns["selected"]:
                    exec(request,ns)
                    assert len(calls)==1
                    expected=calls[0]
                else:
                    assert not calls
                    expected={"not_selected":True}
                cases.append(dict(peer=peer,message=message,registered=registered,
                                  capabilities=count,expected=expected))
    return cases

def test_exact_legacy_registered_history_request_reference():
    assert reference()==json.loads(FIXTURE.read_text())
