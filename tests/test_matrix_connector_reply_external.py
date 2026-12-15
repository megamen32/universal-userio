"""Synthetic Matrix draft through public MCP and the real local connector."""

import json
import hashlib
import socket
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_matrix_reply_via_public_mcp(tmp_path, monkeypatch):
    events = []
    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_GET(self):
            self.send_response(404)
            self.end_headers()
        def do_PUT(self):
            events.append((self.path, json.loads(self.rfile.read(int(self.headers['Content-Length'])))))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b'{"event_id":"$fixture"}')
    server = ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
        owner = store.owner().user_id
        account = 'matrix:fixture'
        store.register_account(account_id=account, provider='matrix', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='connector:fixture')
        class Vault:
            def load(self, ref, *, user_id, provider):
                assert (ref, user_id, provider) == ('connector:fixture', owner, 'matrix')
                return {'homeserver': f'http://127.0.0.1:{server.server_port}', 'access_token': 'fixture',
                        'account_id': account, 'user_id': owner}
        monkeypatch.setattr('universal_userio.account_connections.ConnectorSecrets', Vault)
        monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([{'user_id': owner,
                           'account_ref': account, 'adapter': 'matrix-reply'}]))
        service = UserIOService(store, None, None)
        chat, _ = service.receive(InboxMessage('matrix', 'original', 'room', 'hello', 1,
                                  peer_id='!fixture:test'), route_id='matrix', account_ref=account)
        surface = UserIOMcpSurface(store, service)
        def call(name, args):
            return json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': name, 'arguments': args}})['result']['structuredContent']
        draft = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'fixture reply',
                     'request_id': 'fixture-matrix-draft-0001'})
        assert draft['ok'], draft
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'fixture reply',
                'expected_chat_id': chat, 'expected_attachments': []}
        rejected = {**args, 'expected_text': 'incorrect'}
        assert not call('userio.messages.send', rejected)['ok']
        restricted = UserPrincipal(owner, 'fixture', 'user', messenger_accounts=(account,),
            messenger_grants=({'account_ref': account, 'access': 'read_only', 'chats': None},))
        assert not UserIOMcpSurface(store, service, restricted).dispatch('userio.messages.send', args)['ok']
        assert not events
        result = call('userio.messages.send', args)
        assert result['sent'], result
        assert call('userio.messages.send', args)['sent']
        assert len(events) == 1
        assert '/rooms/%21fixture%3Atest/send/m.room.message/' in events[0][0]
        assert events[0][0].endswith('userio-' + hashlib.sha256(draft['draft_id'].encode()).hexdigest()[:32])
        assert events[0][1] == {'msgtype': 'm.text', 'body': 'fixture reply'}
        assert store.draft(draft['draft_id']).receipt == 'matrix:$fixture'
        connector = service.connector_registry.registrations[(owner, account)][0]
        envelope = {'version': 1, 'request_id': 'fixture:1', 'operation': 'reply', 'account_ref': account,
                    'input': {'kind': 'draft', 'conversation_id': chat, 'peer_ref': '!other:test',
                              'text': 'fixture reply', 'reply_to': None, 'attachments': []}}
        assert connector.execute(envelope)['error']['code'] == 'not_found'
        envelope['input']['peer_ref'] = '!fixture:test'
        envelope['input']['reply_to'] = {'message_ref': '$parent', 'expected_text': 'hello', 'thread_ref': '$thread'}
        assert connector.execute(envelope)['error']['code'] == 'unsupported_operation'
        envelope['input']['reply_to'] = None
        envelope['input']['attachments'] = [{'filename': 'fixture.txt'}]
        assert connector.execute(envelope)['error']['code'] == 'unsupported_operation'
        assert len(events) == 1
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


