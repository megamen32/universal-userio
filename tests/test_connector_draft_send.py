from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
import pytest
import base64
import hashlib
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Registry:
    def __init__(self):
        self.calls = []
        self.registrations = {('owner', 'account'): [object()]}

    def has_account(self, user, account):
        return (user, account) in self.registrations

    def select_with_capabilities(self, user, account, operation):
        return self.registrations[user, account][0], [operation]

    def execute(self, user, account, operation, target, *, request_id, connector):
        assert connector is self.registrations[user, account][0]
        self.calls.append((user, account, operation, target, request_id))
        return {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': 'synthetic-message'}


def test_approved_draft_dispatches_once_via_registered_connector(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    user = store.default_user_id
    store.register_account(account_id='account', provider='synthetic', display_name='Synthetic',
                           can_read=True, can_reply=True, credential_ref='synthetic', user_id=user)
    service = UserIOService(store, None, None)
    registry = Registry()
    registry.registrations = {(user, 'account'): [object()]}
    service.connector_registry = registry
    conversation, _ = service.receive(InboxMessage('synthetic', 'message-1', 'Peer', 'hello', 1,
                                                  peer_id='peer-1'), route_id='synthetic',
                                      account_ref='account', user_id=user)
    surface = UserIOMcpSurface(store, service)
    prepared = surface.dispatch('userio.messages.prepare', {'conversation_id': conversation,
        'text': 'hello back', 'request_id': 'synthetic-draft-0001'})
    assert prepared['ok'], prepared
    args = {'draft_id': prepared['draft_id'], 'confirm': True, 'expected_text': 'wrong',
            'expected_chat_id': conversation, 'expected_attachments': []}
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert registry.calls == []
    args['expected_text'] = 'hello back'
    result = surface.dispatch('userio.messages.send', args)
    assert result['sent'], result
    assert surface.dispatch('userio.messages.send', args)['sent']
    assert len(registry.calls) == 1
    _, _, operation, target, request_id = registry.calls[0]
    assert operation == 'reply'
    assert target == {'kind': 'draft', 'conversation_id': conversation, 'peer_ref': 'peer-1',
                      'text': 'hello back', 'reply_to': None, 'attachments': []}
    assert request_id


@pytest.mark.parametrize('effect,expected_status', [('none', 'proposed'), ('unknown', 'sending')])
def test_refusal_and_unknown_preserve_claim(tmp_path, effect, expected_status):
    from universal_userio.connector_contract import ConnectorError
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    user = store.default_user_id
    store.register_account(account_id='account', provider='synthetic', display_name='Synthetic',
                           can_read=True, can_reply=True, credential_ref='synthetic', user_id=user)
    service = UserIOService(store, None, None)
    registry = Registry()
    registry.registrations = {(user, 'account'): [object()]}
    calls = []
    def execute(*args, **kwargs):
        calls.append(kwargs['request_id'])
        error = ConnectorError('synthetic')
        error.effect = effect
        raise error
    registry.execute = execute
    service.connector_registry = registry
    conversation, _ = service.receive(InboxMessage('synthetic', '1', 'Peer', 'hello', 1,
        peer_id='peer-1'), route_id='synthetic', account_ref='account', user_id=user)
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch('userio.messages.prepare', {'conversation_id': conversation,
        'text': 'reply', 'request_id': 'synthetic-draft-0002'})['draft_id']
    args = {'draft_id': draft, 'confirm': True, 'expected_text': 'reply',
            'expected_chat_id': conversation, 'expected_attachments': []}
    try:
        surface.dispatch('userio.messages.send', args)
    except ValueError:
        pass
    assert store.draft(draft).status == expected_status
    if effect == 'unknown':
        assert not surface.dispatch('userio.messages.send', args)['ok']
        assert len(calls) == 1


def test_staged_attachment_review_is_bound_to_bytes(tmp_path, request):
    from universal_userio.max_web import MaxWeb
    from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
    calls = []
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def respond(self, value):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())
        def do_GET(self):
            assert self.headers.get('Authorization') == 'Bearer synthetic-token'
            self.respond({'version': 1, 'capabilities': ['reply']})
        def do_POST(self):
            assert self.headers.get('Authorization') == 'Bearer synthetic-token'
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            self.respond({'version': 1, 'request_id': request['request_id'], 'ok': True,
                'result': {'status': 'sent', 'peer_ref': request['input']['peer_ref'],
                           'message_ref': 'synthetic-message'}})
    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    def cleanup():
        server.shutdown()
        thread.join()
        server.server_close()
    request.addfinalizer(cleanup)
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    user = store.default_user_id
    store.register_account(account_id='account', provider='max', display_name='Synthetic',
                           can_read=True, can_reply=True, credential_ref='synthetic', user_id=user)
    service = UserIOService(store, None, None)
    service.connector_registry = ConnectorRegistry({(user, 'account'): [
        HttpConnector(f'http://127.0.0.1:{server.server_port}', token='synthetic-token')]})
    conversation, _ = service.receive(InboxMessage('max', '1', 'Peer', 'hello', 1,
        peer_id='peer-1'), route_id='max', account_ref='account', user_id=user)
    conv = store.conversation(conversation, user_id=user)
    web = MaxWeb(service, user)
    data = b'synthetic attachment'
    upload = web.uploads.stage(web.binding(conv), filename='test.txt', mime_type='text/plain',
        data_base64=base64.b64encode(data).decode(), sha256=hashlib.sha256(data).hexdigest(),
        request_id='synthetic-upload-0001')
    service.prepare_manual_message(conversation, body='reply', request_id='synthetic-draft-0003',
                                   upload_id=upload['upload_id'], user_id=user, notify=False)
    surface = UserIOMcpSurface(store, service)
    preview = surface.dispatch('userio.messages.prepare', {'conversation_id': conversation,
        'text': 'reply', 'request_id': 'synthetic-draft-0003'})
    assert len(preview['expected_attachments']) == 1
    other = web.uploads.stage(web.binding(conv), filename='other.txt', mime_type='text/plain',
        data_base64=base64.b64encode(b'other').decode(), sha256=hashlib.sha256(b'other').hexdigest(),
        request_id='synthetic-upload-0002')
    with pytest.raises(ValueError):
        web.bind(store.draft(preview['draft_id']), conv, other['upload_id'])
    assert not calls
    args = {'draft_id': preview['draft_id'], 'confirm': True, 'expected_text': 'reply',
            'expected_chat_id': conversation, 'expected_attachments': []}
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert not calls
    args['expected_attachments'] = [preview['expected_attachments'][0] + 'stale']
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert not calls
    args['expected_attachments'] = preview['expected_attachments'] + ['extra']
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert not calls
    with store._lock, store._connection:
        store._connection.execute('UPDATE messenger_uploads SET action_id=? WHERE user_id=? AND id=?',
                                  ('another-draft', user, upload['upload_id']))
    args['expected_attachments'] = preview['expected_attachments']
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert not calls
    with store._lock, store._connection:
        store._connection.execute('UPDATE messenger_uploads SET action_id=? WHERE user_id=? AND id=?',
                                  (preview['draft_id'], user, upload['upload_id']))
    with store._lock, store._connection:
        store._connection.execute('UPDATE messenger_uploads SET data=? WHERE user_id=? AND id=?',
                                  (b'tampered', user, upload['upload_id']))
    args['expected_attachments'] = preview['expected_attachments']
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert not calls
    with store._lock, store._connection:
        store._connection.execute('UPDATE messenger_uploads SET data=? WHERE user_id=? AND id=?',
                                  (data, user, upload['upload_id']))
    args['expected_attachments'] = preview['expected_attachments']
    result = surface.dispatch('userio.messages.send', args)
    assert result['sent'], result
    assert calls[0]['input']['attachments'] == [{'filename': 'test.txt', 'mime_type': 'text/plain',
        'size': len(data), 'sha256': hashlib.sha256(data).hexdigest(),
        'data_base64': base64.b64encode(data).decode()}]


@pytest.mark.parametrize('mode', ['sent', 'refused', 'unknown', 'wrong_id', 'bad_receipt', 'lost'])
def test_real_http_connector_through_mcp(tmp_path, mode):
    from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
    calls = []
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass
        def send_json(self, value):
            data = json.dumps(value).encode()
            self.send_response(200)
            self.end_headers()
            self.wfile.write(data)
        def do_GET(self):
            self.send_json({'version': 1, 'capabilities': ['reply']})
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            if mode == 'lost':
                self.close_connection = True
                return
            if mode in {'refused', 'unknown'}:
                self.send_json({'version': 1, 'request_id': request['request_id'], 'ok': False,
                    'error': {'code': 'forbidden' if mode == 'refused' else 'unknown',
                              'effect': 'none' if mode == 'refused' else 'unknown'}})
                return
            self.send_json({'version': 1, 'request_id': 'wrong' if mode == 'wrong_id' else request['request_id'], 'ok': True,
                'result': {'status': 'sent', 'peer_ref': request['input']['peer_ref'],
                           'message_ref': '' if mode == 'bad_receipt' else 'synthetic-receipt'}})
    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path / 'http.sqlite3')
        user = store.default_user_id
        store.register_account(account_id='account', provider='synthetic', display_name='Synthetic',
                               can_read=True, can_reply=True, credential_ref='synthetic', user_id=user)
        service = UserIOService(store, None, None)
        service.connector_registry = ConnectorRegistry({(user, 'account'): [
            HttpConnector(f'http://127.0.0.1:{server.server_port}', token='synthetic-token')]})
        conversation, _ = service.receive(InboxMessage('synthetic', '1', 'Peer', 'hello', 1,
            peer_id='peer-1'), route_id='synthetic', account_ref='account', user_id=user)
        surface = UserIOMcpSurface(store, service)
        preview = surface.dispatch('userio.messages.prepare', {'conversation_id': conversation,
            'text': 'reply', 'request_id': 'synthetic-http-draft-01'})
        args = {'draft_id': preview['draft_id'], 'confirm': True, 'expected_text': 'reply',
                'expected_chat_id': conversation, 'expected_attachments': preview['expected_attachments']}
        result = surface.dispatch('userio.messages.send', args)
        if mode == 'sent':
            assert result['sent']
            assert surface.dispatch('userio.messages.send', args)['sent']
        elif mode == 'refused':
            assert not result['ok']
            assert store.draft(preview['draft_id']).status == 'proposed'
        else:
            assert not result['ok']
            assert store.draft(preview['draft_id']).status == 'sending'
            assert not surface.dispatch('userio.messages.send', args)['ok']
            reconcile = surface.dispatch('userio.draft.reconcile_delivery', args)
            assert not reconcile.get('retry_allowed', False)
        assert len(calls) == 1 and calls[0]['operation'] == 'reply'
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
