import json

import pytest

from universal_userio.mcp_compaction import COMPACTION_NOTE, compact_tool_result
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def rows(*items):
    return {"ok": True, "results": list(items)}


@pytest.mark.parametrize(("payload", "expected"), [
    # empty goes, false and zero stay
    (rows({"id": "a", "x": None, "y": "", "z": [], "seen": False, "n": 0}), rows({"id": "a", "seen": False, "n": 0})),
    (rows({"id": "a", "author": {"name": "Ann", "role": ""}}), rows({"id": "a", "author": {"name": "Ann"}})),
    # an unknown id is kept: it may say who wrote or what is answered
    (rows({"id": "a", "reply_to_provider_message_id": "7"}), rows({"id": "a", "reply_to_provider_message_id": "7"})),
    # one or two rows keep their fields
    (rows({"id": "a", "source": "sms"}, {"id": "b", "source": "sms"}), rows({"id": "a", "source": "sms"}, {"id": "b", "source": "sms"})),
    # the same value in every row stands once, ids stay in the rows
    ({"ok": True, "m": [{"message_id": i, "conversation_id": "c", "source": "sms"} for i in "123"]},
     {"ok": True, "m": [{"message_id": i, "conversation_id": "c"} for i in "123"], "m_common": {"source": "sms"}}),
    # missing in one row: not common
    (rows({"id": "1", "s": "x"}, {"id": "2", "s": "x"}, {"id": "3", "s": None}),
     rows({"id": "1", "s": "x"}, {"id": "2", "s": "x"}, {"id": "3"})),
    # true is not 1
    (rows({"id": "1", "s": True}, {"id": "2", "s": 1}, {"id": "3", "s": 1}),
     rows({"id": "1", "s": True}, {"id": "2", "s": 1}, {"id": "3", "s": 1})),
    # the same text twice
    (rows({"id": "a", "preview": "hi", "match_body": "hi"}), rows({"id": "a", "preview": "hi"})),
    (rows({"id": "a", "preview": "hi", "match_body": "older"}), rows({"id": "a", "preview": "hi", "match_body": "older"})),
    ({"ok": False, "rows": [{"x": None}]}, {"ok": False, "rows": [{"x": None}]}),
    ({"ok": True, "schema": "v1", "events": [{"x": None}]}, {"ok": True, "schema": "v1", "events": [{"x": None}]}),
    # beside the rows only what belongs to them; single objects keep their form
    ({"ok": True, "chat": {"id": "c", "name": "", "messages": [{"body": "a", "seen_at": None}]}},
     {"ok": True, "chat": {"id": "c", "name": "", "messages": [{"body": "a"}]}}),
])
def test_rows_are_shortened(payload, expected):
    before = json.dumps(payload)
    assert json.dumps(compact_tool_result("userio.x", payload)) == json.dumps(expected)
    assert json.dumps(payload) == before


def test_two_lists_keep_their_own_common_values():
    result = compact_tool_result("userio.x", {
        "a": [{"id": i, "source": "sms"} for i in "123"], "b": [{"id": i, "source": "max"} for i in "123"],
    })
    assert (result["a_common"], result["b_common"]) == ({"source": "sms"}, {"source": "max"})


def test_a_taken_name_is_never_overwritten():
    result = compact_tool_result("userio.x", {"a": [{"id": i, "s": 1} for i in "123"], "a_common": "own"})
    assert result == {"a": [{"id": i, "s": 1} for i in "123"], "a_common": "own"}


def test_chatgpt_search_form_is_untouched():
    payload = {"results": [{"id": "1", "title": "", "url": ""}]}
    assert compact_tool_result("search", payload) == payload


def _surface(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, object(), object())
    for index in range(5):
        service.receive(InboxMessage("telegram", f"m{index}", "peer", f"needle {index}", index + 1.0), route_id="telegram")
    return UserIOMcpSurface(store, service)


def _call(surface, name, arguments, **kwargs):
    answer = json_rpc_response(surface, {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                         "params": {"name": name, "arguments": arguments}}, **kwargs)["result"]
    assert json.loads(answer["content"][0]["text"]) == answer["structuredContent"]
    assert answer["isError"] is False
    return answer["structuredContent"]


def test_a_found_message_can_be_read_with_the_short_answer(tmp_path):
    surface = _surface(tmp_path)
    found = _call(surface, "userio.channels.search", {"query": "needle", "scope": "message"})
    assert found["results_common"]["source"] == "telegram"
    row = found["results"][0]
    message = _call(surface, "userio.channels.read", {"message_id": row["message_id"]})["message"]
    assert message["body"] == row["snippet"]
    chat = _call(surface, "userio.channels.read", {"chat_id": row["conversation_id"]})["chat"]
    assert [item["body"] for item in chat["messages"]] == [f"needle {index}" for index in range(5)]
    assert chat["messages_common"]["source"] == "telegram"


def test_the_web_page_gets_full_rows(tmp_path):
    chat = _call(_surface(tmp_path), "userio.channels.read", {"chat_id": _chat(tmp_path)}, compact=False)["chat"]
    assert "messages_common" not in chat
    assert all(item["source"] == "telegram" and item["seen_at"] is None for item in chat["messages"])


def _chat(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    return store._connection.execute("SELECT conversation_id FROM messages LIMIT 1").fetchone()[0]


def test_agents_are_told_what_common_means(tmp_path):
    answer = json_rpc_response(_surface(tmp_path), {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
    assert COMPACTION_NOTE in answer["result"]["instructions"]


def test_follow_up_ids_stay_in_each_row():
    result = compact_tool_result("userio.x", {
        "messages": [
            {
                "message_id": str(index),
                "conversation_id": "chat",
                "sender_id": "sender",
                "thread_id": "thread-" + str(index),
                "reply_to_id": "reply-" + str(index),
                "reply_to_provider_message_id": "provider-" + str(index),
                "source": "telegram",
            }
            for index in range(3)
        ],
    })
    rows_out = result["messages"]
    assert "messages_common" in result
    assert result["messages_common"] == {"source": "telegram"}
    for index, row in enumerate(rows_out):
        assert row["sender_id"] == "sender"
        assert row["thread_id"] == f"thread-{index}"
        assert row["reply_to_id"] == f"reply-{index}"
        assert row["reply_to_provider_message_id"] == f"provider-{index}"
        assert "sender_id" not in result["messages_common"]
        assert "thread_id" not in result["messages_common"]
        assert "reply_to_id" not in result["messages_common"]
        assert "reply_to_provider_message_id" not in result["messages_common"]
