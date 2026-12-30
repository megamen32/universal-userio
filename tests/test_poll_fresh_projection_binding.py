"""Synthetic source-path fixture for the actual fresh admitted history entry.
No provider, real messages, persistent DB, account registry or auth effects.
"""
import ast
import json
import math
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
POLL = {"question": " Какой сезон? ", "options": [
    {"text": "zero", "votes": 0}, {"text": "未知", "votes": None}],
    "total_voters": None}
SOURCE = {"account_ref": "telegram:fixture-account", "conversation_id": "fixture-room",
          "peer_id": "fixture-peer", "channel": "telegram", "message_id": "fixture:77",
          "provider_message_id": "77"}
CONV = {"id": SOURCE["conversation_id"], "peer_id": SOURCE["peer_id"],
        "source": "telegram", "account_ref": SOURCE["account_ref"],
        "conversation_kind": "direct"}
OWNER = "fixture-owner"
RECEIPT_TIME = 1700000088.125


def load_entry(clock):
    # Execute exact repository function bodies and the real correlated binding
    # without importing app startup, credentials, or transport dependencies.
    root = ROOT / "src/universal_userio"
    binding = {}
    exec(compile(ast.parse((root / "rust_core_binding.py").read_text()), "binding", "exec"), binding)
    env = {**binding, "json": json, "math": math, "time": SimpleNamespace(time=clock),
           "ConnectorError": type("ConnectorError", (ValueError,), {}),
           "inbox_message_from_envelope": lambda value, **kw: value}
    tree = ast.parse((root / "connector_live_history.py").read_text())
    functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)]
    exec(compile(ast.Module(body=functions, type_ignores=[]), "history", "exec"), env)
    return env["refresh_history"]


def run_page(*, selected=True, alter=None, reply=None):
    events = []
    calls = []
    imported = []
    row = {"source": {**SOURCE, "direction": "incoming"}, "author": {"id": "fixture-author"},
           "text": "fixture text", "media": [], "at": 1700000077, "edited_at": 0, "poll": POLL}
    if alter:
        alter(row)
    page = {"messages": [row], "next_cursor": "", "partial": True,
            "more_stored": False, "page_limit": 1}

    def evaluate(raw):
        request = json.loads(raw)
        op, payload = request["operation"], request["input"]
        calls.append((op,payload))
        if op == "history.validate_refresh_identities":
            result = {"valid": True}
        else:
            assert op == "history.project_poll_observation"
            events.append("project_poll")
            result = {"poll": payload["item"]["poll"]} if reply is None else reply
        return json.dumps({"version":1,"request_id":request["request_id"],
                           "ok":True,"result":result}).encode()

    def clock():
        events.append("receipt")
        return RECEIPT_TIME

    def execute(owner, account, op, args):
        assert (owner,account,op)==(OWNER,SOURCE["account_ref"],"history.refresh")
        events.append("provider_receipt")
        return page

    def project(conv, item):
        assert conv == CONV and item["message_id"] == SOURCE["message_id"]
        events.append("canonical_projection")
        return {"source": {**SOURCE}}

    store = SimpleNamespace(_core_read_evaluator=evaluate if selected else None,
                            message=lambda *a, **k: None,
                            ingest_history_page=lambda values, **k: imported.extend(values))
    api = SimpleNamespace(user=OWNER, store=store, _project=project)
    refresh = load_entry(clock)
    try:
        result = refresh(api, SimpleNamespace(execute=execute), SOURCE["account_ref"],
                         CONV, 1, "")
        failure = None
    except ValueError as exc:
        result, failure = None, str(exc)
    return result, failure, events, calls, imported, row


def test_selected_fresh_poll_uses_real_receipt_and_canonical_coordinates():
    result, failure, events, calls, imported, row = run_page()
    assert failure is None
    assert result["messages"][0]["poll"] == POLL
    assert events == ["provider_receipt", "receipt", "canonical_projection", "project_poll"]
    op, payload = calls[-1]
    assert op == "history.project_poll_observation"
    assert payload == {"scope": {"user_id": OWNER, **SOURCE},
                       "observed_at": RECEIPT_TIME,
                       "item": {"source": SOURCE, "at": row["at"], "poll": POLL}}
    assert len(imported) == 1 and "poll" not in imported[0]
    assert result["provider_read_acknowledged"] is False


@pytest.mark.parametrize("reply", [{"poll": None}, {"poll": POLL, "unexpected": True},
                                    {"poll": {**POLL,"total_voters": 9}}])
def test_bad_native_result_refuses_whole_page_before_passive_import(reply):
    result, failure, events, calls, imported, _ = run_page(reply=reply)
    assert result is None and failure == "invalid_provider_history"
    assert calls[-1][0] == "history.project_poll_observation"
    assert not imported


def test_python_rollback_keeps_existing_fresh_payload_without_new_evaluator():
    result, failure, _, calls, imported, _ = run_page(selected=False)
    assert failure is None and result["messages"][0]["poll"] == POLL
    assert not calls and len(imported) == 1


def test_foreign_account_never_reaches_poll_projection():
    result, failure, _, calls, imported, _ = run_page(
        alter=lambda row: row["source"].update(account_ref="foreign-account"))
    assert result is None and failure == "invalid_provider_history"
    assert [op for op, _ in calls] == ["history.validate_refresh_identities"]
    assert not imported


def test_missing_poll_is_not_a_zero_observation():
    result, failure, _, calls, imported, _ = run_page(alter=lambda row: row.pop("poll"))
    assert failure is None and "poll" not in result["messages"][0]
    assert [op for op, _ in calls] == ["history.validate_refresh_identities"]
    assert len(imported) == 1
