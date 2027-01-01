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


def combined_envelope_reference():
    cases = []
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    store.owner = lambda: SimpleNamespace(user_id="fixture-owner")
    try:
        for name in (SQL[0], SQL[1], "search_combined_final.sql"):
            store._connection.executescript((FIXTURE / name).read_text())
        store._connection.execute("UPDATE user_preferences SET value='1' WHERE user_id='fixture-owner' AND key='capability:download'")
        store._connection.execute("PRAGMA query_only=ON")
        assert store.capability_enabled("read", user_id="fixture-owner")
        assert store.capability_enabled("download", user_id="fixture-owner")
        with patch.dict(os.environ, {}, clear=True):
            for offset, expected in [(1, ["telegram:b|43:3"]), (3, ["telegram:a|42:1"]), (4, [])]:
                found = search_messages(store, "alpha beta", source="telegram", limit=1, offset=offset,
                    user_id="fixture-owner", match_type="exact", mode="text", base_url=PUBLIC_WEB_URL)
                mcp = search_tool_response(store, {"query":"alpha beta","scope":"message","mode":"text",
                    "match_type":"exact","limit":1,"offset":offset}, user_id="fixture-owner", source="telegram", ignored=[])
                assert [hit["message_id"] for hit in found["results"]] == expected
                assert mcp["results"] == found["results"]
                assert mcp["next_offset"] == offset + len(expected)
                assert set(mcp) == {"ok","scope","results","coverage","semantic","mode_used","offset","limit","next_offset"}
                assert {k:v for k,v in mcp["coverage"]["text"].items() if k != "age_seconds"} == {k:v for k,v in found["coverage"]["text"].items() if k != "age_seconds"}
                for hit in found["results"]:
                    hit["analysis_policy"] = store.evaluate_workspace_chat(conversation_id=hit["conversation_id"], user_id="fixture-owner")
                http = {"results":found["results"],"scope":"message","coverage":found["coverage"],
                        "semantic":found["semantic"],"mode_used":found["mode_used"]}
                assert all("analysis_policy" in hit for hit in http["results"])
                assert all("analysis_policy" not in hit for hit in mcp["results"])
                assert "next_offset" not in http
                # Actual independent observations may carry cache age; the
                # golden Rust fixture supplies fresh coverage, not cache age.
                http["coverage"]["text"].pop("age_seconds", None)
                mcp["coverage"]["text"].pop("age_seconds", None)
                cases.append({"offset":offset,"http":http,"mcp":mcp})
        return cases
    finally:
        store._connection.close()


def test_combined_legacy_http_and_mcp_synthetic_complete_page():
    assert combined_envelope_reference() == json.loads((FIXTURE / "search_combined_private_envelopes.json").read_text())


def test_combined_http_source_requires_actual_complete_bound_page_and_coverage():
    source = (FIXTURE.parent.parent / "src/search_combined_final.rs").read_text()
    body = source[source.index("fn compose_private_combined_http"):]
    assert "page.matches(self, fact)" in body
    assert "CombinedPageOutcome::Complete" in body
    assert "SearchDownloadCapability::Enabled" in body
    assert "prepare_exact_search" in body
    assert "project_search_coverage" in body
    assert "finish_exact_http_envelope" in body
    assert "complete_private_combined_exact_page(fact)" in body
    assert "current_results != results" in body


def mcp_request_reference(arguments):
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    from universal_userio.search_surface import normalize_search_arguments
    try:
        ignored = sorted(UserIOToolDispatcher._ignored_chats(arguments))
        source = UserIOToolDispatcher._optional(arguments, "channel")
        options = normalize_search_arguments(arguments)
        text = str(arguments.get("query") or arguments.get("search") or "").strip()
        if not (text or options["conversation_id"] or options["message_id"]):
            raise ValueError("search requires query, conversation_id or message_id")
        return {"source":source,"ignored":ignored,"text":text,**options}
    except ValueError as error:
        return {"error":str(error)}


def test_mcp_request_parsing_reference_and_private_boundary():
    for case in json.loads((FIXTURE / "search_mcp_private_request.json").read_text()):
        assert mcp_request_reference(case["args"]) == case["expected"]
    source = (FIXTURE.parent.parent / "src/search_combined_mcp_request.rs").read_text()
    assert "userio.channels.search" in source
    assert "fn parse_mcp_request" in source
    assert "fn matches_combined_fact" in source
    assert "AdmittedOwner::from_admission" not in source.split("#[cfg(test)]",1)[0]
    assert "fn compose_fixture_mcp" in (FIXTURE.parent.parent / "src/search_combined_mcp_request_tests.rs").read_text()
    assert "fn compose_fixture_mcp" not in source


