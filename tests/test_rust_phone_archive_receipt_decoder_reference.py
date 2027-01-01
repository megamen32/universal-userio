"""Old duplicate-key parser and actual v1 predicate, synthetic bytes only."""
import ast
import json
from pathlib import Path
from test_rust_phone_archive_receipt_reference import old_predicate, CALL

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/phone_archive_receipt_decode.json"


def test_native_unique_receipt_decode_reference():
    tree = ast.parse((ROOT / "src/universal_userio/call_audio.py").read_text())
    unique = next(node for node in tree.body
                  if isinstance(node, ast.FunctionDef) and node.name == "_unique_pairs")
    env = {}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[unique],type_ignores=[])),
                 "<old unique receipt keys>", "exec"),env)
    check = old_predicate()
    conversation = {"source":"phone","account_ref":"fixture-account","peer_id":"fixture-peer"}
    message = {"message_id":"agentcall-archive-"+CALL,"direction":"system","body":"Звонок завершён"}
    binding = {"schema":"phone-archive-v1","user_id":"fixture-owner","account_ref":"fixture-account",
               "peer_ref":"fixture-peer","call_id":CALL,"fingerprint":"a"*64}
    for case in json.loads(FIXTURE.read_text()):
        raw=case["raw"].encode()
        try:
            assert 0<len(raw)<=8192
            receipt=json.loads(raw,object_pairs_hook=env["_unique_pairs"])
            got=check(receipt,binding,conversation,message,"fixture-owner",CALL)
        except (ValueError,TypeError,KeyError,AttributeError,AssertionError):
            got=False
        assert got==case["expected"],case["name"]


if __name__ == "__main__":
    test_native_unique_receipt_decode_reference()
    print("phone archive receipt unique decoder reference PASS")
