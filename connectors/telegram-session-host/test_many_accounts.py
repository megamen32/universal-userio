"""One connector process, one fake broker/host, real UserIO on loopback."""
import json
import os
import socket
import sqlite3
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

import pytest

from test_offline import message
from universal_userio.http_api import handler
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.mark.parametrize('pinned_account', [False, True], ids=['discovery-only', 'pinned-unavailable'])
def test_discovery_isolates_readers_drafts_and_consumer_keys(tmp_path, monkeypatch, pinned_account):
    assigned = ['11']
    ack = {'11': [], '22': []}
    sent = []
    me_dispatched = set()
    failed = threading.Event()
    pinned_failed = threading.Event()

    class Host(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def answer(self, body, status=200):
            self.send_response(status)
            self.end_headers()
            self.wfile.write(json.dumps(body).encode())

        def do_GET(self):
            path = urlsplit(self.path)
            if path.path == '/v1/accounts':
                assert parse_qs(path.query)['consumer'] == ['product']
                return self.answer([dict(id=a, consumer='product', platform='telegram', status='active') for a in assigned])
            if '/operations/me-' in path.path:
                account = path.path.rsplit('-', 1)[1]
                if account not in me_dispatched:
                    me_dispatched.add(account)
                    return self.answer(dict(state='dispatching', operation_id=f'me-{account}'))
                return self.answer(dict(state='succeeded', result={'id': int(account)}))
            account = parse_qs(path.query)['account_handle' if path.path.endswith('/events') else 'account'][0]
            if path.path.endswith('/operations:by-key'):
                return self.answer({'state': 'not_found'})
            time.sleep(.025)
            if account == '11' and '22' in assigned:
                failed.set()
                return self.answer({'code': 'unavailable'}, 503)
            events = [] if ack[account] else [
                dict(cursor=account, event_type='new_message', message=message(7))]
            self.answer({'events': events})

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            if self.path.endswith('/grants'):
                if body['account_id'] == '33':
                    pinned_failed.set()
                    return self.answer({'code': 'unavailable'}, 503)
                return self.answer(dict(account_handle=body['account_id'], grant_epoch=1,
                    expires_at='2099-01-01T00:00:00Z', capabilities=['rpc', 'events'],
                    methods=['get_me', 'events.subscribe', 'send_message']))
            account = body['account_handle']
            if self.path.endswith('/ack'):
                ack[account].append(body['cursor'])
                return self.answer(dict(acknowledged=True, cursor=body['cursor']))
            if body['method'] == 'get_me':
                return self.answer(dict(state='queued', operation_id=f'me-{account}'), 202)
            assert body['method'] == 'send_message'
            sent.append((account, body['operation_key']))
            self.answer(dict(state='succeeded', result=message(int(account), True)))

        def do_DELETE(self):
            self.answer({})

    def serve(kind):
        server = ThreadingHTTPServer(('127.0.0.1', 0), kind)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server, f'http://127.0.0.1:{server.server_port}'

    def until(check):
        end = time.monotonic() + 8
        while not check():
            assert time.monotonic() < end, 'loopback condition did not become true'
            time.sleep(.025)

    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    connector_url = f'http://127.0.0.1:{port}'
    store = SQLiteUserIOStore(tmp_path / 'userio.sqlite')
    owner = store.owner()
    store.register_account(user_id=owner.user_id, account_id='telegram:1', provider='telegram',
                           display_name='Fixture', can_read=True, can_reply=True, credential_ref='fixture')

    def key():
        item = PersonalTokens(store).create(owner.user_id, 'Fixture', scope='scoped_messenger', grants=[
            dict(account_ref='telegram:1', access='read_write', chats=None)])
        return store.authenticate_token(item['token'])

    one, two = key(), key()
    service = UserIOService(store, None, None)
    surface = UserIOMcpSurface(store, service)
    monkeypatch.setenv('USERIO_BROKER_REGISTRATIONS', json.dumps({'product': dict(
        token_id=one.token_id, secret='fixture-registration', connector_url=connector_url)}))
    host, host_url = serve(Host)
    userio, userio_url = serve(handler(service, token='fixture-service'))
    env = dict(PATH=os.environ['PATH'], HOST_URL=host_url, BROKER_URL=host_url,
               BROKER_CONSUMER='product', USERIO_URL=userio_url, PORT=str(port),
               CLAIMS=str(tmp_path / 'claims.sqlite'))
    files = dict(HOST_TOKEN_FILE='fixture-host', BROKER_TOKEN_FILE='fixture-broker',
                 USERIO_REGISTRATION_TOKEN_FILE='fixture-registration')
    if pinned_account:
        env.update(HOST_ACCOUNT='33', ACCOUNT_REF='telegram:33')
        files.update(INBOUND_TOKEN_FILE='fixture-inbound', CONNECTOR_TOKEN_FILE='fixture-connector')
    for name, value in files.items():
        path = tmp_path / name
        path.write_text(value)
        env[name] = str(path)

    def listed(principal):
        found = surface.dispatch('userio.accounts.list', {}, principal=principal)
        return {row['id'] for row in found['accounts']}

    proc = subprocess.Popen(['target/debug/telegram-session-host'], env=env)
    try:
        until(lambda: proc.poll() is not None or ack['11'])
        assert proc.poll() is None
        if pinned_account:
            until(pinned_failed.is_set)
        assert listed(one) == {'telegram:1', 'telegram:11'}
        assigned.append('22')
        until(lambda: failed.is_set() and ack['22'])
        assert listed(one) == {'telegram:1', 'telegram:11', 'telegram:22'}
        assert listed(two) == listed(owner) == {'telegram:1'}
        assert ack == {'11': ['11'], '22': ['22']}

        from universal_userio.account_links import linked_principal
        for account in ('11', '22'):
            ref = f'telegram:{account}'
            assert linked_principal(store, two, 'history', {'account_ref': ref}) == two
            principal = linked_principal(store, one, 'history', {'account_ref': ref})
            bound = service.connector_registry.linked(principal.user_id, ref)
            req = dict(version=1, request_id='same-draft:1', account_ref=ref, operation='reply',
                       input=dict(kind='draft', peer_ref='42', conversation_id='room',
                                  text='fixture', attachments=[]))
            other_ref = 'telegram:22' if account == '11' else 'telegram:11'
            wrong = bound.execute(dict(req, account_ref=other_ref))
            assert wrong['error'] == {'code': 'unknown', 'effect': 'none'}
            assert bound.execute(req)['result']['message_ref'] == account
            assert bound.execute(req)['result']['message_ref'] == account
            feed = bound.execute(dict(req, operation='account_events', input={'after': 0}))['result']
            assert len(feed['events']) == 1
            assert feed['events'][0]['message']['message_ref'] == '7'
        assert len(sent) == 2 and sent[0][1] == sent[1][1]
        with sqlite3.connect(env['CLAIMS']) as db:
            assert db.execute('SELECT account, draft, mid FROM claims ORDER BY account').fetchall() == [
                ('telegram:11', 'same-draft', 11), ('telegram:22', 'same-draft', 22)]

        assigned.remove('11')
        until(lambda: listed(one) == {'telegram:1', 'telegram:22'})
        assert proc.poll() is None
    finally:
        proc.terminate()
        proc.wait(timeout=5)
        for server in (host, userio):
            server.shutdown()
            server.server_close()
        store.close()
