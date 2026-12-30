"""Exact old canonical durable claim decode, synthetic supplied strings only."""
import ast
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/phone_archive_claim.json"
CALL = "01234567-89ab-cdef-0123-456789abcdef"


def test_native_canonical_claim_decode_reference():
    tree=ast.parse((ROOT/"src/universal_userio/agentcall_archive_ownership.py").read_text())
    fields=next(node for node in tree.body if isinstance(node,ast.Assign)
                and any(isinstance(t,ast.Name) and t.id=="FIELDS" for t in node.targets))
    decode=next(node for node in tree.body if isinstance(node,ast.FunctionDef) and node.name=="decode")
    env={"json":json,"re":re,"FIELDS":ast.literal_eval(fields.value)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[decode],type_ignores=[])),
                 "<old canonical claim decoder>","exec"),env)
    for case in json.loads(FIXTURE.read_text()):
        try:
            actual=env["decode"](case["raw"],CALL)
            # New caller has already verified scope; global claim lookup is
            # intentionally excluded from this reference and implementation.
            got=(actual["user_id"],actual["account_ref"],actual["peer_ref"])==(
                case["owner"],case["account"],case["peer"])
        except (ValueError,TypeError,KeyError):
            got=False
        assert got==case["expected"],case["name"]


if __name__=="__main__":
    test_native_canonical_claim_decode_reference()
    print("phone archive canonical claim decoder reference PASS")
