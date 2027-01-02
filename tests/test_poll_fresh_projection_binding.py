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
    poll_tree = ast.parse((root / "poll_history_storage.py").read_text())
    helpers = [node for node in poll_tree.body if isinstance(node, ast.FunctionDef)
               and node.name in {"aggregate_wire_shape", "project_retained_poll"}]
    exec(compile(ast.Module(body=helpers,type_ignores=[]), "poll_helpers", "exec"), env)
    tree = ast.parse((root / "connector_live_history.py").read_text())
    functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)]
    exec(compile(ast.Module(body=functions, type_ignores=[]), "history", "exec"), env)
    return env["refresh_history"]


def run_page(*, selected=True, alter=None, reply=None, shape_reply=None, alter_page=None, header_reply=None):
    events = []
    calls = []
    imported = []
    row = {"source": {**SOURCE, "direction": "incoming"}, "author": {"id": "fixture-author"},
           "text": "fixture text", "media": [], "at": 1700000077, "edited_at": 0, "poll": POLL}
    if alter:
        alter(row)
    page = {"messages": [row], "next_cursor": "", "partial": True,
            "more_stored": False, "page_limit": 1}
    if alter_page:
        alter_page(page)

    def evaluate(raw):
        request = json.loads(raw)
        op, payload = request["operation"], request["input"]
        calls.append((op,payload))
        if op == "history.validate_refresh_header_shape":
            result = {"valid": (
                isinstance(payload["message_count"], int) and 0 <= payload["message_count"] <= payload["limit"]
                and isinstance(payload["cursor_chars"], int) and 0 <= payload["cursor_chars"] <= 1024
                and type(payload["partial"]) is bool and type(payload["more_stored"]) is bool
                and type(payload["page_limit"]) is int and 1 <= payload["page_limit"] <= payload["limit"]
                and payload["message_count"] <= payload["page_limit"])}
            if header_reply is not None:
                result = header_reply
        elif op == "history.validate_refresh_identities":
            result = {"valid": True}
        elif op == "history.validate_refresh_item_shape":
            result = {"valid": all(payload["source"].get(k) == v for k,v in payload["scope"].items())
                      and isinstance(payload["author_id_chars"], int) and 0 < payload["author_id_chars"] <= 512
                      and isinstance(payload["text_chars"], int) and payload["text_chars"] <= 1000000
                      and isinstance(payload["media_count"], int) and payload["media_count"] <= 100
                      and payload["source"]["direction"] in {"incoming","outgoing","system"}
                      and payload["reply_to_is_string"] is True and payload["thread_id_is_string"] is True
                      and isinstance(payload["at"], (int,float)) and payload["at"] > 0}
            if shape_reply is not None:
                result = shape_reply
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

    def ingest(values, **kwargs):
        imported.extend(values)
        return {observation[0]: {"poll": observation[4], "poll_observed_at": observation[3]}
                for observation in kwargs.get("poll_observations", ())}

    store = SimpleNamespace(_core_read_evaluator=evaluate if selected else None,
                            message=lambda *a, **k: None,
                            ingest_history_page=ingest)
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
    assert result["messages"][0]["poll_observed_at"] == RECEIPT_TIME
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
    assert [op for op, _ in calls] == ["history.validate_refresh_header_shape", "history.validate_refresh_identities"]
    assert not imported


def test_missing_poll_is_not_a_zero_observation():
    result, failure, _, calls, imported, _ = run_page(alter=lambda row: row.pop("poll"))
    assert failure is None and "poll" not in result["messages"][0]
    assert [op for op, _ in calls] == [
        "history.validate_refresh_header_shape", "history.validate_refresh_identities", "history.validate_refresh_item_shape"]
    assert len(imported) == 1


