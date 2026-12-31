"""Execute exact registered read predicate and provider condition on fictional metadata."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/configured_telegram_account_read.json"

def reference():
    tree=ast.parse((ROOT/"src/universal_userio/messenger.py").read_text())
    allow=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="_allow")
    # Keep exact registered branch only. No fallback capability or provider.
    allow.body=allow.body[:2]
    scope={}
    exec(compile(ast.Module(body=[allow],type_ignores=[]),"<legacy registered read>","exec"),scope)
    resolve=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="resolve")
    condition=next(n for n in resolve.body if isinstance(n,ast.If) and any(
        isinstance(c,ast.Constant) and c.value=="history_page" for c in ast.walk(n.test)))
    selector=compile(ast.Expression(body=condition.test),"<legacy Telegram category>","eval")
    cases=[]
    registry=SimpleNamespace(has_account=lambda *_:True,advertised=lambda *_:[("fictional",["history_page"])])
    for provider in ("telegram","Telegram","matrix","telegram:fictional"):
        for enabled in (False,True):
            for read in (False,True):
                for user_read in (False,True):
                    account={"provider":provider,"enabled":enabled,"capabilities":["read"] if read else []}
                    api=SimpleNamespace(service=SimpleNamespace(connector_registry=registry),user="fictional-owner",
                        _account=lambda *_:account,store=SimpleNamespace(capability_enabled=lambda *_args,**_kwargs:user_read))
                    try:
                        scope["_allow"](api,"fictional-account","read")
                    except PermissionError as exc:
                        assert str(exc)=="account_or_user_read_disabled"
                        expected="disabled"
                    else:
                        selected=eval(selector,dict(channel=provider,registry=registry,self=api,account_ref="fictional-account"))
                        expected="observed" if selected else "not_telegram"
                    cases.append(dict(provider=provider,enabled=enabled,read=read,user_read=user_read,expected=expected))
    return cases

def test_exact_legacy_registered_telegram_read_reference():
    assert reference()==json.loads(FIXTURE.read_text())
