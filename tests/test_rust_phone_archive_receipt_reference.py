"""Exact old v1 receipt predicate on supplied fictional, unique typed fields."""
import ast
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/phone_archive_receipt.json"
CALL = "01234567-89ab-cdef-0123-456789abcdef"


def old_predicate():
    tree = ast.parse((ROOT / "src/universal_userio/call_audio.py").read_text())
    fn = next(node for node in tree.body
              if isinstance(node, ast.FunctionDef) and node.name == "_owned_archive_receipt")
    # Keep only the actual post-decode host/fingerprint validation and v1 final
    # predicate. No lookup, paths, receipt reading or legacy no-claim branch.
    pre = next(node for node in fn.body if isinstance(node, ast.If)
               and "recording_host()" in ast.unparse(node.test))
    final = fn.body[-1]
    assert isinstance(final, ast.Return)
    code = "def check(receipt,binding,conversation,message,user_id,call_id):\n"
    code += "".join("    "+line+"\n" for node in (pre,final) for line in ast.unparse(node).splitlines())
    env = {"re":re,"recording_host":lambda:"fixture-host"}
    exec(compile(code,"<old v1 receipt validation>","exec"),env)
    return env["check"]


def test_native_v1_receipt_correlation_reference():
    check = old_predicate()
    conversation = {"source":"phone","account_ref":"fixture-account","peer_id":"fixture-peer"}
    for case in json.loads(FIXTURE.read_text()):
        assert check(case["receipt"],case["claim"],conversation,case["message"],
                     "fixture-owner",CALL)==case["expected"],case["name"]


if __name__ == "__main__":
    test_native_v1_receipt_correlation_reference()
    print("phone archive receipt legacy v1 predicate PASS")
