"""Read-only public MCP acceptance with a disposable synthetic Telegram invoker."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    db, token, calls = root/'store.sqlite', root/'token', root/'calls'
    token.write_text('synthetic-token')
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, None, None)
    owner, account, peer = store.owner().user_id, 'telegram:123', '-1000000000042'
    store.register_account(account_id=account, provider='telegram', display_name='Synthetic',
                           can_read=True, can_reply=False, credential_ref='unused')
    for message in (10, 11):
        chat, _ = service.receive(InboxMessage('telegram', f'{peer}:{message}', 'Synthetic', 'offline', 1,
            peer_id=peer), route_id='telegram', account_ref=account)
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=owner,
        USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token),
        USERIO_CONNECTOR_ADDR='127.0.0.1:0', USERIO_TEST_INVOCATIONS=str(calls),
        USERIO_TEST_POLL_READ_ONLY='1')
    process = subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        address = process.stdout.readline().strip()
        if not address:
            raise RuntimeError(process.stderr.read())
        service.connector_registry = ConnectorRegistry({(owner, account): [HttpConnector('http://'+address, token='synthetic-token')]})
        surface = UserIOMcpSurface(store, service)
        def read(message):
            response = json_rpc_response(surface, {'jsonrpc':'2.0', 'id':message, 'method':'tools/call',
                'params':{'name':'userio.channels.read', 'arguments':{'channel':'telegram',
                    'message_id':f'{account}|{peer}:{message}'}}})
            return response['result']['structuredContent']['message']
        full, missing = read(10), read(11)
        assert full['poll'] == {'question':'Choose a season?', 'options':[
            {'text':'Spring','votes':4}, {'text':'Autumn','votes':5}], 'total_voters':9}, full
        assert missing['poll'] == {'question':'Choose a season?', 'options':[
            {'text':'Spring','votes':None}, {'text':'Autumn','votes':None}], 'total_voters':None}, missing
        for message in (full, missing):
            assert 'recent_voters' not in json.dumps(message)
            assert not message.get('attachments'), message
        observed = calls.read_text().splitlines()
        assert set(observed) <= {'edd4882a', '0d91a548', 'ad8c9a23'}, observed
        assert observed.count('ad8c9a23') == 2, observed
        print(json.dumps({'poll':full['poll'], 'missing_poll':missing['poll'], 'calls':observed}))
    finally:
        process.terminate()
        process.wait(timeout=5)
        store.close()
