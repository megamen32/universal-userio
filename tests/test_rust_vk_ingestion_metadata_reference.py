"""Actual legacy VK metadata expressions, no body/attachment/provider work."""
import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/vk_ingestion_metadata.json"


def legacy():
    tree = ast.parse((ROOT / "src/universal_userio/account_connections.py").read_text())
    functions = [n for n in tree.body if isinstance(n, ast.FunctionDef)
                 and n.name in {"vk_personal_message", "vk_community_message"}]
    class NoAttachmentImport(ast.NodeTransformer):
        def visit_ImportFrom(self, node):
            assert node.module == "channels.vk_personal"
            return None
    functions = [NoAttachmentImport().visit(n) for n in functions]
    # The body already has an independent native projection. Our reference
    # supplies a fictional presence sentinel and captures only metadata.
    namespace = {"_vk_message_text":lambda *_:"fixture-present",
                 "vk_native_attachments":lambda *_:[],
                 "InboxMessage":lambda **kwargs:{k:kwargs[k] for k in ("direction","provider_read","conversation_kind")}}
    future = ast.ImportFrom(module="__future__",names=[ast.alias(name="annotations")],level=0)
    code=ast.fix_missing_locations(ast.Module(body=[future,*functions],type_ignores=[]))
    exec(compile(code,"<legacy>","exec"),namespace)
    return namespace


def reference():
    functions=legacy()
    cases=[]
    ordinary={"id":10,"date":100}
    vectors=[
        (111,"user",{},10),(111,"user",{},9),(111,"group",{},10),
        (111,"",{},True),(111,"",{},10.0),(111,"chat",{},None),
        (2_000_000_000,"user",{},12),(2_000_000_000,"group",{},12),
        (2_000_000_000,"",{},12),(1_999_999_999,"",{},12),
        (111,"user",{"out":True},10),(111,"user",{"out":1.0},10),
        (111,"user",{"out":"1"},10),(111,"user",{"from_id":-42},10),
        (111,"user",{"from_id":-42.0},10),(111,"user",{"from_id":"-42"},10),
        (111,"user",{"id":True},10),(111,"user",{"id":1.0},10),
        (111,"user",{"id":"10"},10),(111,"user",{"id":0},10),
        (111,"user",{"date":False},10),(111,"user",{"date":1.0},10),
        (111,"user",{"date":-1},10),(111,"user",{"date":None},10),
        (111,"user",{"id":2**64-1},2**64-1),
    ]
    for mode in ("personal","community"):
        for peer,kind,changes,watermark in vectors:
            row={**ordinary,**changes}
            args={"account_id":"vk:fixture","peer_id":peer,"row":row,"peer_type":kind,"reconciled":True,"in_read":watermark}
            if mode=="community":
                args["group_id"]=42
            result=functions[f"vk_{mode}_message"](**args)
            cases.append({"mode":mode,"group_id":42,"peer_id":peer,"peer_type":kind,
                          "row":row,"in_read":watermark,"expected":result})
    return cases


def test_exact_legacy_vk_ingestion_metadata():
    assert reference() == json.loads(FIXTURE.read_text())
