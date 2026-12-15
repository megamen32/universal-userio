"""Offline public MCP proof for account-bound Gmail replies."""
import json
import os
import signal
import socket
import subprocess
import sys
import time
import pytest
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.mark.parametrize('history_only', [False, True])
def test_gmail_reply_selects_connector_and_never_retries_unknown(tmp_path, history_only):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'gmail-fixture'
    store.register_account(account_id=account, provider='gmail', display_name='owner@example.test',
                           can_read=True, can_reply=True, credential_ref='himalaya:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('gmail:fixture', 'message-1', 'peer@example.test',
                              'hello', 1, peer_id='peer@example.test'),
                              route_id='gmail-read-only', account_ref=account)
    tokens = PersonalTokens(store)
    token = tokens.create(owner, 'write', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_write', 'chats': None}])['token']
    readonly = tokens.create(owner, 'read', scope='scoped_messenger', grants=[
        {'account_ref': account, 'access': 'read_only', 'chats': None}])['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
    events = tmp_path / 'events'
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'EVENT_FILE': str(events)}
    if history_only:
        env['USERIO_CONNECTORS_V1'] = json.dumps([{'user_id': owner, 'account_ref': account,
                                                     'adapter': 'matrix'}])
    script = """import json, os
from universal_userio import adapters, runtime
def send(self, **kw):
 with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['send',kw['account'],kw['recipient'],kw['message_id'],kw['body']])+'\\n')
 if kw['body']=='unknown':raise TimeoutError('lost')
 return 'himalaya:fixture:'+kw['draft_id']
adapters.HimalayaGmailOutbox.send_reply=send
try:
 from universal_userio.gmail_reply_connector import GmailReplyConnector
 original=GmailReplyConnector.execute
 def execute(self, request):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['connector',request['account_ref'],request['input']['peer_ref']])+'\\n')
  return original(self,request)
 GmailReplyConnector.execute=execute
except ImportError:pass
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
                      'request_id': 'gmail-connector-draft-0001'})
        assert draft['ok'], draft
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'reply',
                'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', args, readonly)['ok']
        assert not call('userio.messages.send', {**args, 'expected_text': 'wrong'})['ok']
        assert not events.exists()
        sent = call('userio.messages.send', args)
        if history_only:
            assert not sent['ok'], sent
            assert not events.exists()
            return
        assert sent['delivery_status'] == 'smtp_accepted', sent
        assert call('userio.messages.send', args)['delivery_status'] == 'smtp_accepted'
        assert [json.loads(line) for line in events.read_text().splitlines()] == [
            ['connector', account, 'peer@example.test'], ['send', 'fixture', 'peer@example.test', 'message-1', 'reply']]
        unknown = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'unknown',
                       'request_id': 'gmail-connector-unknown-0001'})
        unknown_args = {**args, 'draft_id': unknown['draft_id'], 'expected_text': 'unknown'}
        assert not call('userio.messages.send', unknown_args)['ok']
        stop(proc); proc = start()
        assert not ready(proc, 'userio.messages.send', unknown_args)['ok']
        assert len(events.read_text().splitlines()) == 4
    finally:
        stop(proc)
