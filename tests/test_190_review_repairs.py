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


def fill(tmp_path, messages):
    from universal_userio.contracts import InboxMessage

    store = SQLiteUserIOStore(tmp_path / "fill.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    for index, (chat, body, at) in enumerate(messages):
        service.receive(InboxMessage("sms", f"m-{index}", chat, body, at), route_id="sms")
    return store


def test_short_word_typo_is_found_behind_the_first_page(tmp_path):
    from universal_userio.search import FUZZY_PAGE, search_conversations

    newer = FUZZY_PAGE * 2 + 10
    store = fill(tmp_path, [("target", "arxhi", 1.0)] + [("noise", "word", 2.0 + n) for n in range(newer)])
    rows = search_conversations(store, "archi", match_type="fuzzy", limit=10)
    assert [row["sender"] for row in rows] == ["target"]


def test_short_word_search_reads_no_page_after_its_time(tmp_path, monkeypatch):
    from types import SimpleNamespace

    from universal_userio import search

    store = fill(tmp_path, [("noise", "word", 1.0 + n) for n in range(search.FUZZY_PAGE * 6)])
    clock, pages, read = [0.0], [], search._rows_until

    def slow_page(deadline, db, sql, values):
        rows = read(deadline, db, sql, values)
        pages.append(len(rows))
        clock[0] += 0.9
        return rows

    monkeypatch.setattr(search, "time", SimpleNamespace(monotonic=lambda: clock[0], time=lambda: clock[0]))
    monkeypatch.setattr(search, "_rows_until", slow_page)
    assert search.search_conversations(store, "zzzz", match_type="fuzzy", limit=10) == []
    # The contacts and two pages use up the two seconds; the rest of the history is left alone.
    assert pages[1:] == [search.FUZZY_PAGE] * 2


def test_ranking_stops_inside_a_page_and_keeps_its_hits():
    from universal_userio.search import FUZZY_CLOCK_ROWS, _rank_page

    rows = [{"conversation_id": str(n), "kind": "message", "text": "x", "received_at": 1.0, "updated_at": 1.0}
            for n in range(FUZZY_CLOCK_ROWS * 3)]
    ticks = iter([False, True])
    found = {}
    assert _rank_page(rows, found, {"0"}, score=lambda _text: 1, expired=lambda: next(ticks)) is False
    assert len(found) == FUZZY_CLOCK_ROWS - 1


def test_pages_of_one_show_the_same_order_as_one_page_of_two(tmp_path):
    from universal_userio.search import search_conversations

    store = fill(tmp_path, [("needle-a", "needle", 1.0), ("needle-b", "needle", 2.0)])
    with store._lock:
        store._connection.execute("UPDATE messages SET received_at=9000 WHERE message_id='m-0'")
        store._connection.execute("UPDATE conversations SET updated_at=10 WHERE sender='needle-a'")
        store._connection.execute("UPDATE conversations SET updated_at=20 WHERE sender='needle-b'")
    both = [row["sender"] for row in search_conversations(store, "needle", match_type="exact", limit=2)]
    single = [row["sender"] for offset in (0, 1)
              for row in search_conversations(store, "needle", match_type="exact", limit=1, offset=offset)]
    assert len(both) == 2
    assert single == both


def test_waiting_question_call_ends_undialled_after_a_start_without_store_generation(tmp_path, monkeypatch):
    import threading
    import time

    from universal_userio import question_phone_gateway as gateway
    from universal_userio.question_call_core import PROTOCOL, Config
    from universal_userio.question_phone_route import QuestionCallRoute
    from universal_userio.voice_runtime import voice_runtime_plan

    dialled = []

    class Phone:
        def ready(self):
            return True

        def originate(self, spec):
            dialled.append(spec)
            return {"outcome": "no_answer"}

    config = Config(enabled=True, account_ref="phone:fixture", target_ref="agentcall.configured_owner",
                    actor="fixture-owner", store_generation="gen-1")
    database = str(tmp_path / "calls.sqlite3")
    QuestionCallRoute(database, Phone(), config).admit({
        "protocol": PROTOCOL, "request_id": "req", "attempt_id": "att", "not_after": time.time() + 600,
        "question": "Deploy?", "choices": [{"value": "yes", "label": "да"}, {"value": "no", "label": "нет"}],
        "store_generation": "gen-1",
        "expected_binding": {"actor_id": config.actor, "account_ref": config.account_ref,
                             "target_ref": config.target_ref}})
    env = {"USERIO_QUESTION_PHONE_ENABLED": "1", "USERIO_QUESTION_PHONE_ACCOUNT": config.account_ref,
           "USERIO_QUESTION_PHONE_TARGET_REF": config.target_ref, "USERIO_QUESTION_PHONE_ACTOR": config.actor,
           "USERIO_QUESTION_PHONE_DB": database}
    plan = voice_runtime_plan(env)
    assert (plan.question_phone, plan.question_phone_drain) == (False, True)

    class Service:
        _manual_send_lock = threading.Lock()

    service, done = Service(), threading.Event()
    close = QuestionCallRoute.close_unservable
    monkeypatch.setattr(gateway, "GatewayAdapter", lambda _path: Phone())
    monkeypatch.setattr(QuestionCallRoute, "close_unservable",
                        lambda route: (close(route), done.set()))
    gateway.install(service, env)
    assert done.wait(10)
    row = service._question_phone_route.store.get("att")
    assert (row["status"], row["reason"]) == ("not_dialled", "store_generation_changed")
    assert dialled == []