def test_selected_ordinary_telegram_shape_bridge_keeps_content_out_of_metadata_boundary():
    result, failure, _, calls, imported, row = run_page()
    assert failure is None and result["messages"][0]["poll"] == POLL and len(imported) == 1
    assert [op for op, _ in calls] == [
        "history.validate_refresh_header_shape", "history.validate_refresh_identities", "history.validate_refresh_item_shape",
        "history.project_poll_observation"]
    shape = calls[2][1]
    assert shape == {
        "scope": {k: SOURCE[k] for k in ("account_ref","conversation_id","peer_id","channel")},
        "source": {**SOURCE,"direction":"incoming"},
        "author_id_chars": len(row["author"]["id"]), "text_chars": len(row["text"]),
        "media_count": len(row["media"]), "reply_to_is_string": True,
        "thread_id_is_string": True, "at": row["at"],
    }
    assert row["text"] not in json.dumps(shape) and row["author"]["id"] not in json.dumps(shape)
    for reply in ({"valid":False}, {"valid":True,"unexpected":True}, {"valid":1}):
        result, failure, _, calls, imported, _ = run_page(shape_reply=reply)
        assert result is None and failure == "invalid_provider_history" and not imported
        assert calls[-1][0] == "history.validate_refresh_item_shape"

def test_selected_shape_refusal_and_missing_poll_remain_distinct():
    for alter in (lambda row: row.update(text=None),
                  lambda row: row["source"].update(direction="other"),
                  lambda row: row["source"].update(thread_id=None)):
        result, failure, _, calls, imported, _ = run_page(alter=alter)
        assert result is None and failure == "invalid_provider_history" and not imported
        assert calls[-1][0] == "history.validate_refresh_item_shape"
        legacy, legacy_failure, _, legacy_calls, legacy_imported, _ = run_page(selected=False,alter=alter)
        assert legacy is None and legacy_failure == failure and not legacy_calls and not legacy_imported
    foreign, foreign_failure, _, foreign_calls, foreign_imported, _ = run_page(
        alter=lambda row: row["source"].update(account_ref="foreign-account"),
        shape_reply={"valid": True})
    assert foreign is None and foreign_failure == "invalid_provider_history" and not foreign_imported
    assert [op for op,_ in foreign_calls] == ["history.validate_refresh_header_shape", "history.validate_refresh_identities"]
    result, failure, _, calls, imported, _ = run_page(alter=lambda row: row.pop("poll"))
    assert failure is None and "poll" not in result["messages"][0] and len(imported) == 1
    assert [op for op,_ in calls] == ["history.validate_refresh_header_shape", "history.validate_refresh_identities", "history.validate_refresh_item_shape"]

def test_selected_page_shape_checks_real_receipt_without_cursor_body_or_rows():
    result, failure, _, calls, imported, row = run_page(
        alter_page=lambda page: page.update(next_cursor="secret-fixture-cursor"))
    assert failure is None and len(imported) == 1
    assert result["next_cursor"] == "secret-fixture-cursor"
    assert calls[0] == ("history.validate_refresh_header_shape", {
        "limit": 1, "message_count": 1, "cursor_chars": 21,
        "partial": True, "more_stored": False, "page_limit": 1})
    assert "secret-fixture-cursor" not in json.dumps(calls[0])
    assert row["text"] not in json.dumps(calls[0])
    for reply in ({"valid": False}, {"valid": True, "extra": True}, {"valid": 1}):
        result, failure, _, calls, imported, _ = run_page(header_reply=reply)
        assert result is None and failure == "invalid_provider_history" and not imported
        assert [op for op, _ in calls] == ["history.validate_refresh_header_shape"]

@pytest.mark.parametrize("alter", [
    lambda page: page.update(page_limit=True),
    lambda page: page.update(page_limit=0),
    lambda page: page.update(next_cursor="x"*1025),
    lambda page: page.update(messages=None),
    lambda page: page.update(partial=1),
    lambda page: page.update(extra=True),
])
def test_selected_and_rollback_refuse_malformed_header_before_row_or_import(alter):
    for selected in (True, False):
        result, failure, events, calls, imported, _ = run_page(selected=selected, alter_page=alter)
        assert result is None and failure == "invalid_provider_history" and not imported
        assert "canonical_projection" not in events
        assert all(op == "history.validate_refresh_header_shape" for op, _ in calls)
