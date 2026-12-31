"""Execute legacy registry discovery and fixed selection on inert connector declarations."""
import ast
import json
from collections.abc import Mapping
from pathlib import Path
from types import SimpleNamespace
ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_history_registry_selection.json"

class ConnectorError(Exception):
    pass
class CoreBindingError(Exception):
    pass

def reference():
    caps=ast.parse((ROOT/"src/universal_userio/connector_capabilities.py").read_text())
    scope=dict(Mapping=Mapping,CoreBindingError=CoreBindingError,ConnectorError=ConnectorError)
    functions=[n for n in caps.body if isinstance(n,ast.FunctionDef)]
    exec(compile(ast.Module(body=functions,type_ignores=[]),"<legacy cap normalization>","exec"),scope)
    tree=ast.parse((ROOT/"src/universal_userio/connector_contract.py").read_text())
    registry=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="ConnectorRegistry")
    registry.body=[n for n in registry.body if isinstance(n,ast.FunctionDef) and n.name in
                   ("has_account","connectors","advertised","select_with_capabilities")]
    advertised=next(n for n in registry.body if n.name=="advertised")
    advertised.body=[n for n in advertised.body if not isinstance(n,ast.ImportFrom)]
    exec(compile(ast.Module(body=[registry],type_ignores=[]),"<legacy registry discovery>","exec"),scope)
    key=("fictional-owner","fictional-account")
    def connector(index,raw):
        def capabilities():
            if raw=="forbidden": raise ConnectorError("forbidden")
            if raw=="unavailable": raise RuntimeError("unavailable")
            return raw
        return SimpleNamespace(index=index,capabilities=capabilities)
    configured=[
        [],[["history_page"]],[["profile"],["history_page","history_page"]],
        [["history_page"],["history_page"]],[["profile"],[]],
        ["forbidden",["history_page"]],[["history_page"],"forbidden"],
        ["unavailable","forbidden"],["forbidden","unavailable"],
        [[1],["history_page"]],["history_page"],[{"history_page":True}],
        [[" HISTORY_PAGE ","history_page","History_page"]],[["history_page"],[]],
    ]
    cases=[]
    def evaluate(config,first,current):
        reg=scope["ConnectorRegistry"]()
        reg._read_evaluator=None
        slots=[] if config is None else [connector(i,raw) for i,raw in enumerate(config)]
        reg.registrations={} if config is None else {key:tuple(slots)}
        linked_calls=[]
        selected_link=None if current is None else connector(0,current)
        first_object=connector(-1,["profile"])
        def linked(*_):
            linked_calls.append(1)
            if len(linked_calls)==1:
                return first_object if first=="present" else None
            return selected_link
        reg.linked=linked
        try:
            chosen,capabilities=reg.select_with_capabilities(*key,"history_page")
        except ConnectorError as exc:
            expected={"error":str(exc)}
        else:
            assert chosen is (slots[chosen.index] if config is not None else selected_link)
            expected={"slot":chosen.index,"capabilities":sorted(capabilities)}
        if config is not None:
            assert not linked_calls
        elif first=="present":
            assert len(linked_calls)==2
        else:
            assert len(linked_calls)==1
        cases.append(dict(configured=config,linked_first=first,linked_current=current,expected=expected))
    for config in configured:
        evaluate(config,"present",["history_page"])
    for first in ("present","absent"):
        for current in (None,["history_page"],["profile"],"forbidden","unavailable",[1],
                        ["history_page","history_page","profile"]):
            evaluate(None,first,current)
    return cases

def test_exact_legacy_registered_history_discovery_reference():
    assert reference()==json.loads(FIXTURE.read_text())
