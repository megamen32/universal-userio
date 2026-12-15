"""Public MCP proof of account-bound ChatGPT approved replies, offline."""
import json
import os
import signal
import socket
import subprocess
import sys
import time
from urllib.error import URLError
from urllib.request import Request, urlopen
import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.mark.parametrize('account_readonly', [False, True])
def test_chatgpt_public_reply_uses_account_connector(tmp_path, account_readonly):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'chatgpt:fixture'
    store.register_account(account_id=account, provider='chatgpt', display_name='fixture',
                           can_read=True, can_reply=not account_readonly, credential_ref='chatgpt-session:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage(account, 'message', 'thread', 'hello', 1, peer_id='thread'),
                              route_id='chatgpt', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture')['token']
    readonly = PersonalTokens(store).create(owner, 'read', scope='read_only')['token']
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
from universal_userio import adapters, runtime
def send(self, **kw):
 with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['send',kw['account_ref'],kw['chat_ref'],kw['body']])+'\\n')
 if kw['body']=='unknown':raise TimeoutError('lost')
 return 'fixture-receipt'
adapters.ChatGPTWebOutbox.send_reply=send
try:
 from universal_userio.chatgpt_reply_connector import ChatGPTReplyConnector
 original=ChatGPTReplyConnector.execute
 def execute(self, request):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['connector',request['account_ref'],request['input']['peer_ref']])+'\\n')
  return original(self,request)
 ChatGPTReplyConnector.execute=execute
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
                      'request_id': 'chatgpt-connector-draft-0001'})
        if account_readonly:
            assert not draft['ok'], draft
            assert not events.exists()
            return
        assert draft['ok'], draft
        args = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'reply',
                'expected_chat_id': chat, 'expected_attachments': []}
        assert not call('userio.messages.send', args, readonly)['ok']
        assert not call('userio.messages.send', args, foreign_token)['ok']
        assert not call('userio.messages.send', {**args, 'expected_text': 'wrong'})['ok']
        assert not events.exists()
        sent = call('userio.messages.send', args)
        assert sent['sent'], sent
        assert call('userio.messages.send', args)['sent']
        assert [json.loads(line) for line in events.read_text().splitlines()] == [
            ['connector', account, 'thread'], ['send', 'fixture', 'thread', 'reply']]
        unknown = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'unknown',
                       'request_id': 'chatgpt-connector-unknown-0001'})
        unknown_args = {**args, 'draft_id': unknown['draft_id'], 'expected_text': 'unknown'}
        assert not call('userio.messages.send', unknown_args)['ok']
        stop(proc); proc = start()
        assert not ready(proc, 'userio.messages.send', unknown_args)['ok']
        assert len(events.read_text().splitlines()) == 4
    finally:
        stop(proc)


def test_explicit_readonly_account_never_uses_legacy(tmp_path):
    from universal_userio.connector_draft import prepare
    store = SQLiteUserIOStore(tmp_path / 'readonly.sqlite')
    owner, account = store.owner().user_id, 'chatgpt:fixture'
    store.register_account(account_id=account, provider='chatgpt', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='chatgpt-session:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage(account, 'message', 'thread', 'hello', 1, peer_id='thread'),
                              route_id='chatgpt', account_ref=account)
    with pytest.raises(ValueError, match='account_reply_unavailable'):
        prepare(service, None, store.conversation(chat, user_id=owner), owner)
