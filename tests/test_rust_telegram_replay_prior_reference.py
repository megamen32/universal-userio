"""Execute the legacy pre-receive prior-selection slice on fabricated rows."""
import ast
import json
from dataclasses import dataclass, replace
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_replay_prior.json"


@dataclass(frozen=True)
class Message:
    message_id: str = "account|peer:1"
    source: str = "telegram"
    sender: str = "fictional-current"
    body: str = "fictional ordinary text"
    direction: str = "incoming"
    edited_at: float = 110.0


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/inbound_connector.py").read_text())
    fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "_ingest_locked")
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                 and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "prior")
    stop = next(i for i, n in enumerate(fn.body[start:], start) if isinstance(n, ast.Assign)
                and isinstance(n.targets[0], ast.Tuple))
    block = ast.Module(body=fn.body[start:stop], type_ignores=[])
    class ObserveReturn(ast.NodeTransformer):
        def visit_Return(self, node):
            # Record that exact legacy branch, not the actual receipt.
            return ast.Assign(targets=[ast.Name(id="newer", ctx=ast.Store())],
                              value=ast.Constant(value=True))
    block = ObserveReturn().visit(block)
    code = compile(ast.fix_missing_locations(block), "<legacy prior slice>", "exec")
    predicate = next(n for n in tree.body if isinstance(n, ast.FunctionDef)
                     and n.name == "_superseded_native_delivery")
    scope = {}
    exec(compile(ast.Module(body=[predicate], type_ignores=[]), "<legacy version>", "exec"), scope)

    def row(value, origin):
        if value is None:
            return None
        return dict(origin=origin, conversation_id="expected" if value["same"] else "other",
                    direction="incoming" if value["incoming"] else "outgoing",
                    received_at=100.0, edited_at=value["edit"], sender="fictional-stored")

    rows = [None] + [dict(same=same, incoming=incoming, edit=edit)
                     for same in (True, False) for incoming in (True, False)
                     for edit in (None, 110, 120)]
    cases = []
    for canonical in rows:
        for suffix in rows:
            for known in (True, False):
                calls = []
                def lookup(mid, **_):
                    calls.append(mid)
                    return row(canonical, "canonical") if mid == Message.message_id else row(suffix, "suffix")
                namespace = dict(scope, replace=replace, message=Message(), user="fictional",
                                 account="account", direction="incoming",
                                 cid="expected" if known else None,
                                 service=SimpleNamespace(_store=SimpleNamespace(message=lookup)),
                                 payload={"message": {"received_at": 100}},
                                 newer=False)
                try:
                    exec(code, namespace)
                except PermissionError as exc:
                    assert str(exc) == "inbound_scope_denied"
                    replay = "refused"
                else:
                    replay = "newer" if namespace["newer"] else (
                        "sender" if namespace["message"].sender == "fictional-stored" else "none")
                assert calls == ([Message.message_id, "peer:1"]
                                 if canonical is None and known else [Message.message_id])
                prior = namespace["prior"]
                cases.append(dict(canonical=canonical, suffix=suffix, known=known,
                                  origin=prior["origin"] if prior else None, replay=replay))
    return cases


def test_exact_legacy_prior_replay_order():
    assert reference() == json.loads(FIXTURE.read_text())
