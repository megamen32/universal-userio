"""Exact old _recording manifest rules, synthetic metadata only."""
import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/phone_archive_manifest.json"
CALL = "01234567-89ab-cdef-0123-456789abcdef"


def old_manifest():
    tree = ast.parse((ROOT / "src/universal_userio/call_audio.py").read_text())
    rates = next(node for node in tree.body if isinstance(node, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == "_WAV_RATES" for t in node.targets))
    recording = next(node for node in tree.body
                     if isinstance(node, ast.FunctionDef) and node.name == "_recording")
    body = next(node.body for node in recording.body if isinstance(node, ast.Try))
    start = next(i for i, node in enumerate(body)
                 if isinstance(node, ast.Assign) and ast.unparse(node.targets[0]) == "data")
    rate = next(i for i, node in enumerate(body)
                if isinstance(node, ast.Assign) and ast.unparse(node.targets[0]) == "rate")
    selected = body[start+1:rate+2]
    selected = [node for node in selected if not (
        isinstance(node, ast.Assign) and ast.unparse(node.targets[0]) in {"tracks","frames"})]
    final = next(node.value for node in ast.walk(recording)
                 if isinstance(node, ast.Return) and isinstance(node.value, ast.Dict)
                 and any(isinstance(k, ast.Constant) and k.value == "complete" for k in node.value.keys))
    complete = next(v for k,v in zip(final.keys, final.values) if k.value == "complete")
    assert isinstance(complete, ast.BoolOp) and isinstance(complete.op, ast.And)
    code = "def check(data, call_id, conversation):\n"
    code += "".join("    "+line+"\n" for node in selected for line in ast.unparse(node).splitlines())
    code += "    return {'sample_rate':rate,'manifest_complete':"+ast.unparse(complete.values[0])+"}\n"
    env = {"_WAV_RATES":ast.literal_eval(rates.value)}
    exec(compile(code,"<old manifest validation>","exec"),env)
    return env["check"]


def test_native_manifest_facts_reference():
    check = old_manifest()
    conversation = {"account_ref":"fixture-account","peer_id":"fixture-peer"}
    for case in json.loads(FIXTURE.read_text()):
        assert check(case["manifest"],CALL,conversation)==case["expected"],case["name"]


if __name__ == "__main__":
    test_native_manifest_facts_reference()
    print("phone archive manifest legacy reference PASS")
