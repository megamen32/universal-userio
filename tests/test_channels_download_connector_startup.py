"""Public MCP download through a disposable v1 HTTP connector."""
import base64
import hashlib
import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.store import SQLiteUserIOStore


def test_download_v1_through_normal_startup(tmp_path):
    calls = []
    state = {'error': False, 'corrupt': False, 'partial': False, 'capabilities': ['download']}
    data = b'synthetic attachment'
    digest = hashlib.sha256(data).hexdigest()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def reply(self, payload):
            raw = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header('Content-Length', str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)
        def do_GET(self):
            self.reply({'version': 1, 'capabilities': state['capabilities']})
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            if state['error']:
                self.reply({'version': 1, 'request_id': request['request_id'], 'ok': False,
                            'error': {'code': 'forbidden', 'effect': 'none'}})
                return
            self.reply({'version': 1, 'request_id': request['request_id'], 'ok': True, 'effect': 'accepted',
                        'result': {'kind': 'file', 'status': 'ready', 'filename': 'fixture.txt',
                                   'mimeType': 'text/plain', 'bytes': len(data), 'sha256': '0' * 64 if state['corrupt'] else digest,
                                   'dataBase64': base64.b64encode(data).decode(), 'partial': state['partial']}})

    connector = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=connector.serve_forever, daemon=True)
    thread.start()
    db = tmp_path / 'fixture.sqlite'
    store = SQLiteUserIOStore(db)
    owner = store.owner().user_id
    account = 'telegram:12345'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    from universal_userio.service import UserIOService
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('telegram', '42:7', 'fixture', 'fixture', 1, peer_id='42',
        attachments=({'kind': 'document', 'filename': 'fixture.txt', 'content_type': 'text/plain', 'size': len(data)},)),
        route_id='telegram', account_ref=account)
    message = account + '|42:7'
    service.receive(InboxMessage('telegram', '42:8', 'fixture', 'fixture', 2, peer_id='42',
        attachments=({'kind': 'document', 'filename': 'fixture.txt', 'content_type': 'text/plain', 'size': len(data)},)),
        route_id='telegram', account_ref=account)
    with store._connection:
        store._connection.execute('UPDATE messages SET message_id=? WHERE message_id=?', ('42:8', account + '|42:8'))
        store._connection.execute('UPDATE message_attachments SET message_id=? WHERE message_id=?', ('42:8', account + '|42:8'))
    scoped_token = PersonalTokens(store).create(owner, 'fixture', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_only', 'chats': [{'conversation_id': chat, 'access': 'read_only'}]}])['token']
    store.register_account(account_id='telegram:other', provider='telegram', display_name='other',
                           can_read=True, can_reply=False, credential_ref='fixture')
    other_token = PersonalTokens(store).create(owner, 'other', scope='scoped_messenger', grants=[
        {'account_ref': 'telegram:other', 'access': 'read_only', 'chats': None}])['token']
    token_file = tmp_path / 'connector-token'
    token_file.write_text('fixture-token')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': str(Path(__file__).parents[1] / 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(db), 'USERIO_API_TOKEN': 'fixture-service',
           'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1', 'USERIO_AI_TOKEN': 'fixture-ai',
           'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port), 'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'),
           'USERIO_CONNECTORS_V1': json.dumps([{'user_id': owner, 'account_ref': account,
               'url': f'http://127.0.0.1:{connector.server_port}', 'token_file': str(token_file)}])}
    process = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-m', 'universal_userio.runtime'], env=env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def call(name, arguments, token='fixture-service', full=False):
        body = json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                           'params': {'name': name, 'arguments': arguments}}).encode()
        req = Request(f'http://127.0.0.1:{port}/mcp', data=body,
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response:
            result = json.load(response)['result']
            return result if full else result['structuredContent']
    try:
        for _ in range(150):
            try:
                media = call('userio.messenger.media', {'account_ref': account, 'conversation_id': chat,
                             'message_id': message, 'attachment_index': 0})
                break
            except URLError:
                if process.poll() is not None: raise AssertionError(process.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('application did not start')
        assert media['ok'], media
        result = call('userio.channels.download', {'file_ref': 'telegram:' + message})
        assert result['ok'], result
        assert base64.b64decode(result['file']['data']) == data
        assert result['file']['sha256'] == media['content']['sha256'] == digest
        assert base64.b64decode(media['content']['dataBase64']) == data
        assert media['provider_read_acknowledged'] is False
        assert len(calls) == 2 and all(c['operation'] == 'download' for c in calls)
        legacy_form = call('userio.channels.download', {'file_ref': message})
        assert legacy_form['ok'] and base64.b64decode(legacy_form['file']['data']) == data
        legacy_id = call('userio.channels.download', {'file_ref': 'telegram:42:8'})
        assert legacy_id['ok'] and base64.b64decode(legacy_id['file']['data']) == data
        resource = call('userio.channels.download', {'file_ref': 'telegram:' + message, 'mode': 'mcp_resource', 'include_images': False}, full=True)
        assert resource['structuredContent']['ok'] and resource['structuredContent']['file']['sha256'] == digest
        embedded = next(x['resource'] for x in resource['content'] if x['type'] == 'resource')
        assert embedded['uri'] == 'userio://attachment/' + digest and base64.b64decode(embedded['blob']) == data
        scoped = call('userio.channels.download', {'file_ref': 'telegram:' + message}, token=scoped_token)
        assert scoped['ok'] and base64.b64decode(scoped['file']['data']) == data
        before = len(calls)
        assert not call('userio.channels.download', {'file_ref': 'telegram:' + account + '|42:999'}, token=scoped_token)['ok']
        assert not call('userio.channels.download', {'file_ref': 'telegram:' + message}, token=other_token)['ok']
        assert len(calls) == before
        for field in ('error', 'corrupt', 'partial'):
            state[field] = True
            before = len(calls)
            assert not call('userio.channels.download', {'file_ref': 'telegram:' + message})['ok']
            assert len(calls) == before + 1
            state[field] = False
        state['capabilities'] = []
        before = len(calls)
        assert not call('userio.channels.download', {'file_ref': 'telegram:' + message})['ok']
        assert len(calls) == before
    finally:
        process.send_signal(signal.SIGINT)
        process.wait(timeout=10)
        process.stderr.close()
        connector.shutdown()
        thread.join()
        connector.server_close()
