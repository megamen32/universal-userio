"""Run with the core checkout first on PYTHONPATH; no edits to that checkout."""

import importlib.util
import threading
from pathlib import Path

import pytest

pytest.importorskip('universal_userio.connector_contract', reason='requires staged core connector contract')
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_core_mcp_reads_real_whatsapp_peer(tmp_path):
    path = Path(__file__).parents[1] / 'src/universal_userio/whatsapp_connector.py'
    spec = importlib.util.spec_from_file_location('universal_userio.whatsapp_connector', path)
    peer = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(peer)
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    service = UserIOService(store, None, None)
    user_id = store.owner().user_id
    account = 'synthetic-whatsapp'
    store.register_account(account_id=account, provider='whatsapp', display_name='Synthetic',
                           can_read=True, can_reply=False, credential_ref='synthetic')
    chat, _ = service.receive(InboxMessage('whatsapp', 'message', 'chat', 'offline', 1), route_id='whatsapp')
    store.set_conversation_account(chat, account)
    server = peer.make_server(('127.0.0.1', 0), store, service, user_id, 'synthetic-token')
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        url = f'http://127.0.0.1:{server.server_port}'
        service.connector_registry = ConnectorRegistry({(user_id, account): [HttpConnector(url, token='synthetic-token')]})
        surface = UserIOMcpSurface(store, service)
        def read(chat_id):
            response = json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.channels.read', 'arguments': {'channel': 'whatsapp', 'chat_id': chat_id}}})
            return response['result']['structuredContent']
        assert read(chat)['chat']['messages'][0]['body'] == 'offline'
        assert not read('not-owned')['ok']
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
