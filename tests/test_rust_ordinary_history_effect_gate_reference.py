"""Actual legacy detail enrichment gates, using fictional observed outcomes.

No real Messenger provider, audio lookup, download, ACK, or network access.
The legacy handler's existing predicate and call_audio.enrich execute
unchanged with controlled effect observers on a disposable SQLite store.
"""
import ast
import copy
import json
import os
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from urllib.parse import quote

from universal_userio import call_audio, http_api, messenger
from universal_userio.contracts import UserPrincipal
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
CASES = [FIXTURES / f"ordinary_history_effect_gate_{part}.json" for part in ("a", "b")]


def reference(*, hidden_chats=()):
    tree = ast.parse(Path(http_api.__file__).read_text())
    branch = next(node for node in ast.walk(tree) if isinstance(node, ast.If)
                  and ast.unparse(node.test) ==
                  "record and record.get('source') == 'telegram' and record.get('messages')")
    edit_block = compile(ast.Module(body=[branch], type_ignores=[]), "<actual legacy edit block>", "exec")
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            with store._connection:
                for file in ("ordinary_history_enrichment.sql", "ordinary_history_completion.sql",
                             "ordinary_history_effect_gate.sql"):
                    store._connection.executescript((FIXTURES / file).read_text())
            result = []
            for capability, support, raises, present in [
                (True, True, False, True),
                (False, True, False, False),
                (True, False, False, True),
                (True, True, True, False),
                (True, None, False, False),
            ]:
                principal = UserPrincipal("owner-a", "fixture-owner", "owner", hidden_chats=hidden_chats)
                adapter_calls = []
                class FictionalMessenger:
                    def __init__(self, selected_store, service, selected_principal):
                        assert selected_store is store and service._store is store
                        assert selected_principal is principal
                    def capabilities(self, account_ref):
                        assert account_ref == "telegram:fixture"
                        adapter_calls.append("capability")
                        if raises:
                            raise PermissionError("fictional refusal")
                        return {"operations": {"edit": {"allowed": capability}}}
                    def _provider(self, account_ref):
                        assert account_ref == "telegram:fixture"
                        adapter_calls.append("provider")
                        if support is None:
                            return object()
                        def supports(action, record):
                            assert action == "edit" and record["id"] == "tg%2Fdetail"
                            adapter_calls.append("support")
                            return support
                        return SimpleNamespace(supports_action=supports)

                record = store.conversation("history-alias", user_id="owner-a")
                initial = copy.deepcopy(record["messages"])
                audio_calls = []
                def observed_recording(conversation, message, *, user_id, store):
                    assert user_id == "owner-a" and store is selected_store
                    assert conversation["id"] == message["conversation_id"] == "tg%2Fdetail"
                    mid = message["message_id"]
                    audio_calls.append(mid)
                    if mid != "fixture-call" or not present:
                        return None
                    base = f"/v1/conversations/{quote(conversation['id'], safe='')}/call-audio/{quote(mid, safe='')}"
                    # Previously reviewed metadata projection shape, supplied
                    # here as the fictional actual recording outcome.
                    return {"complete": True, "duration": 1.0, "tracks": [
                        {"name": "caller", "label": "Собеседник", "url": base+"/caller",
                         "duration": 1.0, "transcript": "Fictional caller"},
                        {"name": "assistant", "label": "ИИ", "url": base+"/assistant",
                         "duration": 1.0, "transcript": "Fictional assistant"},
                    ]}
                selected_store = store
                with patch.object(messenger, "Messenger", FictionalMessenger), \
                     patch.object(call_audio, "recording", side_effect=observed_recording):
                    exec(edit_block, {"__package__": http_api.__package__, "record": record,
                                      "service": SimpleNamespace(_store=store), "principal": principal})
                    call_audio.enrich(record, user_id="owner-a", store=store)
                assert audio_calls == ["fixture-call", "fixture-no-audio"]
                assert adapter_calls == (["capability"] if raises else
                    ["capability", "provider"] if support is None else ["capability", "provider", "support"])
                allowed = not hidden_chats and capability and support is not False and not raises
                assert [m["message_id"] for m in record["messages"] if m["can_edit"]] == (["b"] if allowed else [])
                assert [m["message_id"] for m in record["messages"] if "call_audio" in m] == (["fixture-call"] if present else [])
                assert all({k:v for k,v in m.items() if k not in {"can_edit","call_audio"}} == before
                           for m,before in zip(record["messages"],initial))
                result.append({"allowed": allowed, "audio_present": present, "messages": record["messages"]})
            return result
        finally:
            store.close()


def test_actual_legacy_edit_and_audio_enrichment_receipts():
    assert reference() == [case for part in CASES for case in json.loads(part.read_text())]


def test_filtered_legacy_edit_predicate_never_advertises_edit():
    cases = reference(hidden_chats=("fictional-hidden-chat",))
    assert len(cases) == 5
    assert all(not case["allowed"] for case in cases)
    assert all(not message["can_edit"] for case in cases for message in case["messages"])


if __name__ == "__main__":
    cases = reference()
    for target, part in zip(CASES, (cases[:3], cases[3:])):
        target.write_text(json.dumps(part, ensure_ascii=False, indent=2) + "\n")
