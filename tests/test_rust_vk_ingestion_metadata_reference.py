"""Actual legacy VK metadata expressions, no body/attachment/provider work."""
import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/vk_ingestion_metadata.json"


def legacy(fields=("direction", "provider_read", "conversation_kind")):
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
                 # InboxMessage's legacy sender_name default is the empty
                 # string, which the community constructor leaves implicit.
                 "InboxMessage":lambda **kwargs:{k:kwargs.get(k,"") for k in fields}}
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


ENVELOPE_FIXTURE = ROOT / "rust/userio-core/tests/fixtures/vk_ingestion_envelope.json"


def envelope_reference():
    fields = ("sender", "sender_name", "received_at", "edited_at")
    functions = legacy(fields)
    cases = []
    ordinary = {"id": 10, "date": 100}
    vectors = [
        (111, {}), (111, {"from_id":111}), (111, {"from_id":7}),
        (111, {"from_id":"111"}), (111, {"from_id":"0111"}),
        (111, {"from_id":111.0}), (111, {"from_id":True}),
        (-42, {"from_id":-42}), (-42, {"from_id":"-42"}),
        (111, {"from_id":2**64-1}),
        (111, {"update_time":123}), (111, {"update_time":123.5}),
        (111, {"update_time":-3}), (111, {"update_time":-0.5}),
        (111, {"update_time":True}), (111, {"update_time":"123"}),
        (111, {"update_time":None}), (111, {"date":2**53+1,"update_time":2**64-1}),
        (111, {"id":True}), (111, {"date":100.0}),
        (111, {"date":0}), (111, {"date":"100"}),
    ]
    for mode in ("personal", "community"):
        for peer, changes in vectors:
            row = {**ordinary, **changes}
            args = {"account_id":"vk:fixture","peer_id":peer,"row":row,"title":"fixture label","reconciled":True}
            if mode == "community":
                args["group_id"] = 42
            result = functions[f"vk_{mode}_message"](**args)
            cases.append({"mode":mode,"peer_id":peer,"row":row,"title":"fixture label","expected":result})
    return cases


def test_exact_legacy_vk_envelope_metadata():
    assert envelope_reference() == json.loads(ENVELOPE_FIXTURE.read_text())
