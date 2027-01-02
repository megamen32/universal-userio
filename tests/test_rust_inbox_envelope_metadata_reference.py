"""Execute exact legacy structural metadata prefix, skipping body assignments."""
import ast
import json
import math
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/inbox_envelope_metadata.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/adapters.py").read_text())
    fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef)
              and n.name == "inbox_message_from_envelope")
    stop = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "raw_attachments")
    prefix = []
    for node in fn.body[:stop]:
        if (isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id == "body"):
            continue
        if isinstance(node, ast.If) and any(isinstance(n, ast.Assign)
             and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "body" for n in node.body):
            continue
        prefix.append(node)
    code = compile(ast.Module(body=prefix, type_ignores=[]), "<legacy metadata>", "exec")
    ordinary = {"schema": "universal.inbox.message.v1", "source": "telegram",
                "message_id": "fictional-id", "sender": "fictional-sender"}
    variants = [
        {}, {"schema": "bad"}, {"schema": None}, {"source": ""}, {"source": "unknown"},
        {"message_id": ""}, {"sender": None}, {"message_id": 0}, {"sender": False},
        {"sender": True, "message_id": -12}, {"sender_name": 7, "peer_id": True},
        {"message_id": "\u001c X \u001f","sender": "  y  ","sender_name":" label "},
        {"received_at": 200}, {"received_at": 0}, {"received_at": -1},
        {"received_at": None}, {"received_at": True}, {"received_at": "100"},
        {"received_at": 100.25}, {"provider_read": True}, {"provider_read": False},
        {"provider_read": None}, {"provider_read": 1}, {"provider_read": "false"},
        {"direction": " OUTGOING "}, {"direction": "SYSTEM"}, {"direction": ""},
        {"direction": None}, {"direction": False}, {"direction": 0}, {"direction": "   "},
        {"direction": "bad"}, {"conversation_kind": "   "}, {"conversation_kind": " DIRECT "},
        {"conversation_kind": "group"}, {"conversation_kind": "channel"},
        {"conversation_kind": "unknown"}, {"conversation_kind": "telegram_bot"},
        {"conversation_kind": "bad"}, {"peer_id": "я"*128}, {"peer_id": "я"*129},
        {"reconciliation": True}, {"reconciliation": False}, {"reconciliation": None},
        {"reconciliation": 0}, {"sender_is_bot": True}, {"sender_is_bot": None},
        {"sender_is_bot": "yes"}, {"edited_at": None}, {"edited_at": ""}, {"edited_at": 0},
        {"edited_at": 110.25}, {"edited_at": -1}, {"edited_at": True}, {"edited_at": "0"},
        {"received_at": 0, "provider_read": 1}, {"direction": "bad", "conversation_kind": "bad"},
        {"peer_id":"x"*129,"reconciliation":None}, {"edited_at":-1,"sender_is_bot":0},
        {"sender_name": [], "peer_id": {}},
    ] + [{"source": s} for s in (" MATRIX ", "whatsapp","vk","phone","sms","email",
        "gmail","chatgpt","max","yandex","dion","gmail:fictional","email:fictional",
        "matrix:fictional","chatgpt:fictional","matrix:","max:fictional")]
    fields = ("source","message_id","sender","sender_name","received_at","provider_read",
              "direction","conversation_kind","peer_id","reconciliation","sender_is_bot","edited_at")
    cases = []
    for variant in variants:
        payload = {**ordinary, **variant}
        for arrival in (100.25, 0.0):
            namespace = dict(payload=payload, received_at=arrival, math=math)
            try:
                exec(code, namespace)
            except ValueError as err:
                expected = {"error": str(err)}
            else:
                expected = {field: namespace[field] for field in fields}
                expected["received_at"] = float(expected["received_at"])
                expected["timestamp_origin"] = "supplied" if "received_at" in payload else "fallback"
            cases.append(dict(payload=payload, arrival=arrival, expected=expected))
    return cases


def test_exact_legacy_inbox_metadata_reference():
    assert reference() == json.loads(FIXTURE.read_text())
