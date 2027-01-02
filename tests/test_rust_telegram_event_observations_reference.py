"""Execute legacy event control and watermark policy with inert synthetic effects."""
import ast
import json
import re
from contextlib import nullcontext
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from universal_userio.inbound_connector import _event_timestamp
from universal_userio.rust_core_binding import store_read_evaluator

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_event_observations.json"

def reference():
    tree=ast.parse((ROOT/"src/universal_userio/inbound_connector.py").read_text())
    fn=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="_event")
    scope=dict(re=re,datetime=datetime,_event_timestamp=_event_timestamp,
               store_read_evaluator=store_read_evaluator,_ingest_locked=lambda *_,**__: {})
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy event decision>","exec"),scope)
    store_tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(n for n in store_tree.body if isinstance(n,ast.ClassDef) and n.name=="SQLiteUserIOStore")
    mirror=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="telegram_mirror_state")
    prefix=[n for n in mirror.body if isinstance(n,(ast.If,ast.For))][:2]
    maximum=next(n for n in ast.walk(mirror) if isinstance(n,ast.Assign)
                 and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="next_outbox")
    read_code=compile(ast.Module(body=prefix+[maximum],type_ignores=[]),"<legacy read maximum>","exec")

    message={"outgoing":True,"peer_id":1,"id":2,"message":"fictional","date":"2000-01-01T00:00:00+00:00"}
    outgoing={"cursor":"1","event_type":"new_message","message":message}
    events=[{**outgoing,"origin":v} for v in ("connector","unattributed","invalid",None)]
    events += [outgoing,{**outgoing,"message":{**message,"outgoing":False},"origin":"ignored"},
               {"cursor":"1","event_type":"gap_detected"}]
    cases=[]
    def evaluate(raw,account,existing,prior_kind,prior_watermark):
        observed={}
        class InertDB:
            def execute(self,sql,params=()):
                if sql.lstrip().startswith("INSERT INTO telegram_passive_events"):
                    assert "ON CONFLICT DO UPDATE SET origin=excluded.origin WHERE excluded.origin='connector'" in sql
                    origin=params[4]
                    observed.update(origin=origin, conflict="no_existing" if not existing else
                                    "connector_precedence" if origin=="connector" else "preserve")
                return []
            def __enter__(self):
                return self
            def __exit__(self,*_):
                return False
        def read(**kwargs):
            ns=dict(account_ref=kwargs["account_ref"],peer_id=kwargs["peer_id"],
                    read_inbox_max_id=None,read_outbox_max_id=kwargs["read_outbox_max_id"],
                    read_state=None if prior_watermark is None else {"outbox_max":prior_watermark})
            exec(read_code,ns)
            observed.update(prior=prior_watermark,supplied=kwargs["read_outbox_max_id"],maximum=ns["next_outbox"])
        payload={"route_id":"telegram","account_id":account,"event":raw}
        store=SimpleNamespace(_lock=nullcontext(),_connection=InertDB(),
            route_allowed=lambda **_:True,accounts=lambda **_:[{"id":account,"provider":"telegram",
                "enabled":True,"capabilities":["read"]}],telegram_mirror_state=read)
        try:
            scope["_event"](SimpleNamespace(_store=store),{"user_id":"fictional-owner","account_ref":account},payload,100.0)
        except KeyError:
            expected={"error":"missing_origin"}
        except ValueError as exc:
            expected={"error":{"invalid origin":"invalid_origin",
                "exact Telegram account and peer required":"read_scope",
                "read watermark must be a nonnegative integer":"watermark"}[str(exc)]}
        else:
            expected=observed or {"incoming":True}
        cases.append(dict(payload=payload,existing=existing,prior_kind=prior_kind,
                          prior_watermark=prior_watermark,expected=expected))
    for raw in events:
        for existing in (False,True):
            evaluate(raw,"telegram:fictional",existing,"origin",None)
    for account,peer,max_id in [
        ("telegram:fictional",1,7),("telegram:fictional","---1",0),
        ("telegram:fictional","-001",None),("telegram:fictional","+1",7),
        ("telegram:fictional","1",-1),("telegram:fictional","1",True),
        ("telegram:fictional","1",1.0),("telegram:fictional","1","7"),
        ("other","1",7),("telegram:fictional",None,7),
    ]:
        for prior in (None,0,10,-1):
            evaluate({"cursor":"1","event_type":"message_read","inbox":False,"peer_id":peer,"max_id":max_id},
                     account,False,"watermark",prior)
    return cases

def test_exact_legacy_event_observation_reference():
    assert reference()==json.loads(FIXTURE.read_text())
