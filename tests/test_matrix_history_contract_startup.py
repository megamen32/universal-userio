"""Public MCP and v1 fixture exercise account-bound stored history."""
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.store import SQLiteUserIOStore


def test_public_history_over_registered_http_and_local_connector(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'matrix:fixture'
    store.register_account(account_id=account, provider='matrix', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    for i in range(3):
        store.ingest(InboxMessage('matrix', f'message-{i}', 'room', f'text-{i}', i + 1),
                     conversation_id='room', policy=ConversationPolicy('fixture'), account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_only', 'chats': [{'conversation_id': 'room', 'access': 'read_only'}]}])['token']
    events = []
    state = {'denied': False, 'history': True, 'auth_status': 0}
    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def send(self, payload):
            data = json.dumps(payload).encode(); self.send_response(200); self.end_headers(); self.wfile.write(data)
        def do_GET(self):
            assert self.headers['Authorization'] == 'Bearer fixture-token'
            if state['auth_status']:
                self.send_response(state['auth_status']); self.end_headers(); return
            events.append('discover'); self.send({'version': 1, 'capabilities': ['history'] if state['history'] else ['react']})
        def do_POST(self):
            assert self.headers['Authorization'] == 'Bearer fixture-token'
            req = json.loads(self.rfile.read(int(self.headers['Content-Length']))); events.append(req)
            result = {'version': 1, 'request_id': req['request_id']}
            if state['denied']:
                self.send({**result, 'ok': False, 'error': {'code': 'forbidden'}}); return
            assert req['operation'] == 'history' and req['account_ref'] == account
            cursor = req['input']['cursor']
            self.send({**result, 'ok': True, 'result': {'schema': 'userio.messenger.v1',
                'account_ref': account, 'conversation_id': 'room', 'messages': [{'text': 'older' if cursor else 'newer'}],
                'next_cursor': '' if cursor else 'fixture-cursor', 'partial': True, 'fresh': False,
                'mode': 'stored', 'more_stored': not cursor}})
    server = ThreadingHTTPServer(('127.0.0.1', 0), Fixture)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    token_file = tmp_path / 'fixture-token'; token_file.write_text('fixture-token')
    http = {'user_id': owner, 'account_ref': account, 'url': f'http://127.0.0.1:{server.server_port}',
            'token_file': str(token_file)}
    local = {'user_id': owner, 'account_ref': account, 'adapter': 'matrix'}
    def run(bindings):
        with socket.socket() as sock: sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
        env = {'PATH': os.environ['PATH'], 'PYTHONPATH': str(Path(__file__).parents[1] / 'src'),
               'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
               'USERIO_API_TOKEN': 'fixture-service', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
               'USERIO_AI_TOKEN': 'fixture-ai', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
               'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'USERIO_CONNECTORS_V1': json.dumps(bindings)}
        proc = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-m', 'universal_userio.runtime'],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        def call(cursor='', conversation='room'):
            body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {
                'name': 'userio.messenger.history', 'arguments': {'account_ref': account,
                'conversation_id': conversation, 'limit': 1, 'cursor': cursor}}}
            req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                          headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
            with urlopen(req, timeout=2) as response: return json.load(response)['result']['structuredContent']
        try:
            for _ in range(150):
                try: first = call(); break
                except URLError:
                    if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                    time.sleep(.02)
            else: raise AssertionError('runtime startup failed')
            return first, call(first.get('next_cursor', '')), call(conversation='foreign')
        finally:
            proc.send_signal(signal.SIGINT); proc.wait(timeout=10); proc.stderr.close()
    try:
        first, second, denied = run([http])
        assert first['messages'][0]['text'] == 'newer' and second['messages'][0]['text'] == 'older'
        assert not denied['ok'] and len([e for e in events if isinstance(e, dict)]) == 2
        state['denied'] = True
        assert not run([http])[0]['ok']
        state['denied'] = False
        assert not run([http, http])[0]['ok']
        state['history'] = False
        first, second, denied = run([http])
        assert first['messages'][0]['text'] == 'text-2' and second['messages'][0]['text'] == 'text-1'
        assert not denied['ok']
        dead = {**http, 'url': 'http://127.0.0.1:1'}
        assert not run([http, dead])[0]['ok']
        state['history'] = True
        for status in (401, 403):
            state['auth_status'] = status
            assert not run([http])[0]['ok']
        state['auth_status'] = 0
        for bindings in ([local], []):
            first, second, denied = run(bindings)
            assert first['messages'][0]['text'] == 'text-2'
            assert second['messages'][0]['text'] == 'text-1'
            assert first['mode'] == second['mode'] == 'stored' and not denied['ok']
        with store._lock:
            assert store._connection.execute('SELECT COUNT(*) FROM messages WHERE seen_at IS NOT NULL').fetchone()[0] == 0
    finally:
        server.shutdown(); thread.join(); server.server_close()
