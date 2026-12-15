import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_real_whatsapp_connector_external_consumer(tmp_path):
    from universal_userio.whatsapp_connector import make_server

    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    service = UserIOService(store, None, None)
    owner = store.owner().user_id
    for account in ('synthetic-a', 'synthetic-b'):
        store.register_account(account_id=account, provider='whatsapp', display_name=account,
                               can_read=True, can_reply=False, credential_ref='synthetic')
    chat, _ = service.receive(InboxMessage('whatsapp', 'message-a', 'chat-a', 'private-a', 1), route_id='whatsapp')
    store.set_conversation_account(chat, 'synthetic-a')
    other, _ = service.receive(InboxMessage('whatsapp', 'message-b', 'chat-b', 'private-b', 2), route_id='whatsapp')
    store.set_conversation_account(other, 'synthetic-b')
    server = make_server(('127.0.0.1', 0), store, service, owner, 'synthetic-token')
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f'http://127.0.0.1:{server.server_port}'
    def request(path, body=None, token='synthetic-token'):
        data = None if body is None else json.dumps(body).encode()
        req = Request(base + path, data=data, headers={'Authorization': 'Bearer ' + token,
                      'Content-Type': 'application/json'})
        with urlopen(req) as response:
            return json.load(response)
    def execute(account, **input):
        return request('/v1/execute', {'version': 1, 'request_id': 'synthetic-request',
                       'operation': 'channels.read', 'account_ref': account, 'input': input})
    try:
        with pytest.raises(HTTPError) as denied:
            request('/v1/capabilities', token='wrong')
        assert denied.value.code == 401
        assert request('/v1/capabilities') == {'version': 1, 'capabilities': ['channels.read']}
        result = execute('synthetic-a', chat_id=chat)
        assert result['result']['chat']['messages'][0]['body'] == 'private-a'
        message_id = result['result']['chat']['messages'][0]['message_id']
        assert execute('synthetic-a', message_id=message_id)['result']['message']['body'] == 'private-a'
        assert execute('synthetic-b', message_id=message_id)['error']['code'] == 'not_found'
        assert execute('synthetic-b', chat_id=chat)['error']['code'] == 'not_found'
        assert execute('synthetic-a', chat_id=other)['error']['code'] == 'not_found'
        assert execute('synthetic-a', chat_id=chat, message_id='message-a')['error']['code'] == 'invalid_request'
        assert execute('nonexistent', chat_id=chat)['error']['code'] == 'not_found'
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


def test_standalone_loopback_startup_uses_existing_store(tmp_path):
    db = tmp_path / 'store.sqlite3'
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, None, None)
    store.register_account(account_id='synthetic', provider='whatsapp', display_name='Synthetic',
                           can_read=True, can_reply=False, credential_ref='synthetic')
    chat, _ = service.receive(InboxMessage('whatsapp', 'message', 'chat', 'offline', 1), route_id='whatsapp')
    store.set_conversation_account(chat, 'synthetic')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env = {**os.environ, 'USERIO_DB_PATH': str(db), 'USERIO_API_TOKEN': 'synthetic-token',
           'USERIO_WHATSAPP_CONNECTOR_PORT': str(port),
           'PYTHONPATH': os.pathsep.join(sys.path)}
    process = subprocess.Popen([sys.executable, '-m', 'universal_userio.whatsapp_connector'], env=env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        url = f'http://127.0.0.1:{port}/v1/execute'
        data = json.dumps({'version': 1, 'request_id': 'request', 'operation': 'channels.read',
                           'account_ref': 'synthetic', 'input': {'chat_id': chat}}).encode()
        req = Request(url, data=data, headers={'Authorization': 'Bearer synthetic-token'})
        for _ in range(100):
            try:
                with urlopen(req, timeout=1) as response:
                    result = json.load(response)
                break
            except OSError:
                if process.poll() is not None:
                    pytest.fail(process.stderr.read().decode())
                time.sleep(.02)
        else:
            pytest.fail('standalone connector did not start')
        assert result['result']['chat']['messages'][0]['body'] == 'offline'
    finally:
        process.terminate()
        process.wait(timeout=5)
        process.stderr.close()
