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


def test_matrix_reconcile_after_restart_over_public_http(tmp_path):
    import os, signal, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.personal_tokens import PersonalTokens

    state = {'events': [], 'history': []}
    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_PUT(self):
            state['events'].append(self.path)
            self.connection.shutdown(socket.SHUT_RDWR)
            self.connection.close()
        def do_GET(self):
            if self.path.endswith('/state/m.room.encryption'):
                self.send_response(404); self.end_headers(); return
            if self.path.endswith('/account/whoami'):
                body = {'user_id': '@fixture:test'}
            elif '/sync?' in self.path:
                body = {'next_batch': 'cursor'}
            elif '/rooms/%21fixture%3Atest/messages?' in self.path:
                body = {'chunk': state['history']}
            else:
                self.send_response(404); self.end_headers(); return
            self.send_response(200); self.end_headers()
            self.wfile.write(json.dumps(body).encode())
    server = ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'matrix:fixture'
    store.register_account(account_id=account, provider='matrix', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='connector:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('matrix', 'original', 'room', 'hello', 1,
                              peer_id='!fixture:test'), route_id='matrix', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture')['token']
    readonly = PersonalTokens(store).create(owner, 'readonly', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_only', 'chats': None}])['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'PROVIDER_PORT': str(server.server_port)}
    script = """import os
from universal_userio import account_connections, runtime
class Vault:
 def load(self, ref, *, user_id, provider):
  return {'homeserver':'http://127.0.0.1:'+os.environ['PROVIDER_PORT'], 'access_token':'fixture', 'account_id':'matrix:fixture', 'user_id':user_id}
account_connections.ConnectorSecrets=Vault
runtime.main()
"""
    def start():
        return subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def stop(proc):
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10); proc.stderr.close()
    def call(name, args, auth=token):
        body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': name, 'arguments': args}}
        req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + auth, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response:
            return json.load(response)['result']['structuredContent']
    def ready(proc, name, args):
        for _ in range(150):
            try: return call(name, args)
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        raise AssertionError('runtime startup failed')
    proc = start()
    try:
        draft = ready(proc, 'userio.messages.prepare', {'conversation_id': chat, 'text': 'reply',
                      'request_id': 'matrix-restart-draft-0001'})
        assert draft['ok'], draft
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'reply',
                'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', args)['ok']
        assert len(state['events']) == 1
        transaction = state['events'][0].rsplit('/', 1)[1]
        stop(proc); proc = start()
        assert not ready(proc, 'userio.messages.send', args)['ok']
        assert not call('userio.draft.reconcile_delivery', args, readonly)['ok']
        event = {'type': 'm.room.message', 'sender': '@fixture:test', 'room_id': '!fixture:test',
                 'event_id': '$fixture', 'content': {'msgtype': 'm.text', 'body': 'reply'},
                 'unsigned': {'transaction_id': transaction}}
        for history in ([], [{**event, 'room_id': '!other:test'}],
                        [{**event, 'sender': '@other:test'}],
                        [{**event, 'unsigned': {'transaction_id': 'different-operation'}}],
                        [{**event, 'unsigned': {}}]):
            state['history'] = history
            result = call('userio.draft.reconcile_delivery', args)
            assert result.get('resolution') == 'unknown', result
            assert not call('userio.messages.send', args)['ok']
            assert len(state['events']) == 1
        state['history'] = [event]
        result = call('userio.draft.reconcile_delivery', args)
        assert result['resolution'] == 'delivered', result
        assert result['receipt'] == 'matrix:$fixture'
        assert call('userio.messages.send', args)['sent']
        assert len(state['events']) == 1
    finally:
        stop(proc); server.shutdown(); thread.join(); server.server_close()


def test_unregistered_matrix_approved_reply_selects_connector_over_http(tmp_path):
    import os, signal, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.personal_tokens import PersonalTokens

    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'matrix:fixture'
    store.register_account(account_id=account, provider='matrix', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='connector:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('matrix', 'original', 'room', 'hello', 1,
                              peer_id='!fixture:test'), route_id='matrix', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_write', 'chats': None}])['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    marker = tmp_path / 'connector-events'
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'EVENT_FILE': str(marker)}
    script = """import json, os
from universal_userio import account_connections, matrix_connector, runtime
from universal_userio.channels import matrix
class Vault:
 def load(self, ref, *, user_id, provider):
  return {'homeserver':'http://127.0.0.1:1','access_token':'fixture','account_id':'matrix:fixture','user_id':user_id}
account_connections.ConnectorSecrets=Vault
def send(self, *, room_id, body, request_id): return 'matrix:$fixture'
matrix.MatrixSender.send=send
original=matrix_connector.MatrixStoredConnector.execute
def execute(self, request):
 with open(os.environ['EVENT_FILE'],'a') as f: f.write(json.dumps(request)+'\\n')
 return original(self, request)
matrix_connector.MatrixStoredConnector.execute=execute
runtime.main()
"""
    proc = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def call(name, args):
        body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': name, 'arguments': args}}
        req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=2) as response:
            return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try:
                draft = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'reply',
                             'request_id': 'matrix-default-draft-0001'})
                break
            except URLError:
                if proc.poll() is not None:
                    raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else:
            raise AssertionError('runtime startup failed')
        assert draft['ok'], draft
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'reply',
                'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', {**args, 'expected_text': 'wrong'})['ok']
        assert not marker.exists()
        sent = call('userio.messages.send', args)
        assert sent['sent'], sent
        assert call('userio.messages.send', args)['sent']
        events = [json.loads(line) for line in marker.read_text().splitlines()]
        assert len(events) == 1
        assert events[0]['account_ref'] == account
        assert events[0]['operation'] == 'reply'
        assert events[0]['input']['peer_ref'] == '!fixture:test'
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10)
        proc.stderr.close()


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