def test_actual_ignored_chat_filter_occurs_after_global_page():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    store.owner = lambda: SimpleNamespace(user_id="fixture-owner")
    try:
        for name in (SQL[0], SQL[1], "search_combined_final.sql"):
            store._connection.executescript((FIXTURE / name).read_text())
        store._connection.execute("UPDATE user_preferences SET value='1' WHERE user_id='fixture-owner' AND key='capability:download'")
        store._connection.execute("PRAGMA query_only=ON")
        with patch.dict(os.environ, {}, clear=True):
            args = {"query":"alpha beta","scope":"message","mode":"text","match_type":"exact","limit":1,"offset":3}
            result = search_tool_response(store,args,user_id="fixture-owner",source="telegram",ignored=["chat"])
            assert result["results"] == []
            assert result["next_offset"] == 3
            expected = next(row["mcp"] for row in json.loads((FIXTURE / "search_combined_private_envelopes.json").read_text()) if row["offset"] == 3)
            expected["results"] = []
            expected["next_offset"] = 3
            result["coverage"]["text"].pop("age_seconds", None)
            assert result == expected
            # At offset 1 the unblocked row survives with its original ordering.
            args["offset"] = 1
            result = search_tool_response(store,args,user_id="fixture-owner",source="telegram",ignored=["chat"])
            assert [hit["message_id"] for hit in result["results"]] == ["telegram:b|43:3"]
            assert result["next_offset"] == 2
    finally:
        store._connection.close()


def observed_mcp_dispatch(request, *, read_only=False, meeting=False, messenger=False, service=False, read=True):
    # Actual legacy transport and dispatch, fictional verified principal and
    # read-capability observation. Stop at the existing search function, before
    # any store/provider lookup. No credentials, real records or network.
    from universal_userio.contracts import UserPrincipal
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.mcp_transport import json_rpc_response
    from universal_userio.token_permissions import read_only_http_allowed, meeting_recorder_http_allowed
    principal = UserPrincipal("fixture-owner","fixture","owner", service_account=service,
        read_only=read_only, meeting_recorder=meeting, messenger_accounts=() if messenger else None)
    if read_only:
        assert read_only_http_allowed("POST","/mcp")
    if meeting:
        assert meeting_recorder_http_allowed("POST","/mcp")
    def resolve_conversation_id(cid, *, user_id):
        assert user_id == principal.user_id
        return cid  # This synthetic transport has no conversation aliases.
    store = SimpleNamespace(
        capability_enabled=lambda capability, **kw: read if capability == "read" else False,
        resolve_conversation_id=resolve_conversation_id,
    )
    surface = UserIOMcpSurface(store, SimpleNamespace(), principal=principal)
    observed = []
    def next_gate(_store, arguments, *, user_id, source, ignored):
        observed.append({"arguments":arguments,"user_id":user_id,"source":source,"ignored":sorted(ignored)})
        return {"ok":True,"next_gate":True}
    with patch("universal_userio.search_surface.search_tool_response", side_effect=next_gate):
        reply = json_rpc_response(surface,request,principal=principal)
    if observed:
        assert len(observed)==1
        return {"next_gate":observed[0],"warnings":reply["result"]["structuredContent"].get("warnings",[])}
    if reply is None:
        return {"notification":True}
    if "error" in reply:
        return {"rpc_error":reply["error"]["code"]}
    return {"tool_error":reply["result"]["structuredContent"].get("error")}


def test_mcp_dispatch_admission_actual_transport_and_restriction_reference():
    fixture=Path(__file__).resolve().parents[1]/"rust/userio-core/tests/fixtures/mcp_search_boundary.json"
    for case in json.loads(fixture.read_text()):
        expected = case["legacy_expected"]
        if "wire_tool_error" in case:
            expected = {**expected, "tool_error": case["wire_tool_error"]}
        assert observed_mcp_dispatch(case["request"], **case["principal"]) == expected
    source=(fixture.parents[2]/"src/mcp_search_boundary.rs").read_text()
    assert "restrict_http(" in source and "restrict_mcp_tail(" in source
    assert "std::ptr::eq(" in source
    assert "Unavailable" in source and "ContinueToNextGate" in source
    assert "AdmittedOwner" not in source
