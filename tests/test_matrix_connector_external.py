"""Synthetic public MCP reads through the real Matrix stored adapter."""

import threading
from urllib.error import HTTPError
from urllib.request import urlopen

import pytest

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.matrix_connector import make_server
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_public_mcp_matrix_read_and_scope(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'test.sqlite3')
    service = UserIOService(store, None, None)
    owner = store.owner()
    for account in ('matrix:fixture-a', 'matrix:fixture-b'):
        store.register_account(account_id=account, provider='matrix', display_name=account,
                               can_read=True, can_reply=False, credential_ref='fixture')
    chat, _ = service.receive(InboxMessage('matrix', 'message-a', 'room-a', 'hello', 1), route_id='matrix')
    store.set_conversation_account(chat, 'matrix:fixture-a')
    other, _ = service.receive(InboxMessage('matrix', 'message-b', 'room-b', 'private', 2), route_id='matrix')
    store.set_conversation_account(other, 'matrix:fixture-b')
    another, _ = service.receive(InboxMessage('matrix', 'message-c', 'room-c', 'hidden', 3), route_id='matrix')
    store.set_conversation_account(another, 'matrix:fixture-a')
    server = make_server(('127.0.0.1', 0), store, service, owner.user_id, 'fixture-token')
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        endpoint = f'http://127.0.0.1:{server.server_port}'
        with pytest.raises(HTTPError) as denied:
            urlopen(endpoint + '/v1/capabilities')
        assert denied.value.code == 401
        class ObservedConnector(HttpConnector):
            calls = 0

            def capabilities(self):
                self.calls += 1
                return super().capabilities()

        connector = ObservedConnector(endpoint, token='fixture-token')
        service.connector_registry = ConnectorRegistry({(owner.user_id, 'matrix:fixture-a'): [connector],
                                                        (owner.user_id, 'matrix:fixture-b'): [connector]})
        def principal(account):
            return UserPrincipal(owner.user_id, 'fixture', 'user', messenger_accounts=(account,),
                messenger_grants=({'account_ref': account, 'access': 'read_only', 'chats': None},))
        def read(account, chat_id):
            surface = UserIOMcpSurface(store, service, principal(account))
            response = json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.channels.read', 'arguments': {'channel': 'matrix', 'chat_id': chat_id}}})
            return response['result']['structuredContent']
        assert read('matrix:fixture-a', chat)['chat']['messages'][0]['body'] == 'hello'
        calls = connector.calls
        assert not read('matrix:fixture-b', chat)['ok']
        assert not read('matrix:fixture-a', other)['ok']
        assert not read('matrix:fixture-a', 'missing')['ok']
        assert connector.calls == calls
        restricted = UserPrincipal(owner.user_id, 'fixture', 'user', messenger_accounts=('matrix:fixture-a',),
            messenger_grants=({'account_ref': 'matrix:fixture-a', 'access': 'read_only',
                               'chats': [{'conversation_id': chat, 'access': 'read_only'}]},))
        scoped = UserIOMcpSurface(store, service, restricted)
        assert not scoped.dispatch('userio.channels.read', {'channel': 'matrix', 'chat_id': another})['ok']
        assert connector.calls == calls
        assert connector.execute({'version': 1, 'request_id': 'fixture', 'operation': 'channels.read',
            'account_ref': 'matrix:fixture-b', 'input': {'chat_id': chat}})['error']['code'] == 'not_found'
        message = connector.execute({'version': 1, 'request_id': 'fixture', 'operation': 'channels.read',
            'account_ref': 'matrix:fixture-a', 'input': {'message_id': 'message-a'}})
        assert message['result']['message']['body'] == 'hello'
        service.connector_registry = ConnectorRegistry({})
        assert read('matrix:fixture-a', chat)['chat']['messages'][0]['body'] == 'hello'
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
