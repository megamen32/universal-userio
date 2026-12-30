"""Exact legacy HTTP search body on an isolated synthetic, indexed-text store.

The owner/read/download decisions are fixture inputs, not authentication.
No real DB, provider, semantic worker, network, HTTP listener or credentials.
MCP is deliberately a different request/response contract.
"""
import json
import os
import sqlite3
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
from unittest.mock import patch

from universal_userio.search import PUBLIC_WEB_URL, search_messages
from universal_userio.search_surface import search_tool_response
from universal_userio.store import SQLiteUserIOStore

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"
CASES = FIXTURE / "search_private_http_envelope.json"
SQL = ("search_exact_composition.sql", "search_private_http_envelope.sql")


def fixture():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    # resolve_settings compares an already supplied owner fact. No login,
    # account creation or credential is needed in this synthetic reference.
    store.owner = lambda: SimpleNamespace(user_id="fixture-owner")
    for filename in SQL:
        store._connection.executescript((FIXTURE / filename).read_text())
    store._connection.execute("PRAGMA query_only=ON")
    return store


def reference(case):
    store = fixture()
    try:
        owner = case["owner"]
        assert store.capability_enabled("read", user_id=owner)
        assert not store.capability_enabled("download", user_id=owner)
        with patch.dict(os.environ, {}, clear=True):
            # Real functions of the legacy GET /v1/search message branch,
            # after its separately validated q/source/limit/scope parameters.
            found = search_messages(
                store, case["query"], source=case.get("source"),
                account_ref=case.get("account_ref"), limit=case["limit"],
                offset=case["offset"], conversation_ids=case.get("conversation_ids") or [],
                user_id=owner, match_type="exact", mode="text", base_url=PUBLIC_WEB_URL,
            )
            for entry in found["results"]:
                entry["analysis_policy"] = store.evaluate_workspace_chat(
                    conversation_id=str(entry["conversation_id"]), user_id=owner,
                )
        return {"results": found["results"], "scope": "message",
                "coverage": found["coverage"], "semantic": found["semantic"],
                "mode_used": found["mode_used"]}
    finally:
        store._connection.close()


def test_private_exact_http_envelope_reference():
    for case in json.loads(CASES.read_text()):
        assert reference(case) == case["expected"], case["name"]


def test_mcp_exact_is_a_different_contract():
    store = fixture()
    try:
        with patch.dict(os.environ, {}, clear=True):
            value = search_tool_response(store, {
                "query": "alpha beta", "scope": "message", "mode": "text",
                "match_type": "exact", "limit": 20,
            }, user_id="fixture-owner", source="telegram", ignored=["other"])
        assert value["ok"] is True
        assert value["offset"] == 0 and value["limit"] == 20
        assert value["next_offset"] == 1
        assert [row["conversation_id"] for row in value["results"]] == ["chat"]
        assert "analysis_policy" not in value["results"][0]
    finally:
        store._connection.close()

def test_legacy_stale_index_is_an_explicit_native_parity_boundary():
    value = reference({
        "owner": "fixture-owner", "query": "alpha", "source": "telegram",
        "limit": 20, "offset": 0,
    })
    # The legacy index still returns this edited row. Native live-row
    # revalidation deliberately omits it; the private envelope must not restore
    # it to match stale data or claim complete broad exact-search parity.
    assert "telegram:a|42:stale" in [row["message_id"] for row in value["results"]]
