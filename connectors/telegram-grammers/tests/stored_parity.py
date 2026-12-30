"""Black-box MCP test: isolated real UserIO store, Rust provider, no network outside loopback."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

from universal_userio.contracts import InboxMessage, ReplyDraft
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_compaction import compact_tool_result
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

def shown(key, value):
    """What an MCP reader gets: tool answers leave out empty fields; the connector itself answers in full."""
    return compact_tool_result("userio.channels.read", {key: value})[key]


with tempfile.TemporaryDirectory() as directory:
    db = Path(directory) / "test.sqlite3"
    token = Path(directory) / "token"
    token.write_text("synthetic-token")
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, None, None)
    owner = store.owner().user_id
    account = "synthetic-account"
    store.register_account(account_id=account, provider="telegram", display_name="Synthetic", can_read=True, can_reply=False, credential_ref="unused")
    poll = json.dumps({"question":"Synthetic question?", "options":[{"text":"Yes","votes":3}]})
    attachments = ({"idx":0,"kind":"document","content_type":"text/plain","filename":"synthetic.txt","size":7}, {"idx":1,"kind":"poll","content_type":"application/json","filename":"poll.json","transcript":poll})
    chat, _ = service.receive(InboxMessage("telegram", "1:1", "Synthetic", "offline", 1, attachments=attachments, peer_id="1"), route_id="telegram", account_ref=account)
    store.register_account(account_id="another-account", provider="telegram", display_name="Another", can_read=True, can_reply=False, credential_ref="unused")
    other_account_chat, _ = service.receive(InboxMessage("telegram", "3:3", "Another", "another-account", 3, peer_id="3"), route_id="telegram", account_ref="another-account")
    other = store.create_user("other", "SyntheticPassword123!")[0].user_id
    store.bind_channel_route(user_id=other, source="telegram", route_id="telegram")
    store.register_account(account_id=account, provider="telegram", display_name="Other", can_read=True, can_reply=False, credential_ref="unused", user_id=other)
    secret_chat, _ = service.receive(InboxMessage("telegram", "2:2", "Other", "other-owner", 2, peer_id="2"), route_id="telegram", user_id=other, account_ref=account)
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=owner, USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token), USERIO_CONNECTOR_ADDR="127.0.0.1:0", USERIO_CONNECTOR_PYTHON=sys.executable, USERIO_CONNECTOR_READ_HELPER=str(Path(__file__).resolve().parents[1] / "read_store.py"))
    process = subprocess.Popen([os.environ["TELEGRAM_FIXTURE_BINARY"]], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        address = process.stdout.readline().strip()
        if not address:
            raise RuntimeError(process.stderr.read())
        url = "http://" + address
        for path in ("/v1/capabilities", "/v1/execute"):
            request = urllib.request.Request(url + path, method="POST" if path.endswith("execute") else "GET", data=b"{}" if path.endswith("execute") else None)
            try:
                urllib.request.urlopen(request)
                raise AssertionError("unauthorized request accepted")
            except urllib.error.HTTPError as error:
                assert error.code == 401
        connector = HttpConnector(url, token="synthetic-token")
        service.connector_registry = ConnectorRegistry({(owner, account): [connector]})
        surface = UserIOMcpSurface(store, service)
        response = json_rpc_response(surface, {"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":"userio.channels.read", "arguments":{"channel":"telegram", "chat_id":chat}}})
        actual = response["result"]["structuredContent"]["chat"]
        expected = store.conversation(chat, user_id=owner, text_limit=65536)
        assert actual == shown("chat", expected), (actual, expected)
        assert len(actual["messages"]) == 1 and len(actual["messages"][0]["attachments"]) == 2
        msgid = actual["messages"][0]["message_id"]
        message_response = json_rpc_response(surface, {"jsonrpc":"2.0", "id":2, "method":"tools/call", "params":{"name":"userio.channels.read", "arguments":{"channel":"telegram", "message_id":msgid}}})
        assert message_response["result"]["structuredContent"]["message"] == shown("message", store.message(msgid, source="telegram", user_id=owner))
        request = {"version":1,"request_id":"test","operation":"channels.read","account_ref":account,"input":{"message_id":msgid}}
        assert connector.execute(request)["result"]["message"] == store.message(msgid, source="telegram", user_id=owner)
        request["input"] = {"chat_id":secret_chat}
        assert connector.execute(request)["error"]["code"] == "not_found"
        request["input"] = {"chat_id":other_account_chat}
        assert connector.execute(request)["error"]["code"] == "not_found"
        request["account_ref"] = "wrong-account"
        assert connector.execute(request)["error"]["code"] == "forbidden"
        for target in ({}, {"chat_id":chat,"message_id":msgid}):
            request.update(account_ref=account, input=target)
            assert connector.execute(request)["error"]["code"] == "invalid_request"
        request.update(operation="reply", input={"chat_id":chat})
        assert connector.execute(request)["error"]["code"] == "unsupported_operation"
        assert connector.capabilities() == ["channels.read"]
        request.update(operation="download", input={"message":{},"attachment_index":0})
        assert connector.execute(request)["error"]["code"] == "unsupported_operation"
        store.add_draft(ReplyDraft("synthetic-draft", chat, "draft", "proposed"), user_id=owner)
        snapshot = store.reply_context_snapshot(chat, source="telegram", message_id=msgid, user_id=owner)
        store.bind_draft_context("synthetic-draft", conversation_id=chat, snapshot=snapshot, user_id=owner)
        draft_response = json_rpc_response(surface, {"jsonrpc":"2.0", "id":3, "method":"tools/call", "params":{"name":"userio.channels.read", "arguments":{"channel":"telegram", "chat_id":chat}}})
        assert draft_response["result"]["structuredContent"]["chat"] == shown("chat", store.conversation(chat, user_id=owner, text_limit=65536))
        service.receive(InboxMessage("telegram", "1:4", "Synthetic", "newer", 4, peer_id="1"), route_id="telegram", account_ref=account)
        stale = json_rpc_response(surface, {"jsonrpc":"2.0", "id":4, "method":"tools/call", "params":{"name":"userio.channels.read", "arguments":{"channel":"telegram", "chat_id":chat}}})
        assert stale["result"]["structuredContent"]["chat"] == shown("chat", store.conversation(chat, user_id=owner, text_limit=65536))
        print("PASS: MCP stored chat/message, exact attachments, owner/account isolation and authentication")
    finally:
        process.terminate()
        process.wait(timeout=5)
