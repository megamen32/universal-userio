"""Run the published UserIO MCP consumer against the synthetic Rust connector."""
import json
import os
import subprocess
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

env = dict(os.environ, USERIO_SYNTHETIC_TOKEN="synthetic-token")
process = subprocess.Popen([os.environ["TELEGRAM_FIXTURE_BINARY"], "--serve-synthetic"],
                           stdout=subprocess.PIPE, text=True, env=env)
try:
    address = process.stdout.readline().strip()
    url = "http://" + address
    for path in ("/v1/capabilities", "/v1/execute"):
        request = urllib.request.Request(url + path, method="POST" if path.endswith("execute") else "GET", data=b"{}" if path.endswith("execute") else None)
        try:
            urllib.request.urlopen(request)
            raise AssertionError("unauthorized request accepted")
        except urllib.error.HTTPError as error:
            assert error.code == 401
    with tempfile.TemporaryDirectory() as directory:
        store = SQLiteUserIOStore(Path(directory) / "store.sqlite3")
        service = UserIOService(store, None, None)
        account = "synthetic-account"
        store.register_account(account_id=account, provider="unseen", display_name="Synthetic", can_read=True, can_reply=False, credential_ref="synthetic")
        chat, _ = service.receive(InboxMessage("unseen", "message-1", "Synthetic", "offline", 1), route_id="unseen")
        store.set_conversation_account(chat, account)
        service.connector_registry = ConnectorRegistry({(store.owner().user_id, account): [HttpConnector(url, token="synthetic-token")]})
        surface = UserIOMcpSurface(store, service)
        result = json_rpc_response(surface, {"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":"userio.channels.read", "arguments":{"channel":"unseen", "chat_id":chat}}})
        assert result["result"]["structuredContent"]["chat"]["id"] == chat, result
        denied = UserPrincipal(store.owner().user_id, "qa", "user", messenger_accounts=("another",), messenger_grants=({"account_ref":"another","access":"read_only","chats":None},))
        assert not UserIOMcpSurface(store, service, denied).dispatch("userio.channels.read", {"channel":"unseen", "chat_id":chat})["ok"]
        request = {"version":1,"request_id":"synthetic-request","operation":"channels.read","account_ref":account,"input":{"message_id":"synthetic-message"}}
        message = HttpConnector(url, token="synthetic-token").execute(request)
        assert message["request_id"] == request["request_id"] and message["result"]["message"]["fixture"]["poll"]["options"][0]["votes"] == 3
        print("PASS: real MCP consumer, account ACL, synthetic poll and both unauthorized endpoints")
finally:
    process.terminate()
    process.wait(timeout=5)
