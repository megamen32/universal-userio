"""Synthetic approved VK replies through the public HTTP MCP endpoint."""
import json
import os
import signal
import socket
import subprocess
import sys
import time
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_unregistered_vk_reply_uses_account_connector(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'vk:42'
    store.register_account(account_id=account, provider='vk', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='connector:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('vk', 'fixture', 'peer', 'hello', 1, peer_id='7'),
                              route_id='vk', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_write', 'chats': None}])['token']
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
from universal_userio import account_connections, runtime
class Client:
 def identity(self): return 42
 def send(self, peer, body, random_id):
  with open(os.environ['EVENT_FILE'],'a') as f: f.write(json.dumps(['send',peer,body])+'\\n')
  if body=='unknown': raise OSError('response lost')
  return '123'
account_connections._vk_personal_client=lambda *a, **kw:(Client(),42)
try:
 from universal_userio.vk_reply_connector import VKReplyConnector
 original=VKReplyConnector.execute
 def execute(self, request):
  with open(os.environ['EVENT_FILE'],'a') as f: f.write(json.dumps(['connector',request['account_ref'],request['input']['peer_ref']])+'\\n')
  return original(self, request)
 VKReplyConnector.execute=execute
except ImportError: pass
runtime.main()
"""
    proc = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def call(name, args):
        body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': name, 'arguments': args}}
        req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response:
            return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try:
                draft = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'reply',
                             'request_id': 'vk-connector-draft-0001'})
                break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert draft['ok'], draft
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'reply',
                'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', {**args, 'expected_text': 'wrong'})['ok']
        assert not events.exists()
        assert call('userio.messages.send', args)['sent']
        assert call('userio.messages.send', args)['sent']
        assert [json.loads(line) for line in events.read_text().splitlines()] == [
            ['connector', account, '7'], ['send', 7, 'reply']]
        unknown = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'unknown',
                       'request_id': 'vk-connector-unknown-0001'})
        assert unknown['ok'], unknown
        unknown_args = {'draft_id': unknown['draft_id'], 'confirm': True, 'expected_text': 'unknown',
                        'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', unknown_args)['ok']
        proc.send_signal(signal.SIGINT); proc.wait(timeout=10); proc.stderr.close()
        proc = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        for _ in range(150):
            try:
                again = call('userio.messages.send', unknown_args)
                break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime restart failed')
        assert not again['ok'], again
        assert [json.loads(line) for line in events.read_text().splitlines()] == [
            ['connector', account, '7'], ['send', 7, 'reply'],
            ['connector', account, '7'], ['send', 7, 'unknown']]
    finally:
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10); proc.stderr.close()
