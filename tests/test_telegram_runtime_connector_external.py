"""Local runtime MCP with synthetic registered Telegram v1 connector."""
import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_registered_telegram_connector_no_outbox_fallback(tmp_path):
    events = []
    class Connector(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def respond(self, obj):
            self.send_response(200); self.end_headers(); self.wfile.write(json.dumps(obj).encode())
        def do_GET(self): self.respond({'version': 1, 'capabilities': ['reply']})
        def do_POST(self):
            req = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            events.append(req)
            if req['input']['text'] == 'refuse':
                return self.respond({'version': 1, 'request_id': req['request_id'], 'ok': False,
                                     'error': {'code': 'forbidden', 'effect': 'none'}})
            if req['input']['text'] == 'unknown':
                self.connection.shutdown(socket.SHUT_RDWR); self.connection.close(); return
            self.respond({'version': 1, 'request_id': req['request_id'], 'ok': True,
                          'result': {'status': 'sent', 'peer_ref': req['input']['peer_ref'],
                                     'message_ref': 'fixture-receipt'}})
    server = ThreadingHTTPServer(('127.0.0.1', 0), Connector)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'telegram:fixture'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('telegram', 'fixture-message', 'fixture-chat', 'hello', 1,
                              peer_id='fixture-peer'), route_id='telegram', account_ref=account)
    tokens = PersonalTokens(store)
    token = tokens.create(owner, 'write', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_write', 'chats': None}])['token']
    readonly = tokens.create(owner, 'read', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_only', 'chats': None}])['token']
    store.close()
    token_file = tmp_path / 'connector-token'; token_file.write_text('fixture')
    marker = tmp_path / 'outbox'
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'OUTBOX_FILE': str(marker),
           'USERIO_CONNECTORS_V1': json.dumps([{'user_id': owner, 'account_ref': account,
               'url': f'http://127.0.0.1:{server.server_port}', 'token_file': str(token_file)}])}
    script = """import os
from universal_userio import runtime
class Outbox:
 def send_reply(self, **kwargs):
  open(os.environ['OUTBOX_FILE'],'a').write('unexpected')
  return 'unexpected'
runtime.telegram_outbox_from_env=lambda *a,**kw:Outbox()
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
        for text in ('reply', 'refuse', 'unknown'):
            draft = ready(proc, 'userio.messages.prepare', {'conversation_id': chat, 'text': text,
                          'request_id': 'telegram-runtime-fixture-' + text})
            assert draft['ok'], draft
            args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': text,
                    'expected_chat_id': chat, 'expected_attachments': []}
            assert not call('userio.messages.send', args, readonly)['ok']
            assert not call('userio.messages.send', {**args, 'expected_text': 'wrong'})['ok']
            result = call('userio.messages.send', args)
            if text == 'reply':
                assert result['sent'], result
                assert call('userio.messages.send', args)['sent']
            else:
                assert not result['ok'], result
            if text == 'unknown':
                stop(proc); proc = start()
                assert not ready(proc, 'userio.messages.send', args)['ok']
        assert [event['input']['text'] for event in events] == ['reply', 'refuse', 'unknown']
        assert all(event['account_ref'] == account and event['input']['peer_ref'] == 'fixture-peer' for event in events)
        assert not marker.exists()
    finally:
        stop(proc); server.shutdown(); thread.join(); server.server_close()
