"""Exact old coverage status return and cache projection with synthetic facts."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
import sys

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/search_coverage.json"
FP="a"*32
OWNER="fixture-owner"


def status_projection(counts, scope):
    tree=ast.parse((ROOT/"src/universal_userio/semantic_index.py").read_text())
    fn=next(node for node in tree.body if isinstance(node,ast.FunctionDef)
            and node.name=="_status_from_db")
    final=fn.body[-1]
    assert isinstance(final,ast.Return)
    final_code=compile(ast.Expression(final.value),"<old semantic status result>","eval")
    class DB:
        def execute(self,sql,args):
            assert sql=="SELECT COALESCE(MAX(rowid),0) FROM messages WHERE user_id=?"
            assert args==(OWNER,)
            return SimpleNamespace(fetchone=lambda:[counts["max_rowid"]])
    return eval(final_code,{"scope_checkpoint":lambda store,uid,fingerprint:counts["checkpoint"]},
                {**counts,"db":DB(),"uid":OWNER,"store":None,"fingerprint":FP,"scope":scope})


def reference(case):
    tree=ast.parse((ROOT/"src/universal_userio/search.py").read_text())
    fn=next(node for node in tree.body if isinstance(node,ast.FunctionDef)
            and node.name=="search_coverage_payload")
    class StripImport(ast.NodeTransformer):
        def visit_ImportFrom(self,node):
            assert node.module is None and node.names[0].name=="semantic_index"
            return ast.copy_location(ast.Pass(),node)
    fn=StripImport().visit(fn)
    scope=case["scope"]
    config=case["configured"]
    fp=FP if config else ""
    text=lambda store,*,user_id:{"messages":case["text"]["messages"],
          "conversations":case["text"]["conversations"],"exact":True}
    semantic=lambda store,*,user_id,conversation_ids=():status_projection(
        case["scoped"] if conversation_ids else case["semantic"],conversation_ids)
    store=SimpleNamespace()
    kept={}
    for kind,facts,selection in (("text",case["text"],()),("semantic",case["semantic"],()),
                                 ("scope",case["scoped"],tuple(scope))):
        if facts is None or facts["age"] is None:continue
        value=text(store,user_id=OWNER) if kind=="text" else status_projection(facts,selection)
        kept[(kind,OWNER,fp,selection)]=(100.0-facts["age"],value)
    store._search_coverage=kept
    settings=SimpleNamespace(configured=lambda:config)
    env={"semantic_index":SimpleNamespace(resolve_settings=lambda *args,**kwargs:settings,
                                           config_fingerprint=lambda _:FP,
                                           status=semantic),
         "text_coverage":text,"time":SimpleNamespace(monotonic=lambda:100.0),
         "COVERAGE_SECONDS":30.0,"Any":object,"Sequence":list}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[fn],type_ignores=[])),
                 "<old coverage cache projection>","exec"),env)
    return env["search_coverage_payload"](store,user_id=OWNER,conversation_ids=scope)


def test_native_search_coverage_reference():
    for case in json.loads(FIXTURE.read_text()):
        assert reference(case)==case["expected"],case["name"]


if __name__=="__main__":
    if "--generate" in sys.argv:
        cases=json.loads(FIXTURE.read_text())
        for case in cases:case["expected"]=reference(case)
        FIXTURE.write_text(json.dumps(cases,indent=2)+"\n")
    else:
        test_native_search_coverage_reference()
        print("search coverage legacy reference PASS")
