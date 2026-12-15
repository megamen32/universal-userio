"""Public MCP against a disposable, normally started UserIO process."""

import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import time
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.store import SQLiteUserIOStore
import pytest


def test_real_startup_with_trusted_local_binding_and_scopes(tmp_path):
    db = tmp_path / 'fixture.sqlite'
    store = SQLiteUserIOStore(db)
    owner = store.owner().user_id
    for ref in ('matrix:fixture-a', 'matrix:fixture-b'):
        store.register_account(account_id=ref, provider='matrix', display_name=ref,
                               can_read=True, can_reply=False, credential_ref='fixture')
    for chat, account in [('room-a', 'matrix:fixture-a'), ('room-hidden', 'matrix:fixture-a'),
                          ('room-other', 'matrix:fixture-b')]:
        store.ingest(InboxMessage('matrix', 'message-' + chat, chat, 'fixture ' + chat, 1),
                     conversation_id=chat, policy=ConversationPolicy('fixture'), account_ref=account)
    token = PersonalTokens(store).create(owner, 'fixture', scope='scoped_messenger', grants=[
        {'account_ref': 'matrix:fixture-a', 'access': 'read_only',
         'chats': [{'conversation_id': 'room-a', 'access': 'read_only'}]}])['token']
    binding = {'user_id': owner, 'account_ref': 'matrix:fixture-a', 'adapter': 'matrix'}

    def run(registrations):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        env = {'PATH': os.environ['PATH'], 'PYTHONPATH': str(Path(__file__).parents[1] / 'src'),
               'HOME': str(tmp_path), 'USERIO_DB_PATH': str(db), 'USERIO_API_TOKEN': 'fixture-service',
               'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1', 'USERIO_AI_TOKEN': 'fixture-ai',
               'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port),
               'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'),
               'USERIO_CONNECTORS_V1': json.dumps(registrations)}
        process = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-m', 'universal_userio.runtime'], env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        def read(chat):
            data = json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.channels.read', 'arguments': {'channel': 'matrix', 'chat_id': chat}}}).encode()
            req = Request(f'http://127.0.0.1:{port}/mcp', data=data,
                          headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
            with urlopen(req, timeout=2) as response:
                return json.load(response)['result']['structuredContent']
        try:
            for _ in range(150):
                try:
                    result = read('room-a')
                    break
                except URLError:
                    if process.poll() is not None:
                        raise AssertionError(process.stderr.read().decode())
                    time.sleep(.02)
            else:
                raise AssertionError('application did not start')
            return result, read('room-hidden'), read('room-other')
        finally:
            process.send_signal(signal.SIGINT)
            process.wait(timeout=10)
            process.stderr.close()
            assert process.returncode not in (None, -signal.SIGKILL, -signal.SIGTERM)
            with socket.socket() as sock:
                assert sock.connect_ex(('127.0.0.1', port)) != 0

    good, hidden, other = run([binding])
    assert good['chat']['messages'][0]['body'] == 'fixture room-a'
    assert not hidden['ok'] and not other['ok']
    conflict, _, _ = run([binding, binding])
    assert conflict['error'] == 'invalid_request'
    offline, _, _ = run([])
    assert offline['chat']['messages'][0]['body'] == 'fixture room-a'


def test_registration_rejects_unknown_or_mixed_binding(monkeypatch, tmp_path):
    from universal_userio.service import UserIOService
    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    entry = {'user_id': store.owner().user_id, 'account_ref': 'fixture', 'adapter': 'matrix'}
    for bad in ({**entry, 'url': 'http://127.0.0.1:1', 'token_file': 'fixture'},
                {**entry, 'adapter': 'unknown'}, {**entry, 'adapter': 'universal_userio.adapters.MatrixChannelAdapter'}):
        monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([bad]))
        with pytest.raises(ValueError, match='invalid connector configuration'):
            UserIOService(store, None, None)


def test_whatsapp_registration_uses_existing_stored_reader(monkeypatch, tmp_path):
    from universal_userio.service import UserIOService
    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    owner = store.owner().user_id
    store.register_account(account_id='wa-fixture', provider='whatsapp', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    store.ingest(InboxMessage('whatsapp', 'message', 'peer', 'fixture body', 1),
                 conversation_id='chat', policy=ConversationPolicy('fixture'), account_ref='wa-fixture')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([
        {'user_id': owner, 'account_ref': 'wa-fixture', 'adapter': 'whatsapp'}]))
    service = UserIOService(store, None, None)
    result = service.connector_registry.read(owner, 'wa-fixture', {'chat_id': 'chat'})
    assert result['chat']['messages'][0]['body'] == 'fixture body'
