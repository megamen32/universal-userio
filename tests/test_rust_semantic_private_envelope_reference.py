"""Exact legacy successful semantic response shape, no real provider or data."""
import ast
import pathlib
import re
import types

ROOT=pathlib.Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src/semantic_private_envelope.rs"

def reference(selected, candidates, limit, requested):
    source=ast.parse((ROOT/"src/universal_userio/search.py").read_text())
    search=next(n for n in source.body if isinstance(n,ast.FunctionDef) and n.name=="search_messages")
    mode=next(n for n in source.body if isinstance(n,ast.FunctionDef) and n.name=="_mode_used")
    positive=next(n for n in ast.walk(search) if isinstance(n,ast.Assign)
        and any(isinstance(v,ast.Name) and v.id=="semantic" for v in n.targets)
        and isinstance(n.value,ast.Dict)
        and any(isinstance(k,ast.Constant) and k.value=="available" and isinstance(v,ast.Constant) and v.value is True for k,v in zip(n.value.keys,n.value.values)))
    order=next(n for n in ast.walk(search) if isinstance(n,ast.Assign) and any(isinstance(v,ast.Name) and v.id=="order" for v in n.targets))
    sorter=next(n for n in ast.walk(search) if isinstance(n,ast.Call) and isinstance(n.func,ast.Attribute) and n.func.attr=="sort" and isinstance(n.func.value,ast.Name) and n.func.value.id=="selected")
    env={"Mapping":dict,"Sequence":list,"Any":object,"selected":list(selected),
         "settings":types.SimpleNamespace(dimensions=1024,embedding_model="fictional-configured-model"),
         "candidates":candidates}
    exec(compile(ast.Module(body=[mode,positive,order],type_ignores=[]),"legacy","exec"),env)
    eval(compile(ast.Expression(sorter),"legacy","eval"),env)
    found={"results":[{"message_id":row,"match_type":kind,"analysis_policy":{"allowed":False}} for row,kind,_ in env["selected"][:limit]],
           "coverage":{"text":{"messages":2},"semantic":{"live_messages":2}},
           "semantic":env["semantic"],"mode_used":env["_mode_used"](env["semantic"],requested,env["selected"])}
    http=ast.parse((ROOT/"src/universal_userio/http_api.py").read_text())
    envelope=next(n.args[1] for n in ast.walk(http) if isinstance(n,ast.Call)
        and isinstance(n.func,ast.Attribute) and n.func.attr=="_reply" and len(n.args)>=2
        and isinstance(n.args[1],ast.Dict)
        and {k.value for k in n.args[1].keys if isinstance(k,ast.Constant)}=={"results","scope","coverage","semantic","mode_used"})
    return eval(compile(ast.Expression(envelope),"legacy-http","eval"),{"found":found})

def test_legacy_hybrid_full_exact_page_and_zero_hits_shape():
    normal=reference([("exact-fiction","exact",1.0),("semantic-fiction","semantic",0.9)],[1,2,3],1,"hybrid")
    assert set(normal)=={"results","scope","coverage","semantic","mode_used"}
    assert normal["scope"]=="message"
    assert normal["mode_used"]=="hybrid" and normal["results"][0]["match_type"]=="exact"
    assert normal["semantic"]=={"available":True,"reason":"","dimensions":1024,"model":"fictional-configured-model","candidates":3}
    zero=reference([],[],20,"semantic")
    assert zero["results"]==[] and zero["mode_used"]=="text" and zero["semantic"]["available"] is True
    assert zero["semantic"]["candidates"]==0

def test_native_renderer_fixed_keys_reference():
    # Static field parity for the actual native renderer; native behavior
    # itself is covered by its dedicated Rust test fixture.
    text=RUST.read_text()
    block=re.search(r'Ok\(json!\(\{(.*?)\}\)\)',text,re.S).group(1)
    keys=set(re.findall(r'"([a-z_]+)"\s*:',block))
    assert keys=={"results","scope","coverage","semantic","mode_used","available","reason","dimensions","model","candidates"}
    assert '"available": true' in block and '"reason": ""' in block
    assert '"scope": "message"' in block
