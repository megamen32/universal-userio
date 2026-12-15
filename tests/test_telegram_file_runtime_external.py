"""Synthetic file action through the real HTTP MCP runtime."""
import base64
import hashlib
import json
import os
import signal
import socket
import subprocess
import sys
import time
import pytest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_local_file_action_uses_capability_registry(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account, peer = store.owner().user_id, 'telegram:fixture', '700'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture')
    service = UserIOService(store, None, None)
    source = account + '|' + peer + ':77'
    chat, _ = service.receive(InboxMessage('telegram', source, '42', 'hello', 1, peer_id=peer),
                              route_id='telegram', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture')['token']
    readonly = PersonalTokens(store).create(owner, 'readonly', scope='read_only')['token']
    foreign, _ = store.create_user('foreign-fixture', 'fixture-password')
    foreign_token = PersonalTokens(store).create(foreign.user_id, 'foreign')['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
    events = tmp_path / 'events'
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'EVENT_FILE': str(events)}
    script = """import json, os
from universal_userio import runtime, connector_contract
class Outbox:
 def send_file(self, **kw):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['file',kw['account_ref'],kw['chat_id'],kw['filename'],kw['mime_type'],kw['sha256'],kw['data'].decode()])+'\\n')
  return {'ok':True,'account_id':kw['account_ref'],'peer_id':kw['chat_id'],'message_id':'78','size':len(kw['data']),'sha256':kw['sha256'],'date':1}
runtime.telegram_outbox_from_env=lambda *a,**kw:Outbox()
original=connector_contract.ConnectorRegistry.select
def select(self,user,account,operation):
 if operation=='file':
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['selected',account,operation])+'\\n')
 return original(self,user,account,operation)
connector_contract.ConnectorRegistry.select=select
runtime.main()
"""
    proc = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def call(name, args, auth=token):
        body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.messenger.' + name, 'arguments': args}}
        req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + auth, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response:
            return json.load(response)['result']['structuredContent']
    try:
        data = b'disposable fixture'
        common = {'account_ref': account, 'conversation_id': chat, 'source_message_id': source}
        upload_args = {**common, 'filename': 'fixture.txt', 'mime_type': 'text/plain',
                       'data_base64': base64.b64encode(data).decode(),
                       'sha256': hashlib.sha256(data).hexdigest(), 'request_id': 'fixture-stage-file-0001'}
        for _ in range(150):
            try: uploaded = call('upload', upload_args); break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert uploaded['ok'], uploaded
        assert not call('upload', upload_args, readonly)['ok']
        assert not call('upload', upload_args, foreign_token)['ok']
        assert not call('upload', {**upload_args, 'account_ref': 'telegram:other'})['ok']
        assert not call('upload', {**upload_args, 'request_id': 'fixture-file-wrong-hash',
                                   'sha256': '0' * 64})['ok']
        assert not events.exists()
        proposed = call('propose', {**common, 'action': 'file',
                        'payload': {'upload_id': uploaded['upload']['upload_id']},
                        'request_id': 'fixture-file-action-0001'})
        assert proposed['ok'], proposed
        action = proposed['action']
        assert not call('approve', {'action_id': action['id'], 'expected_hash': '0' * 64, 'confirm': True})['ok']
        assert not events.exists()
        approved = call('approve', {'action_id': action['id'], 'expected_hash': action['hash'], 'confirm': True})
        assert approved['ok'], approved
        assert call('approve', {'action_id': action['id'], 'expected_hash': action['hash'], 'confirm': True})['ok']
        lines = [json.loads(line) for line in events.read_text().splitlines()]
        assert lines[-2:] == [['selected', account, 'file'],
                              ['file', account, peer, 'fixture.txt', 'text/plain',
                               hashlib.sha256(data).hexdigest(), data.decode()]]
    finally:
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10); proc.stderr.close()


@pytest.mark.parametrize('mode', ['substitution', 'refusal', 'unknown'])
def test_file_runtime_binding_and_recovery(tmp_path, mode):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'telegram:fixture'
    peer = {'substitution': '701', 'refusal': '702', 'unknown': '703'}[mode]
    source = account + '|' + peer + ':77'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('telegram', source, '42', 'hello', 1, peer_id=peer),
                              route_id='telegram', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture')['token']; store.close()
    events = tmp_path / 'events'
    class Connector(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_GET(self):
            self.send_response(200); self.end_headers()
            self.wfile.write(json.dumps({'version': 1, 'capabilities': ['file', 'file_upload']}).encode())
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            with events.open('a') as f: f.write(json.dumps(['connector', request['operation']]) + '\n')
            self.send_response(200); self.end_headers()
            self.wfile.write(json.dumps({'version': 1, 'request_id': request['request_id'], 'ok': False,
                                         'error': {'code': 'forbidden', 'effect': 'none'}}).encode())
    server = ThreadingHTTPServer(('127.0.0.1', 0), Connector)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'EVENT_FILE': str(events), 'MODE': mode}
    if mode == 'refusal':
        key = tmp_path / 'key'; key.write_text('fixture')
        env['USERIO_CONNECTORS_V1'] = json.dumps([{'user_id': owner, 'account_ref': account,
            'url': f'http://127.0.0.1:{server.server_port}', 'token_file': str(key)}])
    script = """import json,os
from universal_userio import runtime
class Outbox:
 def send_file(self, **kw):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['local',kw['chat_id'],kw['data'].decode()])+'\\n')
  if os.environ['MODE']=='unknown':raise TimeoutError('response lost')
  return {'ok':True,'account_id':kw['account_ref'],'peer_id':kw['chat_id'],'message_id':'78','size':len(kw['data']),'sha256':kw['sha256'],'date':1}
runtime.telegram_outbox_from_env=lambda *a,**kw:Outbox()
runtime.main()
"""
    def start():
        return subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def stop(proc):
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10); proc.stderr.close()
    def call(name, args):
        body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.messenger.' + name, 'arguments': args}}
        req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response: return json.load(response)['result']['structuredContent']
    def ready(proc, name, args):
        for _ in range(150):
            try: return call(name, args)
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        raise AssertionError('runtime startup failed')
    proc = start()
    try:
        data = b'original disposable bytes'
        common = {'account_ref': account, 'conversation_id': chat, 'source_message_id': source}
        upload_args = {**common, 'filename': 'fixture.txt', 'mime_type': 'text/plain',
                       'data_base64': base64.b64encode(data).decode(),
                       'sha256': hashlib.sha256(data).hexdigest(), 'request_id': 'fixture-stage-file-0001'}
        upload = ready(proc, 'upload', upload_args); assert upload['ok'], upload
        proposal = call('propose', {**common, 'action': 'file',
            'payload': {'upload_id': upload['upload']['upload_id']}, 'request_id': 'fixture-file-action-0001'})
        assert proposal['ok'], proposal
        action = proposal['action']
        args = {'action_id': action['id'], 'expected_hash': action['hash'], 'confirm': True}
        if mode == 'substitution':
            changed = b'replacement disposable bytes'
            result = call('upload', {**upload_args, 'data_base64': base64.b64encode(changed).decode(),
                'sha256': hashlib.sha256(changed).hexdigest()})
            assert not result['ok'], result
        result = call('approve', args)
        if mode == 'substitution':
            assert result['ok'], result
            assert [json.loads(x) for x in events.read_text().splitlines()] == [['local', peer, data.decode()]]
        elif mode == 'refusal':
            assert not result['ok'], result
            assert [json.loads(x) for x in events.read_text().splitlines()] == [['connector', 'file']]
        else:
            assert not result['ok'], result
            stop(proc); proc = start()
            assert not ready(proc, 'approve', args)['ok']
            assert [json.loads(x) for x in events.read_text().splitlines()] == [['local', peer, data.decode()]]
    finally:
        stop(proc); server.shutdown(); thread.join(); server.server_close()
