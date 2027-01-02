import ast
import json
from pathlib import Path

LEGACY=Path(__file__).resolve().parents[1]/"src/universal_userio/store.py"
M1='{"message_rowid":1,"anchor_id":"rowid:1","source":"local","message_id":"first","sender":"Fictional","direction":"incoming","received_at":1.0,"body":"","body_truncated":false}'
M2='{"message_rowid":2,"anchor_id":"rowid:2","source":"local","message_id":"second","sender":"Fictional","direction":"incoming","received_at":2.0,"body":"","body_truncated":false}'
M3='{"message_rowid":3,"anchor_id":"rowid:3","source":"local","message_id":"attachment","sender":"Fictional","direction":"incoming","received_at":3.0,"body":"","attachments":[{"kind":"doc","size":1}],"body_truncated":false}'


def legacy_budget(records,limit):
    tree=ast.parse(LEGACY.read_text())
    helpers=[next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name==name)
             for name in ("_estimated_tokens","_prefix_for_tokens","_select_context_suffix","_allocate_context_tokens")]
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="bounded_conversation_context")
    start=next(i for i,n in enumerate(fn.body) if isinstance(n,ast.AnnAssign)
               and isinstance(n.target,ast.Name) and n.target.id=="candidates")
    wrapper=ast.parse("def budget(records,message_limit,token_limit):\n pass").body[0]
    wrapper.body=fn.body[start:]
    ns={"json":json,"self":None,"store_read_evaluator":lambda _:None}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[*helpers,wrapper],type_ignores=[])),str(LEGACY),"exec"),ns)
    wires=[]
    actual_select=ns["_select_context_suffix"]
    def capture(metadata,token_limit,**kw):
        wires.extend(metadata)
        return actual_select(metadata,token_limit,**kw)
    ns["_select_context_suffix"]=capture
    result=ns["budget"](records,len(records),limit)
    return [(r["message_rowid"],r["body"],r["body_truncated"]) for r in result],wires


def estimate(wire):
    ascii_chars=sum(ord(c)<128 for c in wire)
    return (ascii_chars+2)//3+len(wire)-ascii_chars


def record(rowid,mid,body,attachments=()):
    return {"message_rowid":rowid,"source":"local","message_id":mid,"sender":"  Fictional  ",
            "direction":"incoming","received_at":float(rowid),"body":body,"attachments":list(attachments)}


def test_exact_wire_and_ordered_equal_share_prefix_truncation():
    records=[record(1,"first","  abcdefghi  "),record(2,"second","ёжикabc")]
    actual,wires=legacy_budget(records,estimate(M1)+estimate(M2)+1+7)
    assert wires==[M1,M2]
    assert actual==[(1,"abcdefghi",False),(2,"ёжик",True)]


def test_newest_suffix_and_strict_metadata_budget():
    records=[record(1,"first","abcdefghi"),record(2,"second","ёжикabc")]
    assert legacy_budget(records,estimate(M2)+1+2)[0]==[(2,"ёж",True)]
    assert legacy_budget(records,estimate(M2)+1)[0]==[]


def test_skip_blank_without_attachment_but_attachment_only_retained():
    actual,wires=legacy_budget([record(1,"first","\x1c "),record(3,"attachment","",[{"kind":"doc","size":1}])],
                              estimate(M3)+1+3)
    assert wires==[M3]
    assert actual==[(3,"",False)]
