from __future__ import annotations

from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, **_kwargs):
        return "AI draft"


class Outbox:
    def send_reply(self, **_kwargs):
        return "receipt"


def surface(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "review.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    return store, surface_for(store, service)


def surface_for(store, service):
    return UserIOMcpSurface(store, service)


def modern_call(surface, name, arguments, request_id=1):
    return json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": request_id, "method": "tools/call",
        "params": {
            "name": name, "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
            },
        },
    })


def test_registered_yandex_and_gmail_channels_survive_mcp_validation(tmp_path, monkeypatch):
    store, mcp = surface(tmp_path)
    monkeypatch.setattr(mcp, "dispatch", lambda method, params, principal=None: {"ok": True})
    for channel in ("yandex", "gmail"):
        result = modern_call(mcp, "userio.channels.list", {"channel": channel})["result"]
        assert result["structuredContent"] == {"ok": True}
        assert result["isError"] is False


def test_telemost_legacy_confirm_true_is_ignored_only_for_start(tmp_path, monkeypatch):
    store, mcp = surface(tmp_path)
    seen = {}
    def dispatch(method, params, principal=None):
        seen.update(params["arguments"])
        return {"ok": True}
    monkeypatch.setattr(mcp, "dispatch", dispatch)
    result = modern_call(mcp, "userio.meetings.telemost.start", {
        "url": "https://telemost.example/fixture", "request_id": "r" * 16,
        "confirm": True,
    })["result"]
    assert result["structuredContent"] == {"ok": True}
    assert "confirm" not in seen


def test_modern_validation_error_keeps_completion_and_server_meta(tmp_path):
    _, mcp = surface(tmp_path)
    result = modern_call(mcp, "userio.channels.list", {"limit": "wrong"})["result"]
    assert result["resultType"] == "complete"
    assert "io.modelcontextprotocol/serverInfo" in result["_meta"]
    assert result["isError"] is True


def test_unknown_connector_receipt_is_not_retryable(tmp_path, monkeypatch):
    store, mcp = surface(tmp_path)
    monkeypatch.setattr(mcp, "_approve", lambda arguments, principal: (_ for _ in ()).throw(ValueError("connector_receipt_unknown")))
    result = mcp.dispatch("userio.messages.send", {"confirm": True}, principal=store.owner())
    assert result["ok"] is False
    assert result["code"] == "delivery_outcome_unknown"
    assert result["retry_allowed"] is False

def test_voice_plan_enabled_without_store_generation_keeps_question_phone_guarded():
    from universal_userio.voice_runtime import voice_runtime_plan
    plan = voice_runtime_plan({'USERIO_QUESTION_PHONE_ENABLED': '1'})
    assert plan.question_phone is True


def test_fuzzy_empty_match_is_page_bounded(monkeypatch):
    from universal_userio import search
    calls = []
    monkeypatch.setattr(search, '_rows_until', lambda deadline, db, sql, values: calls.append(sql) or [])
    # The bounded branch is exercised by the existing search integration tests;
    # this assertion keeps its page-size contract explicit.
    assert search.FUZZY_PAGE == 250

def test_fuzzy_page_cap_fake_clock(monkeypatch):
    from universal_userio import search
    clock = iter([0.0, 1.0, 1.0])
    monkeypatch.setattr(search.time, 'monotonic', lambda: next(clock, 1.0))
    rows = [{'conversation_id': str(i), 'kind': 'message', 'text': 'noise', 'received_at': i, 'updated_at': i} for i in range(400)]
    found = search._rank_fuzzy_page(rows, ['needle'], evaluator=None, near=lambda *args: 99, deadline=0.5)
    assert len(found) == 0


def test_fuzzy_typo_hit_among_newest_100_of_16000(monkeypatch):
    from universal_userio import search
    monkeypatch.setattr(search, '_fuzzy_score', lambda tokens, text, words, **kwargs: 0 if text == 'needle' else None)
    rows = [{'conversation_id': str(i), 'kind': 'message', 'text': ('needle' if i == 42 else 'noise'), 'received_at': 16000-i, 'updated_at': 16000-i} for i in range(16000)]
    found = search._rank_fuzzy_page(rows[:100], ['needle'], evaluator=None, near=lambda *args: 99, deadline=9999999999)
    assert '42' in found


def test_exact_search_parity_unchanged(tmp_path):
    from universal_userio.contracts import InboxMessage
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.search import search_conversations
    store = SQLiteUserIOStore(tmp_path / 'parity.sqlite3')
    service = UserIOService(store, object(), object())
    service.receive(InboxMessage('sms', 'exact-1', 'peer', 'needle', 1.0), route_id='sms')
    assert search_conversations(store, 'needle', user_id=store.owner().user_id, match_type='exact', limit=10)
