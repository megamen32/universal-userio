"""Offline runtime proof for local account action selection."""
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


def test_local_dion_reply_selects_registered_factory(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, account = store.owner().user_id, 'dion:fixture:user'
    store.register_account(account_id=account, provider='dion', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='connector:fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('dion', account + '|room:source', 'peer', 'hello', 1,
                              peer_id='room'), route_id='dion', account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture')['token']; store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
    events = tmp_path / 'events'
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': os.path.join(os.getcwd(), 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(tmp_path / 'state.sqlite'),
           'USERIO_API_TOKEN': 'fixture', 'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1',
           'USERIO_AI_TOKEN': 'fixture', 'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
           'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'), 'EVENT_FILE': str(events)}
    script = """import json,os
from universal_userio import runtime,messenger_dion,connector_contract
def execute(self,e):
 with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['effect',e['account_ref'],e['peer_id'],e['action']])+'\\n')
 return {'account_ref':e['account_ref'],'peer_id':e['peer_id'],'provider_message_id':'message','receipt':'fixture'}
messenger_dion.DionMessengerProvider.execute=execute
if hasattr(connector_contract.ConnectorRegistry,'select_local_messenger'):
 original=connector_contract.ConnectorRegistry.select_local_messenger
 def select(self,*args):
  result=original(self,*args)
  if result is not None:
   with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps(['selected',args[1]])+'\\n')
  return result
 connector_contract.ConnectorRegistry.select_local_messenger=select
runtime.main()
"""
    proc = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', script],
                            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    def call(name, args):
        body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.messenger.' + name, 'arguments': args}}
        req = Request(f'http://127.0.0.1:{port}/mcp', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response: return json.load(response)['result']['structuredContent']
    try:
        args = {'account_ref': account, 'conversation_id': chat, 'source_message_id': account+'|room:source',
                'action': 'reply', 'payload': {'text': 'fixture reply'}, 'request_id': 'dion-local-action-0001'}
        for _ in range(150):
            try: proposal = call('propose', args); break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert proposal['ok'], proposal
        action = proposal['action']
        result = call('approve', {'action_id': action['id'], 'expected_hash': action['hash'], 'confirm': True})
        assert result['ok'], result
        rows = [json.loads(line) for line in events.read_text().splitlines()]
        assert ['selected', account] in rows
        assert rows.count(['effect', account, 'room', 'reply']) == 1
    finally:
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10); proc.stderr.close()
