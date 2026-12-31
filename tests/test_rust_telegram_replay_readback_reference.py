"""Execute only the legacy terminal readback tail with fabricated metadata."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_replay_readback.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/inbound_connector.py").read_text())
    fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "_ingest_locked")
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                 and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "stored")
    # Compile unchanged terminal statements, excluding any receive/DB operation.
    tail = ast.Module(body=fn.body[start:], type_ignores=[])
    tail.body[-1] = ast.Assign(targets=[ast.Name(id="outcome", ctx=ast.Store())],
                              value=tail.body[-1].value)
    code = compile(ast.fix_missing_locations(tail), "<legacy tail>", "exec")
    equal = dict.fromkeys(("conversation", "direction", "sender", "body"), "equal")
    def row(facts):
        if facts is None:
            return None
        return {"conversation_id": "returned" if facts["conversation"] == "equal" else "other",
                "direction": "incoming" if facts["direction"] == "equal" else "outgoing",
                "sender": "fictional" if facts["sender"] == "equal" else "different",
                "body": "fictional-body" if facts["body"] == "equal" else "other-body"}
    cases = []
    for canonical in [None, equal] + [{**equal, f: "different"} for f in equal]:
        for prior in ("absent", "same", "other"):
            for fallback in [None, equal] + [{**equal, f: "different"} for f in equal]:
                for expected in (None, "equal", "different"):
                    calls = []
                    def message(mid, **_):
                        calls.append(mid)
                        return row(canonical if mid == "canonical" else fallback)
                    ns = dict(service=SimpleNamespace(_store=SimpleNamespace(message=message)),
                              message=SimpleNamespace(message_id="canonical", source="telegram",
                                                      body="fictional-body", sender="fictional"),
                              user="fictional-owner", account="fictional-account",
                              direction="incoming", conversation_id="returned", accepted=False,
                              cid=None if expected is None else
                              ("returned" if expected == "equal" else "other"),
                              prior=None if prior == "absent" else
                              {"conversation_id": "returned" if prior == "same" else "other",
                               "message_id": "prior"})
                    refused = False
                    try:
                        exec(code, ns)
                    except PermissionError as err:
                        assert str(err) == "inbound_scope_denied"
                        refused = True
                    assert calls == (["canonical", "prior"] if canonical is None and prior == "same"
                                     else ["canonical"])
                    cases.append(dict(canonical=canonical, prior=prior, fallback=fallback,
                                      expected_conversation=expected, refused=refused))
    return cases


def test_exact_legacy_terminal_replay_reference():
    assert reference() == json.loads(FIXTURE.read_text())
