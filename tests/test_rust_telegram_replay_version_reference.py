"""Actual legacy newer-edit comparison only; fictional exact-record metadata."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_replay_version.json"


def reference():
    tree=ast.parse((ROOT / "src/universal_userio/inbound_connector.py").read_text())
    fn=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="_superseded_native_delivery")
    namespace={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy>","exec"),namespace)
    evaluate=namespace[fn.name]
    ordinary={"prior_received_at":100.0,"prior_direction":"incoming","prior_edited_at":120.0,
              "incoming_direction":"incoming","original_native_at":100,"incoming_edited_at":0.0}
    variants=[
        {}, {"original_native_at":None}, {"original_native_at":"100"},
        {"prior_received_at":1.0,"original_native_at":True},
        {"prior_received_at":0.0,"original_native_at":0},
        {"prior_received_at":-1.0,"original_native_at":-1},
        {"prior_received_at":101.0}, {"incoming_direction":"outgoing"},
        {"prior_edited_at":None}, {"prior_edited_at":100.0},
        {"incoming_edited_at":120.0}, {"incoming_edited_at":121.0},
        {"incoming_edited_at":119.99}, {"incoming_edited_at":None},
        {"prior_received_at":100.25,"original_native_at":100.25},
        {"prior_received_at":100.25,"original_native_at":100.250001},
        {"prior_received_at":float(2**53),"original_native_at":2**53+1,"prior_edited_at":float(2**53+4)},
        {"prior_received_at":float(2**53+2),"original_native_at":2**53+2,"prior_edited_at":float(2**53+4)},
        {"prior_received_at":float(2**64-1),"original_native_at":2**64-1,"prior_edited_at":float(2**64+4096)},
        {"prior_direction":"outgoing","incoming_direction":"outgoing"},
        {"original_native_at":100.0},
    ]
    cases=[]
    for change in variants:
        facts={**ordinary,**change}
        prior={"received_at":facts["prior_received_at"],"direction":facts["prior_direction"],
               "edited_at":facts["prior_edited_at"]}
        incoming=SimpleNamespace(direction=facts["incoming_direction"],edited_at=facts["incoming_edited_at"])
        cases.append({**facts,"expected":evaluate(prior,incoming,facts["original_native_at"])})
    return cases


def test_exact_legacy_telegram_replay_version_reference():
    assert reference()==json.loads(FIXTURE.read_text())
