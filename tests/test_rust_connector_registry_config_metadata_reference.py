"""Execute legacy configured registry structural prefix with inert constructors."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/connector_registry_config_metadata.json"

def reference():
    tree=ast.parse((ROOT/"src/universal_userio/connector_contract.py").read_text())
    policy=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="http_download_policy")
    cls=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="ConnectorRegistry")
    fn=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="from_environment")
    cls.body=[fn]
    scope=dict(DEFAULT_HTTP_BYTES=2*1024*1024,MAX_HTTP_BYTES=20*1024*1024,
               configured_read_evaluator=lambda:None,json=json)
    exec(compile(ast.Module(body=[policy,cls],type_ignores=[]),"<legacy registry config>","exec"),scope)
    legacy=scope["ConnectorRegistry"]
    legacy.__init__=lambda self,registrations,read_evaluator=None:setattr(self,"registrations",registrations)
    a={"user_id":"fictional-owner","account_ref":"fictional-account","adapter":"fixture"}
    h={"user_id":"fictional-owner","account_ref":"fictional-account",
       "url":"opaque-endpoint-shape","token_file":"opaque-reference-shape"}
    variants=[[],{},None,1,[None],[{}],[a],[h],
              [a,h,{**a,"account_ref":"other"},{**a,"user_id":"other"},a],
              [{**a,"user_id":" "},{**a,"account_ref":" "}],
              [{**a,"adapter":"FIXTURE"}],[{**a,"adapter":"unavailable"}],
              [{**a,"adapter":None}],[{**a,"adapter":""}],
              [{**h,"url":""}],[{**h,"token_file":1}],[{**h,"url":" "}],
              [{**h,"adapter":"fixture"}],[{**a,"extra":"x"}],[{**a,"extra":False}],
              [{k:v for k,v in a.items() if k!="user_id"}],
              [{k:v for k,v in a.items() if k!="account_ref"}],
              [{**a,"http_download_max_bytes":1,"http_download_max_index":0}],
              [{**h,"http_download_max_bytes":20*1024*1024,"http_download_max_index":99}],
              [{**a,"http_download_max_bytes":0}],[{**a,"http_download_max_bytes":20*1024*1024+1}],
              [{**a,"http_download_max_bytes":True}],[{**a,"http_download_max_bytes":1.0}],
              [{**a,"http_download_max_index":-1}],[{**a,"http_download_max_index":100}],
              [{**a,"http_download_max_index":False}],[{**a,"http_download_max_index":None}],
              [{"http_download_max_index":100}],[a,{**a,"http_download_max_index":100}]]
    cases=[]
    for entries in variants:
        for declared in (["fixture"],[]):
            slots=[]
            def inert(kind):
                c=SimpleNamespace(kind=kind,slot=len(slots),http_download_policy=(2*1024*1024,99))
                slots.append(c)
                return c
            # Deliberately do not validate or retain endpoint/token values: actual
            # HTTP constructor and local factory effects are later prerequisites.
            scope["HttpConnector"]=lambda *_args,**_kwargs:inert({"http_shape":True})
            scope["os"]=SimpleNamespace(environ={"USERIO_CONNECTORS_V1":json.dumps(entries)})
            factories={name:(lambda *_,name=name:inert({"local_shape":name})) for name in declared}
            try:
                result=legacy.from_environment(factories)
            except ValueError as exc:
                expected={"error":str(exc)}
            except KeyError as exc:
                expected={"error":"missing_"+exc.args[0]}
            else:
                expected=[dict(owner=owner,account=account,entries=[
                    dict(slot=c.slot,kind=c.kind,max_bytes=c.http_download_policy[0],
                         max_index=c.http_download_policy[1]) for c in connectors])
                    for (owner,account),connectors in result.registrations.items()]
            cases.append(dict(entries=entries,declared=declared,expected=expected))
    return cases

def test_exact_legacy_config_structural_reference():
    assert reference()==json.loads(FIXTURE.read_text())
