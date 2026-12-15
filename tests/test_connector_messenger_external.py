"""Synthetic MCP consumer of the existing Messenger policy and connector transport."""
import json
import base64
import hashlib
from dataclasses import replace
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_synthetic_safe_action_receipt_and_unknown(tmp_path):
    calls = []
    state = {'unknown': False, 'wrong_id': False}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_GET(self):
            assert self.headers['Authorization'] == 'Bearer test-token'
            self.reply({'version': 1, 'capabilities': ['react', 'reply', 'file', 'file_upload', 'download']})
        def do_POST(self):
            assert self.headers['Authorization'] == 'Bearer test-token'
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            envelope = request['input']
            if request['operation'] == 'download':
                self.reply({'version': 1, 'request_id': request['request_id'], 'ok': True,
                            'effect': 'accepted', 'result': {'data_base64': 'dGVzdA=='}})
                return
            self.reply({'version': 1, 'request_id': 'wrong' if state['wrong_id'] else request['request_id'], 'ok': not state['unknown'],
                **({'error': {'code': 'unknown', 'effect': 'unknown'}} if state['unknown'] else
                   {'effect': 'accepted', 'result': {'account_ref': request['account_ref'],
                    'peer_id': envelope['peer_id'], 'receipt': 'synthetic', 'provider_message_id': '123'}})})
        def reply(self, body):
            data = json.dumps(body).encode()
            self.send_response(200)
            self.end_headers()
            self.wfile.write(data)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path / 'db')
        service = UserIOService(store, object(), object())
        store.register_account(account_id='test-account', provider='unseen', display_name='Test',
                               can_read=True, can_reply=True, credential_ref='synthetic')
        cid, _ = service.receive(InboxMessage('unseen', 'message-1', 'Test', 'source', 1,
            peer_id='peer'), route_id='unseen', account_ref='test-account')
        from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
        service.connector_registry = ConnectorRegistry({(store.owner().user_id, 'test-account'):
            [HttpConnector(f'http://127.0.0.1:{server.server_port}', token='test-token')]})
        surface = UserIOMcpSurface(store, service)
        def call(name, args):
            return json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.messenger.' + name, 'arguments': args}})['result']['structuredContent']
        registry = service.connector_registry
        service.connector_registry = ConnectorRegistry({(store.owner().user_id, 'test-account'):
            [HttpConnector('http://127.0.0.1:1', token='test-token', timeout=0.1)]})
        offline = call('history', {'account_ref': 'test-account', 'conversation_id': cid})
        assert offline['ok'] and offline['messages']
        service.connector_registry = registry
        args = {'account_ref': 'test-account', 'conversation_id': cid, 'source_message_id': 'message-1',
                'action': 'react', 'payload': {'emoji': '👍'}, 'request_id': 'synthetic-react-00001'}
        assert not surface.dispatch('userio.messenger.safe_action', args,
                                    principal=replace(store.owner(), read_only=True))['ok']
        assert not calls
        result = call('safe_action', args)
        assert result.get('action', {}).get('status') == 'accepted', result
        assert len(calls) == 1 and calls[0]['operation'] == 'react'
        assert call('safe_action', args)['action']['status'] == 'accepted'
        assert len(calls) == 1
        reply = {**args, 'action': 'reply', 'payload': {'text': 'synthetic'}, 'request_id': 'synthetic-reply-00001'}
        proposal = call('propose', reply)['action']
        assert len(calls) == 1
        approval = {'action_id': proposal['id'], 'expected_hash': proposal['hash'], 'confirm': True}
        assert call('approve', approval)['action']['status'] == 'accepted'
        assert call('approve', approval)['action']['status'] == 'accepted'
        assert len(calls) == 2 and calls[-1]['operation'] == 'reply'
        data = b'synthetic file'
        upload = call('upload', {'account_ref': 'test-account', 'conversation_id': cid,
            'source_message_id': 'message-1', 'filename': 'test.txt', 'mime_type': 'text/plain',
            'data_base64': base64.b64encode(data).decode(), 'sha256': hashlib.sha256(data).hexdigest(),
            'request_id': 'synthetic-upload-0001'})
        assert upload['ok'], upload
        file_action = call('propose', {**reply, 'action': 'file', 'payload': {'upload_id': upload['upload']['upload_id']},
                                      'request_id': 'synthetic-file-00001'})['action']
        assert len(calls) == 2
        assert call('approve', {'action_id': file_action['id'], 'expected_hash': file_action['hash'],
                                'confirm': True})['action']['status'] == 'accepted'
        assert calls[-1]['operation'] == 'file'
        assert base64.b64decode(calls[-1]['input']['upload_data_base64']) == data
        media = call('media', {'account_ref': 'test-account', 'conversation_id': cid,
                              'message_id': 'message-1', 'attachment_index': 0})
        assert media['content']['data_base64'] == 'dGVzdA=='
        state['unknown'] = True
        result = call('safe_action', {**args, 'request_id': 'synthetic-react-00002'})
        assert not result['ok']
        count = len(calls)
        call('safe_action', {**args, 'request_id': 'synthetic-react-00002'})
        assert len(calls) == count
        state['unknown'], state['wrong_id'] = False, True
        bad = {**args, 'request_id': 'synthetic-react-00003'}
        assert not call('safe_action', bad)['ok']
        count = len(calls)
        call('safe_action', bad)
        assert len(calls) == count
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
