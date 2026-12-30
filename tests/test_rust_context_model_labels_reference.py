"""Actual Python public model-label config with a synthetic known snapshot.

No environment read, credentials, network or model operation. Python has the
process config at request time; missing trusted native input has no oracle
label response and must never manufacture the Python defaults.
"""
import ast
import json
from pathlib import Path
import sys
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/context_model_labels.json"


def reference(case):
    if not case["snapshot"]:
        return None
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    helper, = [node for node in tree.body if isinstance(node, ast.FunctionDef)
               and node.name == "_context_preferences"]
    values = {}
    if case["text"] is not None:
        values["USERIO_AI_MODEL"] = case["text"]
    if case["image"] is not None:
        values["USERIO_AI_IMAGE_MODEL"] = case["image"]
    scope = {"os": SimpleNamespace(environ=values), "UserIOService": object}
    exec(compile(ast.Module(body=[helper], type_ignores=[]),
                 "<existing public model-label projection>", "exec"), scope)
    store = SimpleNamespace(context_settings=lambda *, user_id: {
        "message_count": 3,
        "models": {"text": "not-a-public-config-label", "image": "not-a-public-config-label"},
    })
    result = scope["_context_preferences"](SimpleNamespace(_store=store), "fixture-owner")
    assert result["message_count"] == 3
    return result["models"]


def test_exact_public_context_model_label_python_reference():
    for case in json.loads(FIXTURE.read_text()):
        assert reference(case) == case["expected"], case["name"]


if __name__ == "__main__":
    if sys.argv[1:] == ["--write-fixture"]:
        cases = json.loads(FIXTURE.read_text())
        for case in cases:
            case["expected"] = reference(case)
        FIXTURE.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    else:
        test_exact_public_context_model_label_python_reference()
        print("Public context model labels reference PASS")
