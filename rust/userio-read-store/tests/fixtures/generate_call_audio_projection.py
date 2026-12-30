"""Regenerate pure call-audio projection fixtures from existing Python source.

Only explicitly synthetic metadata and relative presentation strings. Does
not import UserIO service, open archive/audio/receipt files, invoke lookup,
or access actual user data. Extracts only pure selection/formatting statements.
"""
import ast
import copy
import json
from pathlib import Path
from urllib.parse import quote

ROOT=Path(__file__).resolve().parents[4]
OUT=Path(__file__).with_name("call_audio_projection.json")

def source():
    return ast.parse((ROOT/"src/universal_userio/call_audio.py").read_text())

def literal(tree,name):
    node=next(n for n in tree.body if isinstance(n,ast.Assign) and
              any(isinstance(t,ast.Name) and t.id==name for t in n.targets))
    return ast.literal_eval(node.value)

def method(tree,name):
    return next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name==name)

def assignment(node,name):
    return isinstance(node,ast.Assign) and [t.id for t in node.targets if isinstance(t,ast.Name)]==[name]

def metadata_projector(tree,tracks):
    # Extract the exact two labels, relative URI construction, track dictionary
    # and final return from the verified-data portion of _recording. Exclude all
    # file/wave/receipt/transcript reads, which the real effect must perform.
    recording=method(tree,"_recording")
    loop=next(n for n in ast.walk(recording) if isinstance(n,ast.For)
        and any(isinstance(s,ast.Expr) and isinstance(s.value,ast.Call)
                and isinstance(s.value.func,ast.Attribute) and
                isinstance(s.value.func.value,ast.Name) and
                s.value.func.value.id=="tracks" and s.value.func.attr=="append" for s in n.body))
    label=next(s for s in loop.body if isinstance(s,ast.If) and
               any(assignment(inner,"label") for inner in s.body))
    base=next(s for s in loop.body if assignment(s,"base"))
    append=next(s for s in loop.body if isinstance(s,ast.Expr) and isinstance(s.value,ast.Call)
                and isinstance(s.value.func,ast.Attribute) and
                isinstance(s.value.func.value,ast.Name) and
                s.value.func.value.id=="tracks" and s.value.func.attr=="append")
    final=next(n for n in ast.walk(recording) if isinstance(n,ast.Return)
        and isinstance(n.value,ast.Dict) and "tracks" in
        [k.value for k in n.value.keys if isinstance(k,ast.Constant)])
    code="def project(conversation,message,data,transcript,rate,counts):\n"
    code+="    tracks=[]\n    frames=[]\n    for name,label in TRACKS.items():\n"
    code+="        count=counts[name]\n        frames.append(count)\n"
    for node in (label,base,append):
        code+="".join("        "+line+"\n" for line in ast.unparse(node).splitlines())
    code+="    "+ast.unparse(final)+"\n"
    env={"TRACKS":tracks,"quote":quote}
    exec(compile(code,"synthetic verified metadata projection","exec"),env)
    return env["project"]

def pure_enrich(tree,env):
    # Same enrich function except dependency import; constants are extracted
    # literally below and recording is a synthetic verified-effect spy only.
    node=copy.deepcopy(method(tree,"enrich"))
    class RemoveImport(ast.NodeTransformer):
        def visit_ImportFrom(self,n):
            assert n.module=="matrix_archive_history"
            assert {a.name for a in n.names}=={"EVENT_PREFIX","BODY"}
            return ast.copy_location(ast.Pass(),n)
    node=RemoveImport().visit(node)
    exec(compile(ast.fix_missing_locations(ast.Module(body=[node],type_ignores=[])),
                 "synthetic enrich selection","exec"),env)
    return env["enrich"]

def fixture(name,source="phone",direction="system",body="Звонок завершён",
            message_id="fixture/message ü",metadata=None,message_source=None):
    conversation={"id":"fixture/café +","source":source,"account_ref":"fixture-a","peer_id":"fixture-p"}
    message={"message_id":message_id,"source":message_source or source,"direction":direction,
             "body":body,"sender":"fixture-sender","other_field":"immutable"}
    return dict(id=name,conversation=conversation,message=message,metadata=metadata)

def run():
    tree=source()
    matrix=ast.parse((ROOT/"src/universal_userio/matrix_archive_history.py").read_text())
    project=metadata_projector(tree,literal(tree,"TRACKS"))
    complete=dict(complete=True,rate=8000,caller_frames=12345,assistant_frames=12345,
                  caller_transcript="пример 😀",assistant_transcript="fixture reply")
    unequal={**complete,"assistant_frames":5000,"assistant_transcript":""}
    cases=[
        fixture("phone-complete",body="Звонок завершён — fixture",metadata=complete),
        fixture("phone-unequal",metadata=unequal),
        fixture("phone-manifest-incomplete",metadata={**complete,"complete":False}),
        fixture("phone-no-verified-recording"),
        fixture("ordinary-incoming",direction="incoming"),
        fixture("ordinary-body",body="fixture ordinary message"),
        fixture("source-mismatch",message_source="sms"),
        fixture("telegram-label",source="telegram",metadata=complete),
        fixture("matrix-exact-event",source="matrix:fixture",body=literal(matrix,"BODY"),
                message_id=literal(matrix,"EVENT_PREFIX")+"fixture",metadata=unequal),
        fixture("matrix-wrong-body",source="matrix:fixture",body="fixture",message_id=literal(matrix,"EVENT_PREFIX")+"fixture"),
        fixture("matrix-without-prefix",source="matrix:fixture",body=literal(matrix,"BODY")),
        fixture("other-source",source="sms"),
    ]
    outputs=[]
    for case in cases:
        calls=[]
        def recording(conversation,message,*,user_id,store):
            assert user_id=="fixture-owner" and store is None
            assert message["conversation_id"]==conversation["id"]
            calls.append(message["message_id"])
            m=case["metadata"]
            if m is None or message["source"]!=conversation["source"]:
                return None
            return project(conversation,message,{"complete":m["complete"]},
                           {"caller":m["caller_transcript"],"assistant":m["assistant_transcript"]},
                           m["rate"],{"caller":m["caller_frames"],"assistant":m["assistant_frames"]})
        enrich=pure_enrich(tree,{"EVENT_PREFIX":literal(matrix,"EVENT_PREFIX"),
                                 "BODY":literal(matrix,"BODY"),"recording":recording})
        conv=copy.deepcopy(case["conversation"])
        conv["messages"]=[copy.deepcopy(case["message"])]
        result=enrich(conv,user_id="fixture-owner",store=None)["messages"][0]
        if case["metadata"] is not None:
            assert len(calls)==1 and "call_audio" in result
        expected=result.pop("call_audio",None)
        assert result==case["message"]
        outputs.append({**case,"expected":expected})
    OUT.write_text(json.dumps(outputs,ensure_ascii=False,indent=2)+"\n")
    print(f"{len(outputs)} synthetic Python pure-enrichment metadata fixtures")

if __name__=="__main__":
    run()
