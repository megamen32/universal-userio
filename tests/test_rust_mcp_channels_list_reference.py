"""Actual primary legacy MCP channels.list on a fictional read-only DB."""
import json
import sqlite3
import os
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
from unittest.mock import patch
from universal_userio.contracts import UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
SOURCE = ROOT / "rust/userio-read-store/src/mcp_channels_list.rs"


def fixture():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    store._connection.executescript((FIXTURES / "mcp_channels_list.sql").read_text())
    store.capability_enabled = lambda capability, **kw: capability == "read" and kw.get("user_id") == "a"
    return store


def reference(arguments, *, read_only=False, compact=False):
    # The private Rust projection is the full body before transport compaction.
    # None deliberately leaves the actual public transport default untouched.
    transport = {} if compact is None else {"compact": compact}
    store = fixture()
    principal = UserPrincipal("a", "fixture", "owner", read_only=read_only)
    surface = UserIOMcpSurface(store, SimpleNamespace(), principal=principal)
    dispatch = surface.dispatch
    observed = []
    def capture(name, args, **kw):
        if name == "tools/call":
            observed.append(args["arguments"])
        return dispatch(name, args, **kw)
    try:
        with patch.dict(os.environ, {}, clear=True), patch.object(surface, "dispatch", side_effect=capture):
            reply = json_rpc_response(surface, {"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"userio.channels.list","arguments":arguments}}, principal=principal, **transport)
        return {"normalized":observed[0] if observed else None,"body":reply["result"]["structuredContent"]}
    finally:
        store._connection.close()


def observed_selection(normalized):
    # Independent legacy dispatch primitives. We only create this observation
    # for successful plain stored responses (not provider/account scope).
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.adapters import UnifiedChannels
    channel = UserIOMcpSurface._optional(normalized, "channel")
    with patch.dict(os.environ, {}, clear=True):
        selected = UnifiedChannels(None, None, "a").adapter(channel).channel
    allowed = None
    if "conversation_ids" in normalized:
        allowed = sorted({str(v).strip() for v in normalized["conversation_ids"] if str(v).strip()})
    return {"source":selected,"limit":max(1,min(int(normalized.get("limit",100)),100)),
            "ignored":sorted(UserIOMcpSurface._ignored_chats(normalized)),"allowed":allowed}


def test_primary_legacy_mcp_channels_list_actual_response():
    for case in json.loads((FIXTURES / "mcp_channels_list.json").read_text()):
        assert reference(case["arguments"],read_only=case.get("read_only",False))==case["legacy"]
        if "selection" in case:
            assert observed_selection(case["legacy"]["normalized"]) == case["selection"]
    source=SOURCE.read_text()
    assert "project_private_mcp_channels_list" in source
    assert ".conversations(" in source and "project_stored_chat_fields" in source
    assert "AdmittedOwner::from_admission" not in source.split("#[cfg(test)]",1)[0]


def test_public_default_compaction_preserves_channel_list_semantics():
    from universal_userio.mcp_compaction import compact_tool_result

    # Existing full-body fixture includes three same-channel rows.
    case = json.loads((FIXTURES / "mcp_channels_list.json").read_text())[1]
    full = reference(case["arguments"])
    assert full == case["legacy"]
    wire = reference(case["arguments"], compact=None)
    assert wire["normalized"] == full["normalized"]
    assert wire["body"] == compact_tool_result("userio.channels.list", full["body"])
    rows, compacted = full["body"]["chats"], wire["body"]["chats"]
    assert len(rows) == len(compacted) >= 3
    assert [row["id"] for row in compacted] == [row["id"] for row in rows]
    common = wire["body"]["chats_common"]
    assert common["channel"] == rows[0]["channel"]
    for row, short in zip(rows, compacted):
        assert "channel" not in short
        assert {**common, **short} == {
            key: value for key, value in row.items() if value not in (None, "", [], {})}


def test_actual_primary_list_filters_after_page_not_before():
    first = reference({"channel":"telegram","limit":1})["body"]
    assert [row["id"] for row in first["chats"]] == ["t-new"]
    assert reference({"channel":"telegram","limit":1,"conversation_ids":["t-old"]})["body"] == {"ok":True,"chats":[]}
    assert reference({"channel":"telegram","limit":1,"ignored_chats":["t-new"]})["body"] == {"ok":True,"chats":[]}
    assert reference({"channel":"telegram","conversation_ids":[]})["body"] == {"ok":True,"chats":[]}
    assert reference({"channel":"telegram","limit":1,"offset":99})["body"] == first
    # Account filter is not implemented by legacy plain list; native does not
    # claim narrowed access or silently remove this selection.
    assert reference({"channel":"telegram","limit":1,"account_ref":"telegram:10"})["body"] == first

def test_primary_list_requires_actual_readonly_or_test_only_query_only_before_rows():
    store = fixture()
    try:
        assert store._connection.execute("PRAGMA query_only").fetchone()[0] == 1
        # The disposable in-memory fixture is writable if its test-only
        # query_only guard is removed; this must not be a runtime exception.
        store._connection.execute("PRAGMA query_only=OFF")
        assert store._connection.execute("PRAGMA query_only").fetchone()[0] == 0
    finally:
        store._connection.close()
    source = SOURCE.read_text()
    body = source.split("fn project_private_mcp_channels_list", 1)[1].split("#[cfg(test)]\n#[path", 1)[0]
    assert body.index('is_readonly("main")') < body.index("unchecked_transaction()")
    assert body.index("#[cfg(test)]") < body.index('"PRAGMA query_only"') < body.index("unchecked_transaction()")
    assert body.index("if !readonly") < body.index("unchecked_transaction()") < body.index(".conversations(")


def test_verified_plain_adapter_selection_inherits_only_existing_stored_list():
    from universal_userio.adapters import UnifiedChannels, StoredChannelAdapter, ChatGPTWebChannelAdapter
    with patch.dict(os.environ, {}, clear=True):
        for name in (None, "mail", "gmail", "email", "telegram", "whatsapp", "matrix", "vk", "yandex", "dion"):
            actual = UnifiedChannels(None, None, "a").adapter(name)
            assert type(actual).list is StoredChannelAdapter.list
        for provider in ("sms", "max", "chatgpt"):
            assert UnifiedChannels._types[provider].list is not StoredChannelAdapter.list
        assert ChatGPTWebChannelAdapter.list is not StoredChannelAdapter.list
    result = reference({"channel":"telegram","limit":1,"user_id":"b"})["body"]
    assert result["chats"][0]["id"] == "t-new"
    assert result["warnings"] == [
        "field user_id is unknown and was ignored; known: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"
    ]


def test_actual_primary_socket_uses_same_read_snapshot_stored_list_and_tool_receipt():
    admission = (ROOT / "rust/userio-read-store/src/primary_mcp_admission.rs").read_text()
    stored_list = SOURCE.read_text()
    body = (ROOT / "rust/userio-read-store/src/primary_mcp_read_body.rs").read_text()
    principal = (ROOT / "rust/userio-read-store/src/primary_mcp_principal.rs").read_text()
    assert "owner_primary_mcp_channels_list_in_snapshot(" in body
    assert "StoredHttpStage::PostOuter" in principal
    assert "tool.name()" in admission
    assert "inspect_core_read_schema()" in stored_list
    assert "std::ptr::eq(&self.connection, &**snapshot)" in stored_list
    # Neither the configured HTTP GET enrichment nor provider registry calls
    # are substituted for the exact primary StoredChannelAdapter list body.
    assert "ScopedConversationListEffects" not in stored_list


def test_sms_plain_list_is_provider_backed_not_the_unqualified_stored_list():
    store = fixture()
    principal = UserPrincipal("a", "fixture", "owner")
    calls = []
    service = SimpleNamespace(sms_gateway=None, sms_user_id="a")
    surface = UserIOMcpSurface(store, service, principal=principal)

    def list_chats(arguments):
        reply = json_rpc_response(surface, {"jsonrpc": "2.0", "id": 1,
            "method": "tools/call", "params": {"name": "userio.channels.list",
            "arguments": arguments}}, principal=principal, compact=False)
        return reply["result"]["structuredContent"]

    try:
        # Seed a unique foreign SMS chat in the disposable fixture, then
        # restore its read-only query guard before the actual legacy call.
        store._connection.execute("PRAGMA query_only=OFF")
        store._connection.execute("INSERT INTO conversations VALUES "
            "('b','foreign-sms','sms','foreign',NULL,999,'sms:b','foreign')")
        store._connection.execute("PRAGMA query_only=ON")
        with patch.dict(os.environ, {}, clear=True):
            plain = list_chats({"limit": 100})
            assert plain["ok"] is True
            assert [row["id"] for row in plain["chats"] if row["channel"] == "sms"] == ["blank"]
            assert "foreign-sms" not in [row["id"] for row in plain["chats"]]
            assert list_chats({"channel": "sms", "limit": 100}) == {
                "ok": False, "error": "Android SMS adapter is not configured for this UserIO user"}
            # Configured legacy selection really invokes the gateway before
            # the stored list, not a pure retained read. Synthetic no-message
            # gateway and account list here; no provider or network access.
            service.sms_gateway = SimpleNamespace(inbound=lambda: calls.append("inbound") or [])
            with patch.object(store, "accounts", return_value=[]):
                selected = list_chats({"channel": "sms", "limit": 100})
            assert calls == ["inbound"]
            assert selected == {"ok": True, "chats": [
                row for row in plain["chats"] if row["channel"] == "sms"]}
    finally:
        store._connection.close()
