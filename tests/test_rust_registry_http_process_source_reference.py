"""Execute exact legacy fixed registry environment selector with fictional source."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-provider-http/tests/fixtures/registry_http_process_source.json"

def reference():
    tree=ast.parse((ROOT/"src/universal_userio/connector_contract.py").read_text())
    cls=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="ConnectorRegistry")
    fn=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="from_environment")
    assignment=next(n for n in fn.body if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name)
                    and n.targets[0].id=="entries")
    code=compile(ast.Module(body=[assignment],type_ignores=[]),"<legacy fixed source selection>","exec")
    # Reuse actual legacy inert-constructor structural reference for shape.
    import runpy
    prior=runpy.run_path(str(ROOT/"tests/test_rust_connector_registry_config_metadata_reference.py"))["reference"]()
    cases=[]
    def evaluate(raw,declared,structural_error=False):
        names=[]
        class Environment:
            def get(self,name,default):
                names.append(name)
                return default if raw is None else raw
        ns=dict(os=SimpleNamespace(environ=Environment()),json=json)
        try:
            exec(code,ns)
        except ValueError:
            expected=dict(error="json")
        else:
            expected=dict(error="shape") if structural_error else dict(parsed=ns["entries"])
        assert names==["USERIO_CONNECTORS_V1"]
        cases.append(dict(raw=raw,declared=declared,**expected))
    for raw in (None,"","bad-json","[]","["):
        evaluate(raw,[])
    for case in prior:
        evaluate(json.dumps(case["entries"],ensure_ascii=False),case["declared"],
                 isinstance(case["expected"],dict) and "error" in case["expected"])
    return cases

def test_exact_legacy_fixed_process_source_reference():
    assert reference()==json.loads(FIXTURE.read_text())