def test_matrix_uncertain_send_keeps_original_claim(tmp_path, monkeypatch):
    events = []
    state = {'history': [], 'reads': []}
    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_GET(self):
            state['reads'].append(self.path)
            if self.path.endswith('/state/m.room.encryption'):
                self.send_response(404)
                self.end_headers()
                return
            if self.path.endswith('/account/whoami'):
                body = {'user_id': '@fixture:test'}
            elif '/sync?' in self.path:
                body = {'next_batch': 'fixture-cursor'}
            elif '/rooms/%21fixture%3Atest/messages?' in self.path:
                body = {'chunk': state['history']}
            else:
                self.send_response(404)
                self.end_headers()
                return
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps(body).encode())
        def do_PUT(self):
            events.append(self.path)
            self.connection.shutdown(socket.SHUT_RDWR)
            self.connection.close()
    server = ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
        owner, account = store.owner().user_id, 'matrix:fixture'
        store.register_account(account_id=account, provider='matrix', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='connector:fixture')
        class Vault:
            def load(self, ref, *, user_id, provider):
                return {'homeserver': f'http://127.0.0.1:{server.server_port}', 'access_token': 'fixture',
                        'account_id': account, 'user_id': owner}
        monkeypatch.setattr('universal_userio.account_connections.ConnectorSecrets', Vault)
        monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([{'user_id': owner,
                           'account_ref': account, 'adapter': 'matrix-reply'}]))
        service = UserIOService(store, None, None)
        chat, _ = service.receive(InboxMessage('matrix', 'original', 'room', 'hello', 1,
                                  peer_id='!fixture:test'), route_id='matrix', account_ref=account)
        surface = UserIOMcpSurface(store, service)
        def call(name, args):
            return json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': name, 'arguments': args}})['result']['structuredContent']
        draft = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'uncertain',
                     'request_id': 'fixture-matrix-unknown-0001'})
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'uncertain',
                'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', args)['ok']
        assert store.draft(draft['draft_id']).status == 'sending'
        assert not call('userio.messages.send', args)['ok']
        assert len(events) == 1
        transaction = events[0].rsplit('/', 1)[1]
        event = {'type': 'm.room.message', 'sender': '@fixture:test', 'room_id': '!fixture:test',
                 'event_id': '$fixture', 'content': {'msgtype': 'm.text', 'body': 'uncertain'},
                 'unsigned': {'transaction_id': transaction}}
        restricted = UserPrincipal(owner, 'fixture', 'user', messenger_accounts=(account,),
            messenger_grants=({'account_ref': account, 'access': 'read_only', 'chats': None},))
        before = len(state['reads'])
        assert not UserIOMcpSurface(store, service, restricted).dispatch('userio.draft.reconcile_delivery', args)['ok']
        assert len(state['reads']) == before
        for wrong in ({**event, 'sender': '@other:test'}, {**event, 'room_id': '!other:test'},
                      {**event, 'content': {'msgtype': 'm.text', 'body': 'wrong'}},
                      {**event, 'unsigned': {'transaction_id': 'wrong'}}):
            state['history'] = [wrong]
            assert call('userio.draft.reconcile_delivery', args)['resolution'] == 'unknown'
            assert store.draft(draft['draft_id']).status == 'sending'
        state['history'] = [event, {**event, 'event_id': '$another'}]
        assert call('userio.draft.reconcile_delivery', args)['resolution'] == 'unknown'
        assert store.draft(draft['draft_id']).status == 'sending'
        state['history'] = [event]
        result = call('userio.draft.reconcile_delivery', args)
        assert result['resolution'] == 'delivered'
        assert result['receipt'] == 'matrix:$fixture'
        assert store.draft(draft['draft_id']).receipt == 'matrix:$fixture'
        assert call('userio.messages.send', args)['sent']
        assert len(events) == 1
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


def test_existing_matrix_read_registration_cannot_send(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    owner, account = store.owner().user_id, 'matrix:fixture'
    store.register_account(account_id=account, provider='matrix', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='connector:fixture')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([{'user_id': owner,
                       'account_ref': account, 'adapter': 'matrix'}]))
    service = UserIOService(store, None, None)
    connector = service.connector_registry.registrations[(owner, account)][0]
    assert connector.capabilities() == ['channels.read', 'history']
    assert connector.execute({'version': 1, 'request_id': 'draft:1', 'operation': 'reply',
                              'account_ref': account, 'input': {}})['error']['code'] == 'unsupported_operation'


def test_send_binding_does_not_override_account_permissions(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    owner, account = store.owner().user_id, 'matrix:fixture'
    store.register_account(account_id=account, provider='matrix', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='connector:fixture')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([{'user_id': owner,
                       'account_ref': account, 'adapter': 'matrix-reply'}]))
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('matrix', 'original', 'room', 'hello', 1,
                              peer_id='!fixture:test'), route_id='matrix', account_ref=account)
    surface = UserIOMcpSurface(store, service)
    result = json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
        'params': {'name': 'userio.messages.prepare', 'arguments': {'conversation_id': chat,
                   'text': 'not permitted', 'request_id': 'fixture-readonly-draft-0001'}}})
    assert not result['result']['structuredContent']['ok']
